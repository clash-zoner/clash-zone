//! The custom color panel, which the plus button after the swatches opens (see `super::accent`):
//! the color being picked beside its hex, above sliders for its hue, saturation and lightness,
//! each painted with the colors it runs through.

use gpui_kit::{
    App, Div, Entity, Hsla, SharedString, TextAlign,
    component::{
        ActiveTheme as _, Sizable as _, StyledExt as _,
        color_picker::ColorPickerState,
        input::Input,
        slider::{Slider, SliderState},
    },
    div, hsla,
    prelude::*,
    px,
};
use rust_i18n::t;

/// Bands painted along a slider, enough for its colors to read as smooth.
const BANDS: usize = 96;

/// The color being picked beside its hex, above its hue, saturation and lightness.
pub fn panel(picker: &Entity<ColorPickerState>, cx: &App) -> Div {
    let state = picker.read(cx);
    let color = state.displayed_color().unwrap_or_default();
    let sliders = state.sliders();
    let (muted, clear) = (cx.theme().muted_foreground, cx.theme().transparent);
    let row = |key: &'static str,
               slider: &Entity<SliderState>,
               paint: &dyn Fn(f32) -> Hsla,
               value: f32| {
        let label = SharedString::from(t!(key));
        div()
            .h_flex()
            .gap_2()
            .items_center()
            .child(
                div()
                    .w_16()
                    .text_xs()
                    .text_color(muted)
                    .child(label.clone()),
            )
            .child(
                div()
                    .relative()
                    .flex()
                    .items_center()
                    .flex_1()
                    .h_6()
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .h_2()
                            .rounded_full()
                            .overflow_hidden()
                            .h_flex()
                            // Each band runs a pixel under the next, so rounding their edges to
                            // whole pixels leaves no gap for the panel to show through.
                            .children((0..BANDS).map(|band| {
                                let along = band as f32 / (BANDS - 1) as f32;
                                div().flex_1().h_full().mr(px(-1.)).bg(paint(along))
                            })),
                    )
                    .child(
                        Slider::new(slider)
                            .flex_1()
                            .bg(clear)
                            .accessibility_label(label),
                    ),
            )
            .child(
                div()
                    .w_8()
                    .text_xs()
                    .text_color(muted)
                    .text_align(TextAlign::Right)
                    .child(format!("{value:.0}")),
            )
    };
    div()
        .v_flex()
        .gap_3()
        .child(
            div()
                .h_flex()
                .gap_2()
                .items_center()
                .child(
                    div()
                        .size_7()
                        .flex_shrink_0()
                        .rounded_md()
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(color),
                )
                .child(
                    Input::new(state.hex_input())
                        .id("settings-accent-hex")
                        .accessibility_id("settings-accent-hex")
                        .small(),
                ),
        )
        .child(row(
            "settings.appearance.accent_hue",
            sliders.hue(),
            &|hue| hsla(hue, 1., 0.5, 1.),
            color.h * 360.,
        ))
        .child(row(
            "settings.appearance.accent_saturation",
            sliders.saturation(),
            &|saturation| hsla(color.h, saturation, color.l, 1.),
            color.s * 100.,
        ))
        .child(row(
            "settings.appearance.accent_lightness",
            sliders.lightness(),
            &|lightness| hsla(color.h, color.s, lightness, 1.),
            color.l * 100.,
        ))
}
