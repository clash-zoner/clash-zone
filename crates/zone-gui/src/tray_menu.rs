//! The tray menu as data, drawn by both tray backends: a StatusNotifierItem on Linux (on the
//! worker) and an `NSStatusItem` on macOS (on the main thread).

use mihomo_client::Mode;
use rust_i18n::t;
use zone_core::{Platform, ProfileId, Session, Switch, TunSupport};

use crate::bridge::Command;

/// What choosing an entry does.
#[derive(Debug, Clone, PartialEq)]
pub enum Pick {
    Show,
    Quit,
    Run(Command),
}

/// Whether an entry shows a check mark, and which way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    Plain,
    On,
    Off,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Entry {
    Item {
        label: String,
        check: Check,
        pick: Pick,
    },
    Submenu {
        label: String,
        entries: Vec<Entry>,
    },
    Separator,
}

/// What the tray menu shows.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TrayState {
    pub mode: Mode,
    pub system_proxy: Option<Switch>,
    /// `None` where the core cannot run TUN (the app's own core on macOS), which leaves the item
    /// out.
    pub tun: Option<Switch>,
    pub profiles: Vec<(ProfileId, String)>,
    pub active: Option<ProfileId>,
}

impl TrayState {
    pub fn of(session: &Session) -> Self {
        Self {
            mode: session.settings().core.mode,
            system_proxy: Some(session.system_proxy()),
            tun: match TunSupport::of(&session.settings().core.source, Platform::current()) {
                TunSupport::Available => Some(match session.settings().core.tun.enable {
                    true => Switch::On,
                    false => Switch::Off,
                }),
                TunSupport::AttachOnly => None,
            },
            profiles: session
                .profiles()
                .list()
                .into_iter()
                .map(|profile| (profile.id, profile.name))
                .collect(),
            active: session.profiles().active().map(|profile| profile.id),
        }
    }

    pub fn entries(&self) -> Vec<Entry> {
        let checked = |on: bool| match on {
            true => Check::On,
            false => Check::Off,
        };
        let item = |label: String, check: Check, pick: Pick| Entry::Item { label, check, pick };
        let toggle = |label: String, current: Option<Switch>, command: fn(Switch) -> Command| {
            let next = match current {
                Some(Switch::On) => Switch::Off,
                Some(Switch::Off) | None => Switch::On,
            };
            item(
                label,
                checked(current == Some(Switch::On)),
                Pick::Run(command(next)),
            )
        };
        let modes = [
            (Mode::Rule, t!("mode.rule")),
            (Mode::Global, t!("mode.global")),
            (Mode::Direct, t!("mode.direct")),
        ]
        .map(|(mode, label)| {
            item(
                label.into(),
                checked(self.mode == mode),
                Pick::Run(Command::SetMode(mode)),
            )
        });
        let profiles = self
            .profiles
            .iter()
            .map(|(id, name)| {
                item(
                    name.clone(),
                    checked(self.active.as_ref() == Some(id)),
                    Pick::Run(Command::ActivateProfile(id.clone())),
                )
            })
            .collect();
        [
            item(t!("tray.show").into(), Check::Plain, Pick::Show),
            Entry::Separator,
        ]
        .into_iter()
        .chain(modes)
        .chain([
            Entry::Separator,
            toggle(
                t!("tray.system_proxy").into(),
                self.system_proxy,
                Command::SetSystemProxy,
            ),
        ])
        .chain(
            self.tun
                .map(|tun| toggle(t!("tray.tun").into(), Some(tun), Command::SetTun)),
        )
        .chain([
            Entry::Submenu {
                label: t!("tray.profiles").into(),
                entries: profiles,
            },
            Entry::Separator,
            item(t!("tray.quit").into(), Check::Plain, Pick::Quit),
        ])
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_reflects_the_state_and_offers_the_opposite_switch() {
        rust_i18n::set_locale("en");
        let home: ProfileId = "a1".parse().unwrap();
        let work: ProfileId = "b2".parse().unwrap();
        let state = TrayState {
            mode: Mode::Global,
            system_proxy: Some(Switch::On),
            tun: Some(Switch::Off),
            profiles: vec![(home.clone(), "Home".into()), (work.clone(), "Work".into())],
            active: Some(work.clone()),
        };
        let item = |label: &str, check: Check, pick: Pick| Entry::Item {
            label: label.into(),
            check,
            pick,
        };
        assert_eq!(
            state.entries(),
            vec![
                item("Show window", Check::Plain, Pick::Show),
                Entry::Separator,
                item("Rule", Check::Off, Pick::Run(Command::SetMode(Mode::Rule))),
                item(
                    "Global",
                    Check::On,
                    Pick::Run(Command::SetMode(Mode::Global))
                ),
                item(
                    "Direct",
                    Check::Off,
                    Pick::Run(Command::SetMode(Mode::Direct))
                ),
                Entry::Separator,
                item(
                    "System proxy",
                    Check::On,
                    Pick::Run(Command::SetSystemProxy(Switch::Off))
                ),
                item(
                    "TUN mode",
                    Check::Off,
                    Pick::Run(Command::SetTun(Switch::On))
                ),
                Entry::Submenu {
                    label: "Profiles".into(),
                    entries: vec![
                        item(
                            "Home",
                            Check::Off,
                            Pick::Run(Command::ActivateProfile(home))
                        ),
                        item("Work", Check::On, Pick::Run(Command::ActivateProfile(work))),
                    ],
                },
                Entry::Separator,
                item("Quit", Check::Plain, Pick::Quit),
            ]
        );
    }

    #[test]
    fn a_core_that_cannot_run_tun_has_no_tun_item() {
        rust_i18n::set_locale("en");
        let state = TrayState {
            tun: Some(Switch::Off),
            ..TrayState::default()
        };
        let tun = Entry::Item {
            label: "TUN mode".into(),
            check: Check::Off,
            pick: Pick::Run(Command::SetTun(Switch::On)),
        };
        assert_eq!(
            TrayState {
                tun: None,
                ..state.clone()
            }
            .entries(),
            state
                .entries()
                .into_iter()
                .filter(|entry| *entry != tun)
                .collect::<Vec<_>>()
        );
    }
}
