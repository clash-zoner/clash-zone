//! What the main thread owns on macOS: the menu-bar status item and the global shortcuts, which
//! AppKit and the Carbon hotkey API deliver on the main run loop. Elsewhere this does nothing:
//! Linux's tray and shortcuts live on the worker.

#[cfg(target_os = "macos")]
mod mac;

#[cfg(target_os = "macos")]
pub(crate) use mac::MenuBar;

#[cfg(not(target_os = "macos"))]
pub(crate) use elsewhere::MenuBar;

#[cfg(not(target_os = "macos"))]
mod elsewhere {
    use gpui_kit::App;
    use zone_core::HotkeySettings;

    use crate::{bridge::Unbound, shell::Shell, tray_menu::TrayState};

    pub(crate) struct MenuBar;

    impl MenuBar {
        pub(crate) fn install(_: Shell, _: &mut App) -> Self {
            Self
        }

        pub(crate) fn show(&self, _: &TrayState) {}

        pub(crate) fn bind_shortcuts(&self, _: &HotkeySettings) -> Vec<Unbound> {
            Vec::new()
        }
    }
}
