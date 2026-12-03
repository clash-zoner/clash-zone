//! The title bar, and the screen shown when the core could not start.

use gpui_kit::{
    AnyElement, Context, Hsla, IntoElement, SharedString,
    base::TestSupportExt as _,
    component::{
        ActiveTheme as _, StyledExt as _, TitleBar,
        button::{Button, ButtonVariants as _},
    },
    div,
    prelude::*,
    px,
};
use rust_i18n::t;
use zone_core::{CoreState, Switch};

use crate::app::{AppView, Page};

/// What the status pill says about the core, and its dot's color.
fn core_status(state: &CoreState, cx: &gpui_kit::App) -> (SharedString, Hsla) {
    match state {
        CoreState::Running { version } => (
            t!("core.running", version = version).into(),
            cx.theme().success,
        ),
        CoreState::Attached { version } => (
            t!("core.attached", version = version).into(),
            cx.theme().success,
        ),
        CoreState::Starting => (t!("core.starting").into(), cx.theme().warning),
        CoreState::Restarting { attempt, .. } => (
            t!("core.restarting", attempt = attempt).into(),
            cx.theme().warning,
        ),
        CoreState::Failed { .. } => (t!("core.failed").into(), cx.theme().danger),
        CoreState::Stopped => (t!("core.stopped").into(), cx.theme().muted_foreground),
    }
}

pub fn title_bar(view: &AppView, cx: &Context<AppView>) -> impl IntoElement {
    let store = view.store.read(cx);
    let (status, color) = core_status(&store.core, cx);
    let mode = store.configs.as_ref().map(|configs| match configs.mode {
        mihomo_client::Mode::Rule => t!("mode.rule"),
        mihomo_client::Mode::Global => t!("mode.global"),
        mihomo_client::Mode::Direct => t!("mode.direct"),
    });
    let proxy = match store.system_proxy {
        Some(Switch::On) => Some(t!("title.system_proxy_on")),
        Some(Switch::Off) | None => None,
    };
    let chip = |id: &'static str, text: SharedString| {
        div()
            .id(id)
            .test_support()
            .accessibility_id(id)
            .px_2()
            .py(px(2.))
            .rounded_md()
            .text_xs()
            .bg(cx.theme().background)
            .border_1()
            .border_color(cx.theme().border)
            .child(text)
    };
    TitleBar::new()
        .h(px(44.))
        .border_b_0()
        .bg(cx.theme().muted)
        .child(
            div()
                .h_flex()
                .w_full()
                .items_center()
                .gap_3()
                .children(cfg!(target_os = "macos").then(|| div().w(px(64.))))
                .child(div().text_base().child("clash-zone"))
                .child(
                    div()
                        .id("core-status")
                        .test_support()
                        .accessibility_id("core-status")
                        .aria_label(status.clone())
                        .h_flex()
                        .items_center()
                        .gap_1()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(div().size(px(7.)).rounded_full().bg(color))
                        .child(status),
                )
                .children(mode.map(|mode| chip("title-mode", mode.into())))
                .children(proxy.map(|proxy| chip("title-system-proxy", proxy.into()))),
        )
}

/// Shown in place of the home page when the core could not start: the reason, and the way to
/// settings, where saving starts it again.
pub fn start_failed(reason: String, cx: &Context<AppView>) -> AnyElement {
    div()
        .v_flex()
        .gap_4()
        .p_6()
        .child(crate::pages::title(t!("start_failed.title")))
        .child(t!("start_failed.hint").to_string())
        .child(
            div()
                .id("start-failed-reason")
                .test_support()
                .accessibility_id("start-failed-reason")
                .p_3()
                .rounded_lg()
                .bg(cx.theme().muted)
                .font_family("monospace")
                .text_sm()
                .child(reason),
        )
        .child(
            div().child(
                Button::new("open-settings")
                    .primary()
                    .label(t!("start_failed.open_settings"))
                    .on_click(cx.listener(|view, _, window, cx| {
                        view.navigate(Page::Settings, window, cx);
                    })),
            ),
        )
        .into_any_element()
}
