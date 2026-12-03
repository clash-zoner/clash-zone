//! Start at login: whether the desktop launches the app when the user signs in.

use gpui_kit::{AnyElement, Context, component::switch::Switch as Toggle};
use rust_i18n::t;
use zone_core::Switch;

use super::widgets::{section, setting, toggled};
use crate::{app::AppView, bridge::Command, store::Store};

pub fn render(store: &Store, cx: &Context<AppView>) -> AnyElement {
    section(
        "settings-login",
        t!("settings.login.title"),
        [setting(
            t!("settings.login.autostart"),
            t!("settings.login.autostart_hint"),
            Toggle::new("settings-autostart")
                .checked(store.autostart == Some(Switch::On))
                .accessibility_label(t!("settings.login.autostart"))
                .on_click(cx.listener(|view, checked: &bool, _, _| {
                    view.commands.send(Command::SetAutostart(toggled(*checked)))
                })),
            cx,
        )],
        cx,
    )
}
