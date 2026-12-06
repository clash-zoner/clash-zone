//! Appearance: theme, colors, accent color, font and language, and what closing the window does.
//!
//! Saving is all this page does: the app re-applies the appearance whenever the settings arrive.

use std::cell::RefCell;

use gpui_kit::{
    AnyElement, Context, Entity, Hsla, Rgba,
    base::TestSupportExt as _,
    component::{
        StyledExt as _,
        button::Button,
        color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState},
    },
    div,
    prelude::*,
    rgb,
};
use rust_i18n::t;
use zone_core::{Palette, Settings, Switch, ThemeMode};

use super::widgets::{Binder, Choice, Pick, pick_row, save, section, setting, switch_row, toggled};
use crate::{
    app::{AppView, Draft},
    locale::Locale,
};

pub struct Controls {
    theme: Pick<ThemeMode>,
    palette: Pick<Palette>,
    accent: Entity<ColorPickerState>,
    font: Pick<Option<String>>,
    language: Pick<Option<Locale>>,
}

/// An accent as `#rrggbb`.
fn hex(color: Hsla) -> String {
    let Rgba { r, g, b, .. } = color.into();
    let byte = |channel: f32| (channel * 255.).round() as u8;
    let (r, g, b) = (byte(r), byte(g), byte(b));
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// The color an accent setting spells, if it is `#rrggbb`.
fn color(accent: &str) -> Option<Hsla> {
    accent
        .strip_prefix('#')
        .and_then(|digits| u32::from_str_radix(digits, 16).ok())
        .map(|digits| rgb(digits).into())
}

impl Controls {
    pub fn new(binder: &mut Binder) -> Self {
        let window = &mut *binder.window;
        let accent = binder.cx.new(|cx| ColorPickerState::new(window, cx));
        let subscription = binder.cx.subscribe_in(
            &accent,
            binder.window,
            // The sliders report every step of a drag: the accent shows at once and is saved once
            // the drag stands still.
            |view, _, event: &ColorPickerEvent, _, cx| match event {
                ColorPickerEvent::Change(picked) => {
                    let accent = picked.map(hex);
                    let palette = view.store.read(cx).settings_to_change().ui.palette;
                    crate::palette::apply(palette, accent.as_deref(), cx);
                    cx.refresh_windows();
                    view.save_later(Draft::Accent(accent), cx);
                }
            },
        );
        binder.subscriptions.push(subscription);
        // Refilled only when the saved accent changed, so settings that arrive while a drag
        // waits to be saved do not put the picker back.
        let (filled, before) = (accent.clone(), RefCell::new(None));
        binder.fills.push(Box::new(move |settings, window, cx| {
            let saved = settings.ui.accent.clone();
            match before.replace(Some(saved.clone())) == Some(saved.clone()) {
                true => {}
                false => filled.update(cx, |picker, cx| match saved.as_deref().and_then(color) {
                    Some(accent) => picker.set_value(accent, window, cx),
                    None => picker.clear_value(window, cx),
                }),
            }
        }));
        let mut families = binder.cx.text_system().all_font_names();
        families.sort_unstable();
        families.dedup();
        Self {
            theme: binder.pick(
                vec![
                    Choice::named("settings.appearance.theme_system", ThemeMode::System),
                    Choice::named("settings.appearance.theme_light", ThemeMode::Light),
                    Choice::named("settings.appearance.theme_dark", ThemeMode::Dark),
                ],
                |settings| Some(settings.ui.theme),
                |view, theme, cx| save(view, cx, |settings| settings.ui.theme = theme),
            ),
            palette: binder.pick(
                vec![
                    Choice::named("settings.appearance.palette_slate", Palette::Slate),
                    Choice::named("settings.appearance.palette_clay", Palette::Clay),
                ],
                |settings| Some(settings.ui.palette),
                |view, palette, cx| save(view, cx, |settings| settings.ui.palette = palette),
            ),
            accent,
            font: binder.search_pick(
                std::iter::once(Choice::named("settings.appearance.default", None))
                    .chain(
                        families
                            .into_iter()
                            .filter(|family| !family.starts_with('.'))
                            .map(|family| Choice::text(family.clone(), Some(family))),
                    )
                    .collect(),
                |settings| Some(settings.ui.font_family.clone()),
                |view, family, cx| save(view, cx, |settings| settings.ui.font_family = family),
            ),
            language: binder.pick(
                std::iter::once(Choice::named("settings.appearance.language_system", None))
                    .chain(
                        Locale::ALL
                            .into_iter()
                            .map(|locale| Choice::text(locale.native_name(), Some(locale))),
                    )
                    .collect(),
                |settings| Some(settings.ui.language.as_deref().and_then(Locale::from_code)),
                |view, locale, cx| {
                    save(view, cx, |settings| {
                        settings.ui.language = locale.map(|locale| locale.code().to_owned())
                    })
                },
            ),
        }
    }
}

pub fn render(controls: &Controls, settings: &Settings, cx: &Context<AppView>) -> AnyElement {
    section(
        "settings-appearance",
        [
            pick_row(
                t!("settings.appearance.theme"),
                t!("settings.appearance.theme_hint"),
                &controls.theme,
                "settings-theme",
                cx,
            ),
            pick_row(
                t!("settings.appearance.palette"),
                t!("settings.appearance.palette_hint"),
                &controls.palette,
                "settings-palette",
                cx,
            ),
            setting(
                t!("settings.appearance.accent"),
                t!("settings.appearance.accent_hint"),
                div()
                    .h_flex()
                    .gap_2()
                    .child(
                        div()
                            .id("settings-accent")
                            .test_support()
                            .accessibility_id("settings-accent")
                            .child(
                                ColorPicker::new(&controls.accent)
                                    .accessibility_label(t!("settings.appearance.accent")),
                            ),
                    )
                    .child(
                        Button::new("settings-accent-reset")
                            .accessibility_id("settings-accent-reset")
                            .label(t!("settings.appearance.accent_reset"))
                            .on_click(cx.listener(|view, _, _, cx| {
                                save(view, cx, |settings| settings.ui.accent = None)
                            })),
                    ),
                cx,
            ),
            pick_row(
                t!("settings.appearance.font"),
                t!("settings.appearance.font_hint"),
                &controls.font,
                "settings-font",
                cx,
            ),
            pick_row(
                t!("settings.appearance.language"),
                t!("settings.appearance.language_hint"),
                &controls.language,
                "settings-language",
                cx,
            ),
            switch_row(
                t!("settings.appearance.close_to_tray"),
                t!("settings.appearance.close_to_tray_hint"),
                "settings-close-to-tray",
                toggled(settings.ui.close_to_tray),
                |settings, switch| settings.ui.close_to_tray = switch == Switch::On,
                cx,
            ),
        ],
        cx,
    )
}
