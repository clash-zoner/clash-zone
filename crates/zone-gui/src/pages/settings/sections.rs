//! The subpages of the settings page, each a row of the sidebar's settings menu, and the sections
//! each one shows. The page shows one subpage at a time.

use rust_i18n::t;

/// One subpage of the settings page, in the menu's order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Subpage {
    #[default]
    General,
    Core,
    Data,
    About,
}

impl Subpage {
    pub const ALL: [Self; 4] = [Self::General, Self::Core, Self::Data, Self::About];

    /// The id of the subpage's menu row, `nav-settings-<id>`.
    pub const fn id(self) -> &'static str {
        match self {
            Self::Core => "core",
            Self::Data => "data",
            Self::General => "general",
            Self::About => "about",
        }
    }

    pub fn title(self) -> String {
        match self {
            Self::Core => t!("settings.core.title"),
            Self::Data => t!("settings.page.data"),
            Self::General => t!("settings.page.general"),
            Self::About => t!("settings.about.title"),
        }
        .to_string()
    }

    /// The sections the subpage shows, top to bottom. Start at login is left out where it has
    /// nothing to switch (see `login::render`).
    pub const fn sections(self) -> &'static [Section] {
        match self {
            Self::General => &[Section::Appearance, Section::Login, Section::Shortcuts],
            Self::Core => &[Section::Core, Section::Tun, Section::Network],
            Self::Data => &[Section::Subscriptions, Section::Backup, Section::Statistics],
            Self::About => &[Section::About],
        }
    }
}

/// One card of the settings page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Section {
    Core,
    Tun,
    Network,
    Subscriptions,
    Backup,
    Statistics,
    Appearance,
    Login,
    Shortcuts,
    About,
}

impl Section {
    /// The heading over the card, on a subpage of more than one.
    pub fn title(self) -> String {
        match self {
            Self::Core => t!("settings.core.title"),
            Self::Tun => t!("settings.tun.title"),
            Self::Network => t!("settings.network.title"),
            Self::Subscriptions => t!("settings.subscriptions.title"),
            Self::Backup => t!("settings.backup.title"),
            Self::Statistics => t!("settings.statistics.title"),
            Self::Appearance => t!("settings.appearance.title"),
            Self::Login => t!("settings.login.title"),
            Self::Shortcuts => t!("settings.shortcuts.title"),
            Self::About => t!("settings.about.title"),
        }
        .to_string()
    }
}
