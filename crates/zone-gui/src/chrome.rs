//! The title bar, with the button that folds the sidebar and the traffic meter, and the screen
//! shown when the core could not start.

mod meter;

use gpui_kit::{
    AnimationExt as _, AnyElement, Context, Hsla, IntoElement, MouseButton, SharedString,
    SpringAnimation, Transformation,
    base::TestSupportExt as _,
    component::{
        ActiveTheme as _, StyledExt as _, TitleBar,
        button::{Button, ButtonVariants as _},
        tag::Tag,
    },
    div,
    prelude::*,
    px, radians, size, svg,
};
use rust_i18n::t;
use zone_core::{CoreState, Switch};

use crate::{
    app::AppView,
    bridge::Remedy,
    motion::{Pointer, SPRING},
    pages::settings::Subpage,
    palette,
    sidebar::Frame,
};

/// The app's mark, the cat of its icon without the tile, drawn in [`palette::mark`].
const LOGO: &[u8] = include_bytes!("../assets/logo.svg");

/// How far the mark turns counter-clockwise, in radians (about 11°), while the pointer is on it.
const TILT: f32 = -0.2;

/// How much bigger the mark grows while the pointer is on it.
const GROW: f32 = 0.15;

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

pub fn title_bar(view: &AppView, frame: Frame, cx: &Context<AppView>) -> impl IntoElement {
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
            .aria_label(text.clone())
            .child(Tag::secondary().child(text))
    };
    let layout = store.settings.ui.sidebar;
    // While the pointer is on the mark, it tilts and grows a little on the window's spring, as a
    // cat cocks its head. It moves out of its 20px box, but the pointer counts as on it only within
    // the box, so the motion cannot take it off.
    let logo = div()
        .id("title-logo")
        .flex_shrink_0()
        .on_hover(cx.listener(|view, over: &bool, _, cx| {
            view.logo = Pointer::from(*over);
            cx.notify();
        }))
        .child(
            svg()
                .data(LOGO)
                .size(px(20.))
                .text_color(palette::mark())
                .with_spring(
                    "title-logo-tilt",
                    SpringAnimation::new(SPRING).to(view.logo.phase()),
                    |logo, phase| {
                        let phase = phase.clamp(0.0..=1.0).0;
                        let scale = 1. + GROW * phase;
                        logo.with_transformation(
                            Transformation::rotate(radians(TILT * phase))
                                .with_scaling(size(scale, scale)),
                        )
                    },
                ),
        );
    // The app's mark stands over the sidebar, in a space as wide as it that folds and unfolds with
    // it, so the fold button after it marks the sidebar's right edge, where the page's frame starts.
    // The mark is centred over the sidebar's icons, folded or not. On macOS the window's buttons
    // sit over the corner, and the mark starts after them. The space never clips: the mark always
    // fits in it, and when tilted it reaches past its own box.
    let brand = div()
        .h_flex()
        .flex_shrink_0()
        .items_center()
        .gap_2()
        .map(|brand| match cfg!(target_os = "macos") {
            true => brand.min_w(px(92.)).child(div().flex_shrink_0().w(px(64.))),
            false => brand.pl(px(14.)),
        })
        .w(frame.width())
        .child(logo);
    TitleBar::new()
        .h(px(44.))
        .pl_0()
        .border_b_0()
        .bg(cx.theme().muted)
        .child(
            div()
                .h_flex()
                .w_full()
                .items_center()
                .child(brand)
                .child(
                    div()
                        .h_flex()
                        .flex_1()
                        .min_w_0()
                        // In a window too narrow for all of the bar, the chips here are cut off
                        // rather than run under the meter and the core's state.
                        .overflow_hidden()
                        .items_center()
                        .gap_3()
                        // Keeps the press from reaching the title bar, where it would start
                        // moving the window.
                        .child(
                            div()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(crate::sidebar::toggle(layout, cx)),
                        )
                        .children(proxy.map(|proxy| chip("title-system-proxy", proxy.into()))),
                )
                // The traffic, the proxy mode and the core's state stand at the right, before any window
                // controls.
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_3()
                        .ml_auto()
                        .mr_3()
                        .flex_shrink_0()
                        .child(meter::meter(view, cx))
                        .children(mode.map(|mode| chip("title-mode", mode.into())))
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
                        ),
                ),
        )
}

/// Shown in place of the home page when the core could not start: the reason, and the way to
/// settings, where saving starts it again. When no core was there to start, a download of the
/// latest release comes first; the settings hold its mirror and proxy.
pub fn start_failed(
    reason: String,
    remedy: Remedy,
    view: &AppView,
    cx: &Context<AppView>,
) -> AnyElement {
    let (hint, offer) = match remedy {
        Remedy::DownloadCore => (
            t!("start_failed.download_hint"),
            Some(crate::pages::settings::download_offer(
                view.store.read(cx),
                cx,
            )),
        ),
        Remedy::Settings => (t!("start_failed.hint"), None),
    };
    let settings = Button::new("open-settings")
        .label(t!("start_failed.open_settings"))
        .on_click(cx.listener(|view, _, window, cx| {
            view.open_settings(Subpage::Core, window, cx);
        }));
    div()
        .v_flex()
        .gap_4()
        .p_6()
        .child(crate::pages::title(t!("start_failed.title")))
        .child(hint.to_string())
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
        .children(offer)
        .child(div().child(match remedy {
            Remedy::Settings => settings.primary(),
            Remedy::DownloadCore => settings,
        }))
        .into_any_element()
}
