//! The interface language: chosen in settings or taken from the system.

use gpui_kit::{App, base::LayoutDirection};

/// The languages the interface ships in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Locale {
    En,
    ZhCn,
    ZhTw,
    Ja,
    Ko,
    Ru,
    De,
    Es,
    Pt,
    Tr,
    Id,
    Fa,
    Ar,
    Tt,
}

impl Locale {
    pub const ALL: [Self; 14] = [
        Self::En,
        Self::ZhCn,
        Self::ZhTw,
        Self::Ja,
        Self::Ko,
        Self::Ru,
        Self::De,
        Self::Es,
        Self::Pt,
        Self::Tr,
        Self::Id,
        Self::Fa,
        Self::Ar,
        Self::Tt,
    ];

    /// The code used in settings and in the locale files.
    pub const fn code(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::ZhCn => "zh-CN",
            Self::ZhTw => "zh-TW",
            Self::Ja => "ja",
            Self::Ko => "ko",
            Self::Ru => "ru",
            Self::De => "de",
            Self::Es => "es",
            Self::Pt => "pt",
            Self::Tr => "tr",
            Self::Id => "id",
            Self::Fa => "fa",
            Self::Ar => "ar",
            Self::Tt => "tt",
        }
    }

    /// The language's name in itself, for the language picker.
    pub const fn native_name(self) -> &'static str {
        match self {
            Self::En => "English",
            Self::ZhCn => "简体中文",
            Self::ZhTw => "繁體中文",
            Self::Ja => "日本語",
            Self::Ko => "한국어",
            Self::Ru => "Русский",
            Self::De => "Deutsch",
            Self::Es => "Español",
            Self::Pt => "Português",
            Self::Tr => "Türkçe",
            Self::Id => "Bahasa Indonesia",
            Self::Fa => "فارسی",
            Self::Ar => "العربية",
            Self::Tt => "Татарча",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|locale| locale.code() == code)
    }

    /// The system's language from `LANGUAGE`, `LC_ALL`, `LC_MESSAGES` or `LANG`, English when
    /// none of them names a shipped language.
    pub fn detect(get: impl Fn(&str) -> Option<String>) -> Self {
        let value = ["LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG"]
            .into_iter()
            .filter_map(get)
            .find(|value| !value.is_empty())
            .unwrap_or_default()
            .to_ascii_lowercase()
            .replace('_', "-");
        let traditional = ["zh-tw", "zh-hk", "zh-mo", "zh-hant"]
            .iter()
            .any(|prefix| value.starts_with(prefix));
        match (traditional, value.get(..2).unwrap_or_default()) {
            (true, _) => Self::ZhTw,
            (false, "zh") => Self::ZhCn,
            (false, prefix) => Self::ALL
                .into_iter()
                .find(|locale| locale.code() == prefix)
                .unwrap_or(Self::En),
        }
    }

    /// The setting's language when it names one, else the system's.
    pub fn choose(setting: Option<&str>) -> Self {
        setting
            .and_then(Self::from_code)
            .unwrap_or_else(|| Self::detect(|name| std::env::var(name).ok()))
    }

    /// The UI font family to pin for this language: the first of its candidates that is installed.
    ///
    /// Chinese, Japanese and Korean share code points whose glyphs differ by region, and the
    /// system font's fallback picks one region whatever the interface language is. Naming the
    /// regional family draws each language's own forms. Other languages keep the system font.
    pub fn ui_font(self, installed: &[String]) -> Option<&'static str> {
        let candidates: &[&'static str] = match self {
            Self::ZhCn => &[
                "PingFang SC",
                "Noto Sans CJK SC",
                "Source Han Sans SC",
                "Noto Sans SC",
            ],
            Self::ZhTw => &[
                "PingFang TC",
                "Noto Sans CJK TC",
                "Source Han Sans TC",
                "Noto Sans TC",
            ],
            Self::Ja => &[
                "Hiragino Sans",
                "Noto Sans CJK JP",
                "Source Han Sans JP",
                "Noto Sans JP",
            ],
            Self::Ko => &[
                "Apple SD Gothic Neo",
                "Noto Sans CJK KR",
                "Source Han Sans KR",
                "Noto Sans KR",
            ],
            Self::En
            | Self::Ru
            | Self::De
            | Self::Es
            | Self::Pt
            | Self::Tr
            | Self::Id
            | Self::Fa
            | Self::Ar
            | Self::Tt => &[],
        };
        candidates
            .iter()
            .copied()
            .find(|family| installed.iter().any(|name| name == family))
    }

    /// The locale the kit's own widget strings use. The kit ships its own translations for fewer
    /// languages and they cannot be added from outside, so its strings fall back to English.
    const fn kit_code(self) -> &'static str {
        match self {
            Self::Pt => "pt-BR",
            other => other.code(),
        }
    }

    /// Switch the app's and the kit's strings (no window needed).
    pub fn initialize(self) {
        rust_i18n::set_locale(self.code());
        gpui_kit::component::set_locale(self.kit_code());
    }

    /// Switch strings, redrawing every window.
    ///
    /// The layout stays left to right for every language, Arabic and Persian included: the kit
    /// mirrors its own widgets, but the pages' rows are not direction-aware yet, and a half-mirrored
    /// window reads worse than an unmirrored one. Text still runs right to left within its line.
    /// It is set explicitly because the kit otherwise follows the system's languages.
    pub fn apply(self, cx: &mut App) {
        self.initialize();
        LayoutDirection::Ltr.set_global(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::Locale;

    #[test]
    fn detects_the_system_language() {
        let detect = |value: &'static str| {
            Locale::detect(move |name| (name == "LANG").then(|| value.to_owned()))
        };
        assert_eq!(
            [
                "zh_CN.UTF-8",
                "zh_TW.UTF-8",
                "zh-Hant",
                "ja_JP.UTF-8",
                "pt_BR.UTF-8",
                "fa_IR",
                "fr_FR.UTF-8",
                "",
            ]
            .map(detect),
            [
                Locale::ZhCn,
                Locale::ZhTw,
                Locale::ZhTw,
                Locale::Ja,
                Locale::Pt,
                Locale::Fa,
                Locale::En,
                Locale::En,
            ]
        );
    }

    #[test]
    fn codes_round_trip() {
        assert_eq!(
            Locale::ALL.map(|locale| Locale::from_code(locale.code())),
            Locale::ALL.map(Some)
        );
    }

    #[test]
    fn cjk_languages_pin_their_regional_family_when_installed() {
        let installed = [
            "DejaVu Sans",
            "Noto Sans CJK JP",
            "Noto Sans CJK SC",
            "PingFang TC",
        ]
        .map(str::to_owned);
        assert_eq!(
            [
                Locale::ZhCn,
                Locale::ZhTw,
                Locale::Ja,
                Locale::Ko,
                Locale::En
            ]
            .map(|locale| locale.ui_font(&installed)),
            [
                Some("Noto Sans CJK SC"),
                Some("PingFang TC"),
                Some("Noto Sans CJK JP"),
                None,
                None,
            ]
        );
    }

    #[test]
    fn every_language_ships_its_own_strings() {
        // The twelve languages beyond en and zh-CN live in one-language files (`ja.yml`); this
        // catches a file rust-i18n does not load, which would quietly fall back to English.
        let english = rust_i18n::t!("nav.settings", locale = "en");
        let untranslated: Vec<_> = Locale::ALL
            .into_iter()
            .filter(|locale| *locale != Locale::En)
            .filter(|locale| rust_i18n::t!("nav.settings", locale = locale.code()) == english)
            .collect();
        assert_eq!(untranslated, Vec::<Locale>::new());
    }
}
