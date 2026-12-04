//! The system proxy and TUN switches.

use std::borrow::Cow;

use gpui_kit::{
    Context, Div, Stateful,
    component::{ActiveTheme as _, StyledExt as _, switch::Switch as Toggle},
    div,
    prelude::*,
};
use rust_i18n::t;
use zone_core::{Platform, Switch, TunSupport};

use super::card::{card, heading, hint};
use crate::{app::AppView, bridge::Command, store::Store};

/// One switch with its title and what it does; `command` is what flipping it asks the worker.
fn toggle(
    id: &'static str,
    title: Cow<'static, str>,
    explanation: Cow<'static, str>,
    state: Switch,
    command: fn(Switch) -> Command,
    cx: &Context<AppView>,
) -> Div {
    div()
        .h_flex()
        .items_center()
        .justify_between()
        .gap_3()
        .child(
            div()
                .v_flex()
                .min_w_0()
                .gap_1()
                .child(div().text_sm().child(title.clone()))
                .child(hint(explanation.into(), cx)),
        )
        .child(
            div().flex_shrink_0().child(
                Toggle::new(id)
                    .checked(state == Switch::On)
                    .accessibility_label(title.into_owned())
                    .on_click(cx.listener(move |view, on: &bool, _, _| {
                        let requested = match *on {
                            true => Switch::On,
                            false => Switch::Off,
                        };
                        view.commands.send(command(requested));
                    })),
            ),
        )
}

/// The card with the system proxy switch, and the TUN switch where the core can run TUN: not the
/// app's own core on macOS (the settings page says why).
pub(super) fn routing(store: &Store, cx: &Context<AppView>) -> Stateful<Div> {
    let system_proxy = store.system_proxy.unwrap_or(Switch::Off);
    let tun = match TunSupport::of(&store.settings.core.source, Platform::current()) {
        TunSupport::Available => Some(match store.settings.core.tun.enable {
            true => Switch::On,
            false => Switch::Off,
        }),
        TunSupport::AttachOnly => None,
    };
    card("home-routing", cx)
        .child(heading(t!("home.routing").into()))
        .child(toggle(
            "home-system-proxy",
            t!("home.system_proxy"),
            t!("home.system_proxy_hint"),
            system_proxy,
            Command::SetSystemProxy,
            cx,
        ))
        .children(tun.into_iter().flat_map(|tun| {
            [
                div()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .into_any_element(),
                toggle(
                    "home-tun",
                    t!("home.tun"),
                    t!("home.tun_hint"),
                    tun,
                    Command::SetTun,
                    cx,
                )
                .into_any_element(),
            ]
        }))
}
