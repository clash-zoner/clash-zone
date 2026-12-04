//! Global shortcuts: the desktop's GlobalShortcuts portal on Wayland, key grabs on X11.
//!
//! Only shortcuts the user set are registered. On Wayland the desktop shows its own consent
//! dialog for them. On X11 a shortcut that cannot be grabbed, because another app holds its keys,
//! is reported once and tried again whenever the shortcuts are bound again.
//! On macOS shortcuts belong to the main thread; `crate::menu_bar` binds them there.

use std::time::Duration;

use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState, hotkey::HotKey};
use rust_i18n::t;
use tokio::sync::mpsc::UnboundedSender;
use zone_core::HotkeySettings;

/// How long the grab thread waits for a press before it looks for a change of the shortcuts.
const POLL: Duration = Duration::from_millis(100);

/// What a shortcut does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    ToggleWindow,
    ToggleSystemProxy,
}

impl Action {
    const ALL: [Self; 2] = [Self::ToggleWindow, Self::ToggleSystemProxy];

    const fn id(self) -> &'static str {
        match self {
            Self::ToggleWindow => "toggle-window",
            Self::ToggleSystemProxy => "toggle-system-proxy",
        }
    }

    fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|action| action.id() == id)
    }

    fn description(self) -> String {
        match self {
            Self::ToggleWindow => t!("hotkey.toggle_window").into(),
            Self::ToggleSystemProxy => t!("hotkey.toggle_system_proxy").into(),
        }
    }

    /// The shortcuts `settings` set, with their accelerators.
    pub(crate) fn bound(settings: &HotkeySettings) -> Vec<(Self, String)> {
        Self::ALL
            .into_iter()
            .filter_map(|action| {
                action
                    .accelerator(settings)
                    .map(|accelerator| (action, accelerator.to_owned()))
            })
            .collect()
    }

    fn accelerator(self, settings: &HotkeySettings) -> Option<&str> {
        match self {
            Self::ToggleWindow => settings.toggle_window.as_deref(),
            Self::ToggleSystemProxy => settings.toggle_system_proxy.as_deref(),
        }
        .map(str::trim)
        .filter(|accelerator| !accelerator.is_empty())
    }
}

/// What the shortcuts tell the worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Report {
    Pressed(Action),
    /// The X11 grabs took a change of the shortcuts. These could not be grabbed and were not
    /// reported before; they stay unregistered and are tried again with the next change.
    Unbound(Vec<Unbound>),
}

/// A shortcut that could not be registered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Unbound {
    pub(super) accelerator: String,
    pub(super) why: Why,
}

/// Why a shortcut could not be registered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Why {
    /// Another app, or the other shortcut, has these keys.
    Taken,
    /// The keys do not parse, or the display refused them: the error's text.
    Failed(String),
}

/// `Ctrl+Alt+P` in the portal's trigger syntax: `CTRL+ALT+p` (modifiers upper-case, `LOGO` for
/// the Super key, keys as XKB names).
fn portal_trigger(accelerator: &str) -> String {
    accelerator
        .split('+')
        .map(str::trim)
        .map(|token| match token.to_ascii_uppercase().as_str() {
            "CTRL" | "CONTROL" => "CTRL".to_owned(),
            "ALT" | "OPTION" => "ALT".to_owned(),
            "SHIFT" => "SHIFT".to_owned(),
            "SUPER" | "META" | "CMD" | "COMMAND" | "LOGO" => "LOGO".to_owned(),
            _ if token.chars().count() == 1 => token.to_ascii_lowercase(),
            _ => token.to_owned(),
        })
        .collect::<Vec<_>>()
        .join("+")
}

/// The registered shortcuts; dropping this releases them.
pub(super) struct Hotkeys {
    /// Where presses, and shortcuts that could not be registered, are reported.
    reports: UnboundedSender<Report>,
    registration: Registration,
}

enum Registration {
    None,
    /// A portal session for these shortcuts. Binding them again asks the user again, so it is
    /// kept while they stay.
    Portal(HotkeySettings, tokio::task::JoinHandle<()>),
    /// The thread that grabs the keys, which takes each change of the shortcuts. It ends, and
    /// releases its grabs, once this sender is gone.
    Grabs(std::sync::mpsc::Sender<Vec<(Action, String)>>),
}

impl Drop for Registration {
    fn drop(&mut self) {
        match self {
            Self::Portal(_, task) => task.abort(),
            Self::None | Self::Grabs(_) => {}
        }
    }
}

