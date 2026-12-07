//! The accent row: a swatch for each palette's own color and for each ready-made accent, the
//! custom color once one was chosen, and the plus button that opens the custom color panel (see
//! [`super::custom`]).
//!
//! A palette's swatch saves that palette without an accent; any other saves its color as the
//! accent, which goes on the slate grays (see [`crate::palette::apply`]). The chosen swatch is
//! ringed, and screen readers hear the row as a radio group named after the colors.

use std::{cell::Cell, f32::consts::FRAC_PI_4, rc::Rc};

use gpui_kit::{
    Anchor, Context, Div, Entity, Hsla, Role, SharedString,
    assets::IconName,
    base::{ColorSwatch, TestSupportExt as _},
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _,
        button::Button,
        color_picker::{ColorPickerEvent, ColorPickerState},
        popover::Popover,
        tooltip::Tooltip,
    },
    div,
    prelude::*,
    px, radians,
};
use rust_i18n::t;
use zone_core::{Palette, Settings, UiSettings};

use super::super::widgets::{Binder, save};
use crate::{
    app::{AppView, Draft},
    palette::{self, Preset},
};

/// What a swatch stands for, and so what choosing it saves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Swatch {
    /// A palette in its own primary color, without an accent.
    Own(Palette),
    Preset(Preset),
    /// A color picked in the custom panel: the one slot for it, whichever color it holds.
    Custom,
}

impl Swatch {
    /// The swatch the settings choose, and the primary color they give the theme: the palette's
    /// own without an accent, else the preset that is the accent, else the accent as the custom
    /// color. An accent that does not parse leaves the palette's own, as it does on the theme.
    fn chosen(ui: &UiSettings) -> (Self, Hsla) {
        match ui.accent.as_deref().and_then(palette::color) {
            None => (Self::Own(ui.palette), palette::own(ui.palette)),
            Some(accent) => (
                Preset::ALL
                    .into_iter()
                    .find(|preset| preset.color() == accent)
                    .map_or(Self::Custom, Self::Preset),
                accent,
            ),
        }
    }
}

/// The custom color panel's state, and the custom color among the swatches.
pub struct Custom {
    picker: Entity<ColorPickerState>,
    /// The custom color the settings chose last, which stays among the swatches while a palette's
    /// color or a preset is chosen, until the window closes. It changes only while the panel is
    /// shut: a swatch joining the row moves the plus button, and the panel with it.
    last: Rc<Cell<Option<Hsla>>>,
}

/// The custom color panel. A color picked there shows at once and becomes the accent: the sliders
/// report every step of a drag, so a drag is saved once it stands still or the panel closes, and
/// Enter in the hex field, which closes the panel, saves at once.
pub fn custom(binder: &mut Binder) -> Custom {
    let window = &mut *binder.window;
    let picker = binder.cx.new(|cx| ColorPickerState::new(window, cx));
    let subscription = binder.cx.subscribe_in(
        &picker,
        binder.window,
        |view, state, event: &ColorPickerEvent, _, cx| match event {
            ColorPickerEvent::Change(Some(color)) => {
                let accent = palette::hex(*color);
                let saved = view.store.read(cx).settings_to_change().ui.palette;
                palette::apply(saved, Some(&accent), cx);
                cx.refresh_windows();
                view.save_later(Draft::Accent(Some(accent)), cx);
                match state.read(cx).is_open() {
                    true => {}
                    false => view.flush(cx),
                }
            }
            ColorPickerEvent::Change(None) => {}
        },
    );
    binder.subscriptions.push(subscription);
    let last = Rc::new(Cell::new(None));
    let (filled, open) = (Rc::clone(&last), picker.clone());
    binder.fills.push(Box::new(move |settings, window, cx| {
        if let (false, (Swatch::Custom, color)) =
            (open.read(cx).is_open(), Swatch::chosen(&settings.ui))
        {
            match filled.replace(Some(color)) == Some(color) {
                true => {}
                false => window.refresh(),
            }
        }
    }));
    Custom { picker, last }
}

