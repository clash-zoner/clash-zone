//! Assets the window loads: the kit's default icons plus the few extra Lucide icons the app uses
//! (ISC, see `assets/icons/LICENSE-LUCIDE`), embedded one by one instead of the full catalog.

use std::borrow::Cow;

use gpui_kit::{AssetSource, Result, SharedString};

/// Icons outside the kit's default set, by the path `IconName::path` asks for.
const ICONS: [(&str, &[u8]); 16] = [
    (
        "icons/activity.svg",
        include_bytes!("../assets/icons/activity.svg"),
    ),
    (
        "icons/cable.svg",
        include_bytes!("../assets/icons/cable.svg"),
    ),
    (
        "icons/database.svg",
        include_bytes!("../assets/icons/database.svg"),
    ),
    (
        "icons/file-text.svg",
        include_bytes!("../assets/icons/file-text.svg"),
    ),
    (
        "icons/gauge.svg",
        include_bytes!("../assets/icons/gauge.svg"),
    ),
    (
        "icons/house.svg",
        include_bytes!("../assets/icons/house.svg"),
    ),
    ("icons/link.svg", include_bytes!("../assets/icons/link.svg")),
    ("icons/list.svg", include_bytes!("../assets/icons/list.svg")),
    (
        "icons/power.svg",
        include_bytes!("../assets/icons/power.svg"),
    ),
    (
        "icons/scroll-text.svg",
        include_bytes!("../assets/icons/scroll-text.svg"),
    ),
    (
        "icons/server.svg",
        include_bytes!("../assets/icons/server.svg"),
    ),
    (
        "icons/shield-check.svg",
        include_bytes!("../assets/icons/shield-check.svg"),
    ),
    (
        "icons/square-pen.svg",
        include_bytes!("../assets/icons/square-pen.svg"),
    ),
    (
        "icons/trash.svg",
        include_bytes!("../assets/icons/trash.svg"),
    ),
    ("icons/x.svg", include_bytes!("../assets/icons/x.svg")),
    ("icons/zap.svg", include_bytes!("../assets/icons/zap.svg")),
];

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match ICONS.iter().find(|(icon, _)| *icon == path) {
            Some((_, bytes)) => Ok(Some(Cow::Borrowed(bytes))),
            None => gpui_kit::assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        gpui_kit::assets::Assets.list(path).map(|listed| {
            let mut all: Vec<SharedString> = listed
                .into_iter()
                .chain(
                    ICONS
                        .iter()
                        .map(|(icon, _)| *icon)
                        .filter(|icon| icon.starts_with(path))
                        .map(SharedString::from),
                )
                .collect();
            all.sort();
            all.dedup();
            all
        })
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{AssetSource as _, assets::IconName};

    use super::Assets;

    #[test]
    fn every_icon_the_app_names_loads() {
        let names = [
            IconName::Activity,
            IconName::Cable,
            IconName::Database,
            IconName::FileText,
            IconName::Gauge,
            IconName::House,
            IconName::Link,
            IconName::List,
            IconName::Power,
            IconName::ScrollText,
            IconName::Server,
            IconName::ShieldCheck,
            IconName::SquarePen,
            IconName::Trash,
            IconName::X,
            IconName::Zap,
            IconName::Globe,
            IconName::Folder,
            IconName::Settings,
            // The kit's own, as the settings menu's.
            IconName::Cpu,
            IconName::Settings2,
            IconName::Info,
            IconName::ChevronUp,
        ];
        let missing: Vec<_> = names
            .into_iter()
            .map(IconName::path)
            .filter(|path| !matches!(Assets.load(path), Ok(Some(_))))
            .collect();
        assert_eq!(missing, Vec::<gpui_kit::SharedString>::new());
    }
}