impl Hotkeys {
    pub(super) const fn new(reports: UnboundedSender<Report>) -> Self {
        Self {
            reports,
            registration: Registration::None,
        }
    }

    /// Register the shortcuts `settings` set, in place of the ones registered before.
    ///
    /// On X11 the grabs that stay are left alone: released and grabbed again, their keys could
    /// go to another app in between. Shortcuts that could not be grabbed are tried again.
    pub(super) fn bind(&mut self, settings: &HotkeySettings) {
        let bound = Action::bound(settings);
        let wayland =
            std::env::var_os("WAYLAND_DISPLAY").is_some_and(|display| !display.is_empty());
        let next = match (&self.registration, wayland, cfg!(target_os = "linux")) {
            (_, _, false) => return,
            (Registration::Portal(current, _), true, true) if current == settings => return,
            (Registration::Grabs(changes), false, true) => {
                // Refused only once the thread ended, which it does when there is no display.
                let _ = changes.send(bound);
                return;
            }
            (
                Registration::None | Registration::Portal(..) | Registration::Grabs(_),
                true,
                true,
            ) => match bound.is_empty() {
                true => Registration::None,
                false => Registration::Portal(
                    settings.clone(),
                    tokio::spawn(portal(bound, self.reports.clone())),
                ),
            },
            (Registration::None | Registration::Portal(..), false, true) => {
                match bound.is_empty() {
                    true => Registration::None,
                    false => grabs(bound, self.reports.clone()),
                }
            }
        };
        self.registration = next;
    }
}

#[cfg(target_os = "linux")]
async fn portal(bound: Vec<(Action, String)>, reports: UnboundedSender<Report>) {
    use ashpd::desktop::{
        CreateSessionOptions,
        global_shortcuts::{BindShortcutsOptions, GlobalShortcuts, NewShortcut},
    };
    use futures_util::StreamExt as _;

    let outcome: Result<(), ashpd::Error> = async {
        let portal = GlobalShortcuts::new().await?;
        let session = portal
            .create_session(CreateSessionOptions::default())
            .await?;
        let shortcuts: Vec<NewShortcut> = bound
            .iter()
            .map(|(action, accelerator)| {
                NewShortcut::new(action.id(), action.description())
                    .preferred_trigger(portal_trigger(accelerator).as_str())
            })
            .collect();
        portal
            .bind_shortcuts(&session, &shortcuts, None, BindShortcutsOptions::default())
            .await?
            .response()?;
        let mut activated = portal.receive_activated().await?;
        while let Some(press) = activated.next().await {
            if let Some(action) = Action::from_id(press.shortcut_id()) {
                let _ = reports.send(Report::Pressed(action));
            }
        }
        Ok(())
    }
    .await;
    if let Err(error) = outcome {
        tracing::warn!(%error, "global shortcuts are unavailable");
    }
}

#[cfg(not(target_os = "linux"))]
async fn portal(_: Vec<(Action, String)>, _: UnboundedSender<Report>) {}

/// X11 key grabs on a thread of their own, which blocks while it waits for presses. Every change
/// goes through its one manager, whose grabs are its own.
fn grabs(bound: Vec<(Action, String)>, reports: UnboundedSender<Report>) -> Registration {
    use std::sync::mpsc::{self, TryRecvError};

    let (changes, changed) = mpsc::channel();
    let _ = changes.send(bound);
    let spawned = std::thread::Builder::new()
        .name("zone-hotkeys".into())
        .spawn(move || {
            let manager = match GlobalHotKeyManager::new() {
                Ok(manager) => manager,
                Err(error) => return tracing::warn!(%error, "global shortcuts are unavailable"),
            };
            let mut grabbed = Grabbed::default();
            loop {
                match changed.try_recv() {
                    Ok(wanted) => {
                        let _ = reports.send(Report::Unbound(grabbed.change(&manager, wanted)));
                    }
                    // Dropping the manager releases the grabs.
                    Err(TryRecvError::Disconnected) => return,
                    Err(TryRecvError::Empty) => {}
                }
                if let Ok(event) = GlobalHotKeyEvent::receiver().recv_timeout(POLL)
                    && event.state() == HotKeyState::Pressed
                    && let Some((action, _, _)) = grabbed
                        .held
                        .iter()
                        .find(|(_, _, hotkey)| hotkey.id() == event.id())
                {
                    let _ = reports.send(Report::Pressed(*action));
                }
            }
        });
    match spawned {
        Ok(_) => Registration::Grabs(changes),
        Err(error) => {
            tracing::warn!(%error, "global shortcuts are unavailable");
            Registration::None
        }
    }
}

