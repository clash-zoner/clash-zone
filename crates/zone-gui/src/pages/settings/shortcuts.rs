//! Global shortcuts: keys that show the window or flip the system proxy from anywhere.
//!
//! An empty field leaves the shortcut unset, and an unset shortcut is never registered.

use gpui_kit::{AnyElement, Context};
use rust_i18n::t;

use super::widgets::{Binder, Invalid, Kind, Text, field_row, save, section};
use crate::app::AppView;

pub struct Controls {
    toggle_window: Text,
    toggle_system_proxy: Text,
}

/// `Ctrl+Alt+P` as typed: `None` when empty, `Invalid` when a `+` has nothing on one side.
fn accelerator(text: &str) -> Result<Option<String>, Invalid> {
    let text = text.trim();
    match (
        text.is_empty(),
        text.split('+').any(|key| key.trim().is_empty()),
    ) {
        (true, _) => Ok(None),
        (false, true) => Err(Invalid),
        (false, false) => Ok(Some(text.to_owned())),
    }
}

impl Controls {
    pub fn new(binder: &mut Binder) -> Self {
        Self {
            toggle_window: binder.field(
                Kind::Line,
                |settings| {
                    Some(
                        settings
                            .ui
                            .hotkeys
                            .toggle_window
                            .clone()
                            .unwrap_or_default(),
                    )
                },
                |view, text, cx| {
                    accelerator(text).map(|keys| {
                        save(view, cx, |settings| {
                            settings.ui.hotkeys.toggle_window = keys
                        })
                    })
                },
            ),
            toggle_system_proxy: binder.field(
                Kind::Line,
                |settings| {
                    Some(
                        settings
                            .ui
                            .hotkeys
                            .toggle_system_proxy
                            .clone()
                            .unwrap_or_default(),
                    )
                },
                |view, text, cx| {
                    accelerator(text).map(|keys| {
                        save(view, cx, |settings| {
                            settings.ui.hotkeys.toggle_system_proxy = keys
                        })
                    })
                },
            ),
        }
    }
}

pub fn render(controls: &Controls, cx: &Context<AppView>) -> AnyElement {
    section(
        "settings-shortcuts",
        t!("settings.shortcuts.title"),
        [
            field_row(
                t!("settings.shortcuts.toggle_window"),
                t!("settings.shortcuts.hint"),
                &controls.toggle_window,
                "settings-shortcut-window",
                cx,
            ),
            field_row(
                t!("settings.shortcuts.toggle_system_proxy"),
                t!("settings.shortcuts.hint"),
                &controls.toggle_system_proxy,
                "settings-shortcut-system-proxy",
                cx,
            ),
        ],
        cx,
    )
}

#[cfg(test)]
mod tests {
    use super::{Invalid, accelerator};

    #[test]
    fn accelerators() {
        assert_eq!(
            ["", "  ", " Ctrl+Alt+P ", "Ctrl++P", "Ctrl+"].map(accelerator),
            [
                Ok(None),
                Ok(None),
                Ok(Some("Ctrl+Alt+P".to_owned())),
                Err(Invalid),
                Err(Invalid),
            ]
        );
    }
}
