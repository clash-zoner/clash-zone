//! TUN mode, and the optional TCP controller that lets external dashboards reach the core.

use std::net::SocketAddr;

use gpui_kit::{
    AnyElement, Context,
    component::{Disableable as _, switch::Switch as Toggle},
};
use rust_i18n::t;
use zone_core::{Platform, Settings, Switch, TunStack, TunSupport};

use super::widgets::{
    Binder, Choice, Invalid, Kind, Pick, Text, field_row, lines, pick_row, save, section, setting,
    switch_row, toggled,
};
use crate::app::AppView;

pub struct Controls {
    stack: Pick<TunStack>,
    dns_hijack: Text,
    tcp: Text,
    secret: Text,
}

impl Controls {
    pub fn new(binder: &mut Binder) -> Self {
        Self {
            stack: binder.pick(
                vec![
                    Choice::named("settings.tun.stack_system", TunStack::System),
                    Choice::named("settings.tun.stack_gvisor", TunStack::Gvisor),
                    Choice::named("settings.tun.stack_mixed", TunStack::Mixed),
                ],
                |settings| Some(settings.core.tun.stack),
                |view, stack, cx| save(view, cx, |settings| settings.core.tun.stack = stack),
            ),
            dns_hijack: binder.field(
                Kind::Block,
                |settings| Some(settings.core.tun.dns_hijack.join("\n")),
                |view, text, cx| {
                    save(view, cx, |settings| {
                        settings.core.tun.dns_hijack = lines(text)
                    });
                    Ok(())
                },
            ),
            tcp: binder.field(
                Kind::Line,
                |settings| {
                    Some(
                        settings
                            .core
                            .controller
                            .tcp
                            .map(|address| address.to_string())
                            .unwrap_or_default(),
                    )
                },
                |view, text, cx| {
                    match text.trim() {
                        "" => Ok(None),
                        address => address.parse::<SocketAddr>().map(Some).map_err(|_| Invalid),
                    }
                    .map(|address| {
                        save(view, cx, |settings| settings.core.controller.tcp = address)
                    })
                },
            ),
            secret: binder.field(
                Kind::Secret,
                |settings| Some(settings.core.controller.secret.clone().unwrap_or_default()),
                |view, text, cx| {
                    save(view, cx, |settings| {
                        settings.core.controller.secret =
                            Some(text.to_owned()).filter(|secret| !secret.is_empty())
                    });
                    Ok(())
                },
            ),
        }
    }
}

pub fn render(controls: &Controls, settings: &Settings, cx: &Context<AppView>) -> AnyElement {
    let tun = &settings.core.tun;
    let enable = match TunSupport::of(&settings.core.source, Platform::current()) {
        TunSupport::Available => switch_row(
            t!("settings.tun.enable"),
            t!("settings.tun.enable_hint"),
            "settings-tun-enable",
            toggled(tun.enable),
            |settings, switch| settings.core.tun.enable = switch == Switch::On,
            cx,
        ),
        // Shown off, as the core runs it, whatever the settings say.
        TunSupport::AttachOnly => setting(
            t!("settings.tun.enable"),
            t!("settings.tun.attach_only_hint"),
            Toggle::new("settings-tun-enable")
                .checked(false)
                .disabled(true)
                .accessibility_label(t!("settings.tun.enable")),
            cx,
        ),
    };
    section(
        "settings-tun",
        t!("settings.tun.title"),
        [
            enable,
            pick_row(
                t!("settings.tun.stack"),
                t!("settings.tun.stack_hint"),
                &controls.stack,
                "settings-tun-stack",
                cx,
            ),
            switch_row(
                t!("settings.tun.auto_route"),
                t!("settings.tun.auto_route_hint"),
                "settings-tun-auto-route",
                toggled(tun.auto_route),
                |settings, switch| settings.core.tun.auto_route = switch == Switch::On,
                cx,
            ),
            switch_row(
                t!("settings.tun.auto_detect"),
                t!("settings.tun.auto_detect_hint"),
                "settings-tun-auto-detect",
                toggled(tun.auto_detect_interface),
                |settings, switch| settings.core.tun.auto_detect_interface = switch == Switch::On,
                cx,
            ),
            field_row(
                t!("settings.tun.dns_hijack"),
                t!("settings.tun.dns_hijack_hint"),
                &controls.dns_hijack,
                "settings-tun-dns-hijack",
                cx,
            ),
            field_row(
                t!("settings.tun.tcp"),
                t!("settings.tun.tcp_hint"),
                &controls.tcp,
                "settings-tun-tcp",
                cx,
            ),
            field_row(
                t!("settings.tun.secret"),
                t!("settings.tun.secret_hint"),
                &controls.secret,
                "settings-tun-secret",
                cx,
            ),
        ],
        cx,
    )
}