/// The keys a grab thread holds, and the shortcuts it could not grab and has reported.
#[derive(Default)]
struct Grabbed {
    held: Vec<(Action, String, HotKey)>,
    reported: Vec<(Action, String)>,
}

impl Grabbed {
    /// Hold the keys of `wanted` in place of the ones held now; returns the shortcuts that could
    /// not be grabbed and were not reported before.
    ///
    /// Keys no longer wanted are released first, so a key that moves to the other action can be
    /// grabbed for it. Keys that stay are not touched.
    fn change(
        &mut self,
        manager: &GlobalHotKeyManager,
        wanted: Vec<(Action, String)>,
    ) -> Vec<Unbound> {
        let (kept, released): (Vec<_>, Vec<_>) = std::mem::take(&mut self.held)
            .into_iter()
            .partition(|(action, accelerator, _)| {
                wanted
                    .iter()
                    .any(|(other, keys)| other == action && keys == accelerator)
            });
        released.iter().for_each(|(_, accelerator, hotkey)| {
            if let Err(error) = manager.unregister(*hotkey) {
                tracing::warn!(%accelerator, %error, "shortcut not released");
            }
        });
        // The library queues an ungrab on its X connection without sending it, so a key released
        // and not followed by a grab would stay grabbed. Releasing the last key once more looks
        // the key up first, a round trip that sends what is queued; the ungrab it queues itself
        // is of a key this client no longer grabs, which changes nothing at the display.
        if let Some((_, _, hotkey)) = released.last() {
            let _ = manager.unregister(*hotkey);
        }
        self.held = kept;
        self.reported.retain(|reported| wanted.contains(reported));
        let missing: Vec<_> = wanted
            .into_iter()
            .filter(|(action, accelerator)| {
                !self
                    .held
                    .iter()
                    .any(|(other, keys, _)| other == action && keys == accelerator)
            })
            .collect();
        missing
            .into_iter()
            .filter_map(|(action, accelerator)| {
                let grabbed = accelerator
                    .parse::<HotKey>()
                    .map_err(|error| Why::Failed(error.to_string()))
                    .and_then(|hotkey| {
                        manager
                            .register(hotkey)
                            .map(|()| hotkey)
                            .map_err(|error| match error {
                                global_hotkey::Error::AlreadyRegistered(_) => Why::Taken,
                                other => Why::Failed(other.to_string()),
                            })
                    });
                let shortcut = (action, accelerator);
                match grabbed {
                    Ok(hotkey) => {
                        self.reported.retain(|reported| *reported != shortcut);
                        self.held.push((shortcut.0, shortcut.1, hotkey));
                        None
                    }
                    Err(why) => {
                        tracing::warn!(accelerator = %shortcut.1, ?why, "shortcut not registered");
                        match self.reported.contains(&shortcut) {
                            true => None,
                            false => {
                                let accelerator = shortcut.1.clone();
                                self.reported.push(shortcut);
                                Some(Unbound { accelerator, why })
                            }
                        }
                    }
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io::BufRead as _,
        process::{Child, Stdio},
        time::Instant,
    };

    use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

    use super::*;

    #[test]
    fn portal_triggers() {
        assert_eq!(
            ["Ctrl+Alt+P", "super+shift+F5", "Control + Option + k"].map(portal_trigger),
            ["CTRL+ALT+p", "LOGO+SHIFT+F5", "CTRL+ALT+k"].map(String::from)
        );
    }

    #[test]
    fn only_set_shortcuts_bind() {
        let settings = HotkeySettings {
            toggle_window: Some("Ctrl+Alt+P".into()),
            toggle_system_proxy: Some("  ".into()),
        };
        assert_eq!(
            Action::ALL.map(|action| action.accelerator(&settings)),
            [Some("Ctrl+Alt+P"), None]
        );
    }

    /// Set, to the display it runs on, in the copy of the test binary [`on_own_display`] runs.
    const OWN_DISPLAY: &str = "ZONE_HOTKEYS_OWN_DISPLAY";

    /// An Xvfb server, stopped when dropped.
    struct Xvfb(Child);

    impl Drop for Xvfb {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// Whether this runs on an X display of its own. If not, the test `name` runs again in a copy
    /// of this binary on an Xvfb started for it, so no key grab reaches the desktop the tests run
    /// on; without Xvfb it is skipped.
    fn on_own_display(name: &str) -> bool {
        if let Some(display) = std::env::var_os(OWN_DISPLAY) {
            assert_eq!(std::env::var_os("DISPLAY"), Some(display));
            return true;
        }
        let started = std::process::Command::new("Xvfb")
            .args(["-displayfd", "1", "-screen", "0", "640x480x24"])
            .args(["-nolisten", "tcp"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        let mut xvfb = match started {
            Ok(xvfb) => Xvfb(xvfb),
            Err(error) => {
                eprintln!("no Xvfb ({error}); skipping");
                return false;
            }
        };
        // Xvfb writes the number of the display it picked once it accepts clients.
        let mut number = String::new();
        std::io::BufReader::new(xvfb.0.stdout.take().unwrap())
            .read_line(&mut number)
            .unwrap();
        let display = format!(":{}", number.trim());
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([name, "--exact", "--nocapture"])
            .env("DISPLAY", &display)
            .env(OWN_DISPLAY, &display)
            .env_remove("WAYLAND_DISPLAY")
            .status()
            .unwrap();
        drop(xvfb);
        assert!(status.success(), "{name} failed on Xvfb {display}");
        false
    }

    /// The next change the grab thread reports, if one comes within 5 s.
    fn next_change(reports: &mut UnboundedReceiver<Report>) -> Option<Report> {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            match reports.try_recv() {
                Ok(report @ Report::Unbound(_)) => return Some(report),
                Ok(Report::Pressed(_)) | Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        }
        None
    }

    #[test]
    fn changing_one_x11_shortcut_keeps_the_other_and_retries_a_taken_one() {
        if !on_own_display(
            "bridge::hotkeys::tests::changing_one_x11_shortcut_keeps_the_other_and_retries_a_taken_one",
        ) {
            return;
        }
        let [stays, moved_from, moved_to] = [
            "Ctrl+Alt+Shift+F9",
            "Ctrl+Alt+Shift+F10",
            "Ctrl+Alt+Shift+F11",
        ];
        let keys = |accelerator: &str| accelerator.parse::<HotKey>().unwrap();
        // Another X client, which holds the keys the second shortcut moves to.
        let other_app = GlobalHotKeyManager::new().unwrap();
        other_app.register(keys(moved_to)).unwrap();
        let held = |accelerator: &str| match other_app.register(keys(accelerator)) {
            Ok(()) => {
                other_app.unregister(keys(accelerator)).unwrap();
                false
            }
            Err(_) => true,
        };
        let shortcuts = |second: &str| HotkeySettings {
            toggle_window: Some(stays.into()),
            toggle_system_proxy: Some(second.into()),
        };
        let (reports, mut received) = unbounded_channel();
        let mut hotkeys = Hotkeys::new(reports);
        hotkeys.bind(&shortcuts(moved_from));
        let bound = next_change(&mut received);
        hotkeys.bind(&shortcuts(moved_to));
        let moved = next_change(&mut received);
        let held_after_the_move = [stays, moved_from].map(held);
        // Bound again while the other app still holds the keys: tried, and not reported again.
        hotkeys.bind(&shortcuts(moved_to));
        let still_taken = next_change(&mut received);
        // The library only queues the ungrab; the key lookup of a second release sends it.
        other_app.unregister(keys(moved_to)).unwrap();
        other_app.unregister(keys(moved_to)).unwrap();
        hotkeys.bind(&shortcuts(moved_to));
        let freed = next_change(&mut received);
        let held_once_freed = [stays, moved_to].map(held);
        // The second shortcut cleared: its keys go back to the other apps.
        hotkeys.bind(&HotkeySettings {
            toggle_window: Some(stays.into()),
            toggle_system_proxy: None,
        });
        let cleared = next_change(&mut received);
        let held_once_cleared = [stays, moved_to].map(held);
        drop(hotkeys);
        let none = Some(Report::Unbound(Vec::new()));
        assert_eq!(
            (
                (bound, moved, held_after_the_move),
                (still_taken, freed, held_once_freed),
                (cleared, held_once_cleared),
            ),
            (
                (
                    none.clone(),
                    Some(Report::Unbound(vec![Unbound {
                        accelerator: moved_to.into(),
                        why: Why::Taken,
                    }])),
                    [true, false],
                ),
                (none.clone(), none.clone(), [true, true]),
                (none, [true, false]),
            )
        );
    }
}
