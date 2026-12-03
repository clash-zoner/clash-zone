//! The pieces every Home card is made of: the surface, its heading, and label/value rows.

use gpui_kit::{
    App, Div, SharedString, Stateful,
    base::TestSupportExt as _,
    component::{ActiveTheme as _, StyledExt as _},
    div,
    prelude::*,
    px,
};

/// What stands in for a value that is not known yet.
pub(super) const UNKNOWN: &str = "—";

/// A line of cards that wraps onto the next line when the window is narrow.
pub(super) fn row() -> Div {
    div().h_flex().flex_wrap().items_stretch().gap_4()
}

/// An empty card: a bordered surface to put a heading and rows in.
pub(super) fn card(id: &'static str, cx: &App) -> Stateful<Div> {
    div()
        .id(id)
        .v_flex()
        .flex_1()
        .min_w(px(280.))
        .gap_3()
        .p_4()
        .rounded_xl()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().muted)
}

/// A card's heading.
pub(super) fn heading(text: SharedString) -> Div {
    div().text_base().font_medium().child(text)
}

/// Small print under a control.
pub(super) fn hint(text: SharedString, cx: &App) -> Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text)
}

/// A label with its value at the other end; a test finds the value by `id` and reads it as the
/// element's label.
pub(super) fn field(id: &'static str, label: SharedString, value: SharedString, cx: &App) -> Div {
    div()
        .h_flex()
        .justify_between()
        .gap_3()
        .text_sm()
        .child(div().text_color(cx.theme().muted_foreground).child(label))
        .child(
            div()
                .id(id)
                .test_support()
                .accessibility_id(id)
                .aria_label(value.clone())
                .min_w_0()
                .text_right()
                .child(value),
        )
}
