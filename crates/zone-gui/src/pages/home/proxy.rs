//! The first policy group, the node it uses, and that node's delay.

use gpui_kit::{
    Context, Div, SharedString, Stateful,
    base::TestSupportExt as _,
    component::{ActiveTheme as _, StyledExt as _, button::Button},
    div,
    prelude::*,
};
use rust_i18n::t;

use super::card::{UNKNOWN, card, field, heading};
use crate::{
    app::AppView,
    bridge::{Command, Commands, DelayTarget},
    store::{DelayState, Store},
};

pub(super) fn proxy(store: &Store, commands: &Commands, cx: &Context<AppView>) -> Stateful<Div> {
    let Some(group) = store.groups().into_iter().next() else {
        return card("home-proxy", cx)
            .child(heading(t!("home.proxy").into()))
            .child(
                div()
                    .id("home-proxy-empty")
                    .test_support()
                    .accessibility_id("home-proxy-empty")
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(t!("home.proxy_none").to_string()),
            );
    };
    // A group that picks per request has no selection to test, so its own delay stands in.
    let target = group.now.clone().unwrap_or_else(|| group.name.clone());
    let delay = store.delay(&target, jiff::Timestamp::now());
    let delay_text: SharedString = match delay {
        Some(DelayState::Measured(ms)) => t!("home.proxy_delay_ms", ms = ms).into(),
        Some(DelayState::Testing) => t!("home.proxy_testing").into(),
        Some(DelayState::Failed) => t!("home.proxy_timeout").into(),
        None => UNKNOWN.into(),
    };
    let testing = delay == Some(DelayState::Testing);
    let commands = commands.clone();
    card("home-proxy", cx)
        .child(heading(t!("home.proxy").into()))
        .child(field(
            "home-proxy-group",
            t!("home.proxy_group").into(),
            group.name.clone().into(),
            cx,
        ))
        .child(field(
            "home-proxy-selected",
            t!("home.proxy_selected").into(),
            group
                .now
                .clone()
                .unwrap_or_else(|| UNKNOWN.to_owned())
                .into(),
            cx,
        ))
        .child(field(
            "home-proxy-delay",
            t!("home.proxy_delay").into(),
            delay_text,
            cx,
        ))
        .child(
            div().h_flex().child(
                Button::new("home-proxy-test")
                    .label(t!("home.proxy_test"))
                    .loading(testing)
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.store.update(cx, |store, cx| {
                            store.mark_testing([target.clone()]);
                            cx.notify();
                        });
                        commands.send(Command::TestDelay(DelayTarget::Proxy(target.clone())));
                    })),
            ),
        )
}
