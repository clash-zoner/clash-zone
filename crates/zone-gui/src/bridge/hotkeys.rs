//! Global shortcuts: the desktop's GlobalShortcuts portal on Wayland, key grabs on X11.
//!
//! Only shortcuts the user set are registered. On Wayland the desktop shows its own consent
//! dialog for them. On X11 a shortcut that cannot be grabbed, because another app holds its keys,
//! is reported once and tried again whenever the shortcuts are bound again.
//! On macOS shortcuts belong to the main thread; `crate::menu_bar` binds them there.

use std::time::Duration;

use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use tokio::sync::mpsc::{UnboundedSender, error::SendError};
use zone_core::HotkeySettings;

use super::shortcuts::{Registered, Unbound};

/// How long the grab thread waits for a press before it looks for a change of the shortcuts.
const POLL: Duration = Duration::from_millis(100);

/// What a shortcut does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    ToggleWindow,
    ToggleSystemProxy,
}

impl Action {
    pub(super) const ALL: [Self; 2] = [Self::ToggleWindow, Self::ToggleSystemProxy];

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

/// The registered shortcuts; dropping this releases them.
pub(super) struct Hotkeys {
    /// Where presses, and shortcuts that could not be registered, are reported.
    reports: UnboundedSender<Report>,
    registration: Registration,
}

enum Registration {
    None,
    /// The task that holds these shortcuts in a portal session (`bridge::portal`), which takes
    /// each change of them. Binding them again asks the user again, so they are sent only when
    /// they change. It closes its session and ends once this sender is gone.
    Portal(HotkeySettings, UnboundedSender<Vec<(Action, String)>>),
    /// The thread that grabs the keys, which takes each change of the shortcuts. It ends, and
    /// releases its grabs, once this sender is gone.
    Grabs(std::sync::mpsc::Sender<Vec<(Action, String)>>),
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
        let next = match (&mut self.registration, wayland, cfg!(target_os = "linux")) {
            (_, _, false) => return,
            (Registration::Portal(current, _), true, true) if current == settings => return,
            (Registration::Portal(current, changes), true, true) => match changes.send(bound) {
                Ok(()) => {
                    current.clone_from(settings);
                    return;
                }
                // Refused only once the task ended, which it does when there was no portal: it
                // is tried again.
                Err(SendError(bound)) => {
                    Registration::Portal(settings.clone(), portal(bound, self.reports.clone()))
                }
            },
            (Registration::Grabs(changes), false, true) => {
                // Refused only once the thread ended, which it does when there is no display.
                let _ = changes.send(bound);
                return;
            }
            (Registration::None | Registration::Grabs(_), true, true) => match bound.is_empty() {
                true => Registration::None,
                false => {
                    Registration::Portal(settings.clone(), portal(bound, self.reports.clone()))
                }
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

/// The task that holds the shortcuts in sessions of the desktop's GlobalShortcuts portal, starting
/// with `bound`; it takes each change from the sender this returns.
#[cfg(target_os = "linux")]
fn portal(
    bound: Vec<(Action, String)>,
    reports: UnboundedSender<Report>,
) -> UnboundedSender<Vec<(Action, String)>> {
    let (changes, changed) = tokio::sync::mpsc::unbounded_channel();
    let _ = changes.send(bound);
    tokio::spawn(async move {
        match ashpd::desktop::global_shortcuts::GlobalShortcuts::new().await {
            Ok(portal) => super::portal::serve(portal, changed, reports).await,
            Err(error) => tracing::warn!(%error, "global shortcuts are unavailable"),
        }
    });
    changes
}

#[cfg(not(target_os = "linux"))]
fn portal(
    _: Vec<(Action, String)>,
    _: UnboundedSender<Report>,
) -> UnboundedSender<Vec<(Action, String)>> {
    tokio::sync::mpsc::unbounded_channel().0
}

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
            let mut grabbed = Registered::default();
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
                    && let Some(action) = grabbed.action(event.id())
                {
                    let _ = reports.send(Report::Pressed(action));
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

#[cfg(test)]
mod tests {
    use std::{
        io::BufRead as _,
        process::{Child, Stdio},
        time::Instant,
    };

    use global_hotkey::hotkey::HotKey;
    use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

    use super::*;
    use crate::bridge::shortcuts::Why;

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
