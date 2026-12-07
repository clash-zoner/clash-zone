//! The traffic meter in the title bar: the last minute's rates as a small graph, with the current
//! ones beside it on one line, so the meter fits the bar's height. Clicking it opens the home page, whose traffic card graphs them in full.

use gpui_kit::{
    Context, Hsla, IntoElement, MouseButton, Role, SharedString,
    base::TestSupportExt as _,
    component::{ActiveTheme as _, StyledExt as _, chart::AreaChart},
    div,
    prelude::*,
    px,
};
use mihomo_client::Traffic;

use crate::{
    app::{AppView, Page},
    format,
};

/// The graph's size, and how many samples it shows: the last minute.
const GRAPH_WIDTH: f32 = 56.;
const GRAPH_HEIGHT: f32 = 18.;
const GRAPH_SAMPLES: usize = 60;

/// One rate, after a dot in its series' color, so the rates are the graph's legend. As wide as most
/// rates, so the meter does not change size every second.
fn rate(text: String, color: Hsla) -> impl IntoElement {
    div()
        .h_flex()
        .min_w(px(68.))
        .items_center()
        .gap_1p5()
        .child(div().size(px(6.)).rounded_full().bg(color))
        .child(text)
}

pub fn meter(view: &AppView, cx: &Context<AppView>) -> impl IntoElement {
    let theme = cx.theme();
    let traffic = &view.store.read(cx).traffic;
    let recent: Vec<Traffic> = traffic
        .iter()
        .skip(traffic.len().saturating_sub(GRAPH_SAMPLES))
        .copied()
        .collect();
    let latest = recent.last().copied().unwrap_or_default();
    let (up, down) = (format::rate(latest.up), format::rate(latest.down));
    // The graph's place is kept until there are two samples to draw, so nothing moves then.
    let graph = div()
        .w(px(GRAPH_WIDTH))
        .h(px(GRAPH_HEIGHT))
        .flex_shrink_0()
        .children((recent.len() > 1).then(|| {
            div()
                .id("traffic-graph")
                .test_support()
                .accessibility_id("traffic-graph")
                .size_full()
                .child(
                    AreaChart::new(recent.into_iter().enumerate().collect::<Vec<_>>())
                        .appear(false)
                        .interactive(false)
                        .grid(false)
                        .x_axis(false)
                        .x(|(index, _): &(usize, Traffic)| index.to_string())
                        .y(|(_, sample): &(usize, Traffic)| sample.down as f64)
                        .stroke(theme.primary)
                        .fill(theme.primary.opacity(0.2))
                        .linear()
                        .y(|(_, sample): &(usize, Traffic)| sample.up as f64)
                        .stroke(theme.success)
                        .fill(theme.success.opacity(0.2))
                        .linear(),
                )
        }));
    // A canvas box with a hairline on the title bar's muted surface; the hairline turns coral
    // under the pointer.
    div()
        .id("traffic-meter")
        .test_support()
        .accessibility_id("traffic-meter")
        .role(Role::Button)
        .aria_label(SharedString::from(format!("↑ {up} ↓ {down}")))
        .h_flex()
        .flex_shrink_0()
        .items_center()
        .gap_2()
        .h(px(28.))
        .px_2()
        .rounded_md()
        .border_1()
        .border_color(theme.border)
        .bg(theme.background)
        .hover(|meter| meter.border_color(theme.primary))
        .cursor_pointer()
        .text_xs()
        .text_color(theme.muted_foreground)
        .child(graph)
        .child(rate(format!("↑ {up}"), theme.success))
        .child(rate(format!("↓ {down}"), theme.primary))
        // Keeps the press from reaching the title bar, where it would start moving the window.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(|view, _, window, cx| view.navigate(Page::Home, window, cx)))
}
