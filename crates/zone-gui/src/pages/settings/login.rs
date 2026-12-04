//! Start at login: whether the desktop launches the app when the user signs in.

use gpui_kit::{AnyElement, Context, component::switch::Switch as Toggle};
use rust_i18n::t;
use zone_core::Switch;

use super::widgets::{section, setting, toggled};
use crate::{app::AppView, bridge::Command, store::Store};

/// The section, once the worker has reported the login entry. It is left out while the entry is
/// unknown, and when this run cannot have one: an entry starts the app on its own data
/// directory, so a run on another home (`--home`) has none to switch.
pub fn render(store: &Store, cx: &Context<AppView>) -> Option<AnyElement> {
    store.autostart.map(|autostart| {
        section(
            "settings-login",
            t!("settings.login.title"),
            [setting(
                t!("settings.login.autostart"),
                t!("settings.login.autostart_hint"),
                Toggle::new("settings-autostart")
                    .checked(autostart == Switch::On)
                    .accessibility_label(t!("settings.login.autostart"))
                    .on_click(cx.listener(|view, checked: &bool, _, _| {
                        view.commands.send(Command::SetAutostart(toggled(*checked)))
                    })),
                cx,
            )],
            cx,
        )
    })
}
