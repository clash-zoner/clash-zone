//! Global shortcuts: the desktop's GlobalShortcuts portal on Wayland, key grabs on X11.
//!
//! Only shortcuts the user set are registered. On Wayland the desktop shows its own consent
//! dialog for them; elsewhere a shortcut another app already grabbed is reported and skipped.
//! On macOS shortcuts belong to the main thread; `crate::menu_bar` binds them there.

use rust_i18n::t;
use tokio::sync::mpsc::UnboundedSender;
use zone_core::HotkeySettings;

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
pub(super) struct Hotkeys(Registration);

enum Registration {
    None,
    Portal(tokio::task::JoinHandle<()>),
    #[cfg(target_os = "linux")]
    Grabs(std::sync::Arc<std::sync::atomic::AtomicBool>),
}

impl Drop for Hotkeys {
    fn drop(&mut self) {
        match &self.0 {
            Registration::None => {}
            Registration::Portal(task) => task.abort(),
            #[cfg(target_os = "linux")]
            Registration::Grabs(stop) => stop.store(true, std::sync::atomic::Ordering::Relaxed),
        }
    }
}

impl Hotkeys {
    pub(super) const fn none() -> Self {
        Self(Registration::None)
    }

    /// Register the shortcuts set in `settings`; their presses arrive on `actions`.
    pub(super) fn start(settings: &HotkeySettings, actions: UnboundedSender<Action>) -> Self {
        let bound = Action::bound(settings);
        let wayland =
            std::env::var_os("WAYLAND_DISPLAY").is_some_and(|display| !display.is_empty());
        match (bound.is_empty(), wayland, cfg!(target_os = "linux")) {
            (true, _, _) | (false, _, false) => Self::none(),
            (false, true, true) => Self(Registration::Portal(tokio::spawn(portal(bound, actions)))),
            (false, false, true) => grabs(bound, actions),
        }
    }
}

#[cfg(target_os = "linux")]
async fn portal(bound: Vec<(Action, String)>, actions: UnboundedSender<Action>) {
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
                let _ = actions.send(action);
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
async fn portal(_: Vec<(Action, String)>, _: UnboundedSender<Action>) {}

/// X11 key grabs on a thread of their own: the grab library blocks while it waits.
#[cfg(target_os = "linux")]
fn grabs(bound: Vec<(Action, String)>, actions: UnboundedSender<Action>) -> Hotkeys {
    use std::{
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        time::Duration,
    };

    use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState, hotkey::HotKey};

    let stop = Arc::new(AtomicBool::new(false));
    let stopping = Arc::clone(&stop);
    let spawned = std::thread::Builder::new()
        .name("zone-hotkeys".into())
        .spawn(move || {
            let manager = match GlobalHotKeyManager::new() {
                Ok(manager) => manager,
                Err(error) => return tracing::warn!(%error, "global shortcuts are unavailable"),
            };
            let registered: Vec<(u32, Action)> = bound
                .iter()
                .filter_map(|(action, accelerator)| {
                    let registered = accelerator
                        .parse::<HotKey>()
                        .map_err(|error| error.to_string())
                        .and_then(|hotkey| {
                            manager
                                .register(hotkey)
                                .map(|()| hotkey.id())
                                .map_err(|error| error.to_string())
                        });
                    match registered {
                        Ok(id) => Some((id, *action)),
                        Err(error) => {
                            tracing::warn!(%accelerator, %error, "shortcut not registered");
                            None
                        }
                    }
                })
                .collect();
            while !stopping.load(Ordering::Relaxed) {
                if let Ok(event) =
                    GlobalHotKeyEvent::receiver().recv_timeout(Duration::from_millis(250))
                    && event.state() == HotKeyState::Pressed
                    && let Some((_, action)) = registered.iter().find(|(id, _)| *id == event.id())
                {
                    let _ = actions.send(*action);
                }
            }
        });
    match spawned {
        Ok(_) => Hotkeys(Registration::Grabs(stop)),
        Err(error) => {
            tracing::warn!(%error, "global shortcuts are unavailable");
            Hotkeys::none()
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn grabs(_: Vec<(Action, String)>, _: UnboundedSender<Action>) -> Hotkeys {
    Hotkeys::none()
}

#[cfg(test)]
mod tests {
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
}
