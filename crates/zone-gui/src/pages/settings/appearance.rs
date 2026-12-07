//! Appearance: theme, accent color, font and language, and what closing the window does.
//!
//! Saving is all this page does: the app re-applies the appearance whenever the settings arrive.

mod accent;
mod custom;

use gpui_kit::{AnyElement, Context};
use rust_i18n::t;
use zone_core::{Settings, Switch, ThemeMode};

use super::widgets::{Binder, Choice, Pick, pick_row, save, section, setting, switch_row, toggled};
use crate::{app::AppView, locale::Locale};

pub struct Controls {
    theme: Pick<ThemeMode>,
    custom: accent::Custom,
    font: Pick<Option<String>>,
    language: Pick<Option<Locale>>,
}

impl Controls {
    pub fn new(binder: &mut Binder) -> Self {
        let custom = accent::custom(binder);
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
            custom,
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
            setting(
                t!("settings.appearance.accent"),
                t!("settings.appearance.accent_hint"),
                accent::swatches(&controls.custom, settings, cx),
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
