//! The system proxy: whether the desktop is pointed at the core, and what bypasses it.

use gpui_kit::{AnyElement, Context, component::switch::Switch as Toggle};
use rust_i18n::t;
use zone_core::Switch;

use super::widgets::{Binder, Kind, Text, field_row, lines, save, section, setting, toggled};
use crate::{app::AppView, bridge::Command, store::Store};

pub struct Controls {
    bypass: Text,
}

impl Controls {
    pub fn new(binder: &mut Binder) -> Self {
        Self {
            bypass: binder.field(
                Kind::Block,
                |settings| Some(settings.system_proxy.bypass.join("\n")),
                |view, text, cx| {
                    save(view, cx, |settings| {
                        settings.system_proxy.bypass = lines(text)
                    });
                    Ok(())
                },
            ),
        }
    }
}

pub fn render(controls: &Controls, store: &Store, cx: &Context<AppView>) -> AnyElement {
    section(
        "settings-network",
        t!("settings.network.title"),
        [
            setting(
                t!("settings.network.system_proxy"),
                t!("settings.network.system_proxy_hint"),
                Toggle::new("settings-system-proxy")
                    .checked(store.system_proxy == Some(Switch::On))
                    .accessibility_label(t!("settings.network.system_proxy"))
                    .on_click(cx.listener(|view, checked: &bool, _, _| {
                        view.commands
                            .send(Command::SetSystemProxy(toggled(*checked)))
                    })),
                cx,
            ),
            field_row(
                t!("settings.network.bypass"),
                t!("settings.network.bypass_hint"),
                &controls.bypass,
                "settings-network-bypass",
                cx,
            ),
            setting(
                t!("settings.network.exit_ip"),
                t!("settings.network.exit_ip_hint"),
                Toggle::new("settings-exit-ip")
                    .checked(store.settings_to_change().ui.show_exit_ip)
                    .accessibility_label(t!("settings.network.exit_ip"))
                    .on_click(cx.listener(|view, checked: &bool, _, cx| {
                        save(view, cx, |settings| settings.ui.show_exit_ip = *checked)
                    })),
                cx,
            ),
        ],
        cx,
    )
}