/// The swatches with the chosen one ringed, then the plus button of the custom panel.
pub fn swatches(custom: &Custom, settings: &Settings, cx: &Context<AppView>) -> Div {
    let (chosen, in_use) = Swatch::chosen(&settings.ui);
    let theme = cx.theme();
    let (ring, hover, clear) = (theme.foreground, theme.muted_foreground, theme.transparent);
    let view = cx.weak_entity();
    let swatches = [Palette::Slate, Palette::Clay]
        .map(|own| (Swatch::Own(own), palette::own(own)))
        .into_iter()
        .chain(Preset::ALL.map(|preset| (Swatch::Preset(preset), preset.color())))
        .chain(custom.last.get().map(|color| (Swatch::Custom, color)))
        .map(|(swatch, color)| {
            // The name in the swatch's ID, and the locale key of the name it is announced by.
            let (name, key) = match swatch {
                Swatch::Own(Palette::Slate) => ("slate", "settings.appearance.palette_slate"),
                Swatch::Own(Palette::Clay) => ("clay", "settings.appearance.palette_clay"),
                Swatch::Preset(Preset::Violet) => ("violet", "settings.appearance.accent_violet"),
                Swatch::Preset(Preset::Rose) => ("rose", "settings.appearance.accent_rose"),
                Swatch::Preset(Preset::Teal) => ("teal", "settings.appearance.accent_teal"),
                Swatch::Preset(Preset::Graphite) => {
                    ("graphite", "settings.appearance.accent_graphite")
                }
                Swatch::Custom => ("custom", "settings.appearance.accent_custom"),
            };
            let id = SharedString::from(format!("settings-accent-{name}"));
            let label = SharedString::from(t!(key));
            // The custom slot is ringed while the settings choose a custom color, even one picked
            // in the panel still open, which the slot shows once it closes.
            let ringed = swatch == chosen;
            let view = view.clone();
            let disc = ColorSwatch::new("swatch", color)
                .selected(ringed)
                .accessibility_label(label.clone())
                .size(px(24.))
                .p(px(2.))
                .rounded_full()
                .border_2()
                .cursor_pointer()
                .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
                .child(div().size_full().rounded_full().bg(color))
                .on_click(move |_, _, _, cx| {
                    _ = view.update(cx, |view, cx| {
                        save(view, cx, |settings| match swatch {
                            Swatch::Own(own) => {
                                settings.ui.palette = own;
                                settings.ui.accent = None;
                            }
                            Swatch::Preset(preset) => settings.ui.accent = Some(preset.accent()),
                            Swatch::Custom => settings.ui.accent = Some(palette::hex(color)),
                        })
                    });
                });
            div()
                .id(id.clone())
                .test_support()
                .accessibility_id(id)
                .child(match ringed {
                    true => disc.border_color(ring),
                    false => disc
                        .border_color(clear)
                        .hover(|style| style.border_color(hover)),
                })
        });
    div()
        .h_flex()
        .items_center()
        .gap_1p5()
        .child(
            div()
                .id("settings-accent")
                .role(Role::RadioGroup)
                .aria_label(t!("settings.appearance.accent"))
                .h_flex()
                .gap_1p5()
                .children(swatches),
        )
        .child(button(custom, in_use, cx))
}

/// The plus button and the custom color panel it opens above it, on the accent in use. While the
/// panel is open the plus turns into a cross; as it closes, what was picked is saved and joins
/// the swatches.
fn button(custom: &Custom, in_use: Hsla, cx: &Context<AppView>) -> Popover {
    let open = custom.picker.read(cx).is_open();
    let label = SharedString::from(t!("settings.appearance.accent_pick"));
    let (picker, last) = (custom.picker.clone(), Rc::clone(&custom.last));
    let popover = Popover::new("settings-accent-panel")
        // Above: the row lies low on the page at the window's usual height, and a panel that
        // does not fit below is pushed back over the button rather than flipped.
        .anchor(Anchor::BottomRight)
        .arrow(true)
        .w_72()
        .open(open)
        .on_open_change(
            cx.listener(move |view, open: &bool, window, cx| match open {
                true => picker.update(cx, |picker, cx| {
                    picker.set_value(in_use, window, cx);
                    picker.set_open(true, cx);
                }),
                false => {
                    picker.update(cx, |picker, cx| picker.set_open(false, cx));
                    view.flush(cx);
                    let saved = &view.store.read(cx).settings_to_change().ui;
                    if let (Swatch::Custom, color) = Swatch::chosen(saved) {
                        last.set(Some(color));
                    }
                    cx.notify();
                }
            }),
        )
        .trigger(
            Button::new("settings-accent-pick")
                .accessibility_id("settings-accent-pick")
                .small()
                .rounded(px(12.))
                .icon(Icon::new(IconName::Plus).rotate(radians(match open {
                    true => FRAC_PI_4,
                    false => 0.,
                })))
                .tooltip(label.clone())
                .accessibility_label(label),
        );
    match open {
        true => popover.child(super::custom::panel(&custom.picker, cx)),
        false => popover,
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::rgb;
    use zone_core::{Palette, UiSettings};

    use super::Swatch;
    use crate::palette::{self, Preset};

    /// A preset is found whatever the case of the accent's digits, any other color is the custom
    /// one, and an accent that does not parse leaves the palette's own.
    #[test]
    fn the_settings_choose_a_swatch_and_the_color_in_use() {
        let ui = |palette: Palette, accent: Option<&str>| UiSettings {
            palette,
            accent: accent.map(str::to_owned),
            ..UiSettings::default()
        };
        assert_eq!(
            [
                Swatch::chosen(&ui(Palette::Clay, None)),
                Swatch::chosen(&ui(Palette::Clay, Some("#8057C7"))),
                Swatch::chosen(&ui(Palette::Slate, Some("#3366cc"))),
                Swatch::chosen(&ui(Palette::Clay, Some("blue"))),
            ],
            [
                (Swatch::Own(Palette::Clay), palette::own(Palette::Clay)),
                (Swatch::Preset(Preset::Violet), Preset::Violet.color()),
                (Swatch::Custom, rgb(0x3366cc).into()),
                (Swatch::Own(Palette::Clay), palette::own(Palette::Clay)),
            ]
        );
    }
}
