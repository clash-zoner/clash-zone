//! The tray menu as data, drawn by both tray backends: a StatusNotifierItem on Linux (on the
//! worker) and an `NSStatusItem` on macOS (on the main thread).

use mihomo_client::{Configs, Mode};
use rust_i18n::t;
use zone_core::{CoreSettings, Platform, ProfileId, Session, Switch, TunSupport};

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

/// The TUN switch for a core run with `core` on `platform`: on as the `/configs` the core
/// `reported` last shows it, and before it reported as the settings ask. The core decides because
/// it need not run what the settings say: an attached core that runs its own config runs TUN as
/// that config has it, and a core may not have opened the device. `None` where that core cannot
/// run TUN (the app's own core on macOS), which leaves the switch out of the tray and Home.
pub fn tun_switch(
    core: &CoreSettings,
    reported: Option<&Configs>,
    platform: Platform,
) -> Option<Switch> {
    match TunSupport::of(&core.source, platform) {
        TunSupport::Available => Some(
            match reported.map_or(core.tun.enable, |configs| configs.tun.enable) {
                true => Switch::On,
                false => Switch::Off,
            },
        ),
        TunSupport::AttachOnly => None,
    }
}

impl TrayState {
    /// The menu for `session`, with the mode and TUN as the `/configs` its core `reported` last
    /// shows them, as Home has them ([`tun_switch`]).
    pub fn of(session: &Session, reported: Option<&Configs>) -> Self {
        Self {
            mode: reported.map_or(session.settings().core.mode, |configs| configs.mode),
            system_proxy: Some(session.system_proxy()),
            tun: tun_switch(&session.settings().core, reported, Platform::current()),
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

    /// Every platform, both kinds of core, both TUN settings, and no report or one of TUN off or
    /// on: the domain is complete. Only the app's own core on macOS cannot run TUN; elsewhere the
    /// switch shows what the core reported, and the settings before it did.
    #[test]
    fn the_tun_switch_is_offered_exactly_where_the_core_can_run_tun() {
        use mihomo_client::{LogLevel, Tun};
        use zone_core::{AttachEndpoint, ConfigDelivery, CoreSource, TunSettings};

        let attached = CoreSource::Attach {
            endpoint: AttachEndpoint::Unix {
                path: "/run/mihomo/controller.sock".into(),
            },
            delivery: ConfigDelivery::Payload,
        };
        let reported = |enable| Configs {
            port: 0,
            socks_port: 0,
            redir_port: 0,
            tproxy_port: 0,
            mixed_port: 7890,
            allow_lan: false,
            bind_address: String::new(),
            mode: Mode::Rule,
            log_level: LogLevel::Info,
            ipv6: false,
            tun: Tun {
                enable,
                ..Tun::default()
            },
        };
        let reports = [None, Some(reported(false)), Some(reported(true))];
        let offered: Vec<_> = [Platform::Linux, Platform::Macos]
            .into_iter()
            .flat_map(|platform| {
                [CoreSource::default(), attached.clone()].map(|source| (platform, source))
            })
            .flat_map(|(platform, source)| {
                [false, true].map(|enable| {
                    let core = CoreSettings {
                        source: source.clone(),
                        tun: TunSettings {
                            enable,
                            ..TunSettings::default()
                        },
                        ..CoreSettings::default()
                    };
                    (platform, core)
                })
            })
            .flat_map(|(platform, core)| {
                reports
                    .iter()
                    .map(move |report| tun_switch(&core, report.as_ref(), platform))
            })
            .collect();
        let (on, off) = (Some(Switch::On), Some(Switch::Off));
        // Settings off, then on, each with no report, one of off and one of on.
        let shown = [off, off, on, on, off, on];
        assert_eq!(
            offered,
            [
                // Linux: managed, attached.
                shown, shown, // macOS: managed, attached.
                [None; 6], shown,
            ]
            .concat()
        );
    }

    /// Every mode, system proxy state, TUN state and active profile among two: the domain is
    /// complete. A switch shows whether it is on and offers the opposite; the TUN switch is there
    /// exactly when the state has one.
    #[test]
    fn every_tray_state_shows_its_switches_and_offers_the_opposite() {
        rust_i18n::set_locale("en");
        let profiles: Vec<(ProfileId, String)> = ["a1", "b2"]
            .map(|id| (id.parse().unwrap(), id.to_uppercase()))
            .to_vec();
        let switches = [None, Some(Switch::Off), Some(Switch::On)];
        let actives = [
            None,
            Some(profiles[0].0.clone()),
            Some(profiles[1].0.clone()),
        ];
        let states = [Mode::Rule, Mode::Global, Mode::Direct]
            .into_iter()
            .flat_map(|mode| switches.map(move |system_proxy| (mode, system_proxy)))
            .flat_map(|(mode, system_proxy)| switches.map(move |tun| (mode, system_proxy, tun)))
            .flat_map(|(mode, system_proxy, tun)| {
                actives.clone().map(|active| TrayState {
                    mode,
                    system_proxy,
                    tun,
                    profiles: profiles.clone(),
                    active,
                })
            });
        let shown = |state: &TrayState| {
            let entries = state.entries();
            let item = |label: &str| {
                entries.iter().find_map(|entry| match entry {
                    Entry::Item {
                        label: found,
                        check,
                        pick,
                    } if found == label => Some((*check, pick.clone())),
                    Entry::Item { .. } | Entry::Submenu { .. } | Entry::Separator => None,
                })
            };
            let checked = |entries: &[Entry]| -> Vec<Pick> {
                entries
                    .iter()
                    .filter_map(|entry| match entry {
                        Entry::Item {
                            check: Check::On,
                            pick,
                            ..
                        } => Some(pick.clone()),
                        Entry::Item { .. } | Entry::Submenu { .. } | Entry::Separator => None,
                    })
                    .collect()
            };
            let profiles = entries.iter().find_map(|entry| match entry {
                Entry::Submenu { entries, .. } => Some(checked(entries)),
                Entry::Item { .. } | Entry::Separator => None,
            });
            (
                checked(&entries),
                item("System proxy"),
                item("TUN mode"),
                profiles,
            )
        };
        let expected = |state: &TrayState| {
            let switch = |current: Option<Switch>, command: fn(Switch) -> Command| match current {
                Some(Switch::On) => (Check::On, Pick::Run(command(Switch::Off))),
                Some(Switch::Off) | None => (Check::Off, Pick::Run(command(Switch::On))),
            };
            let system_proxy = switch(state.system_proxy, Command::SetSystemProxy);
            let tun = state.tun.map(|tun| switch(Some(tun), Command::SetTun));
            let active = state
                .active
                .iter()
                .map(|id| Pick::Run(Command::ActivateProfile(id.clone())));
            (
                [Pick::Run(Command::SetMode(state.mode))]
                    .into_iter()
                    .chain((system_proxy.0 == Check::On).then(|| system_proxy.1.clone()))
                    .chain(
                        tun.clone()
                            .filter(|(check, _)| *check == Check::On)
                            .map(|(_, pick)| pick),
                    )
                    .collect::<Vec<_>>(),
                Some(system_proxy),
                tun,
                Some(active.collect::<Vec<_>>()),
            )
        };
        let wrong: Vec<_> = states
            .filter(|state| shown(state) != expected(state))
            .collect();
        assert_eq!(wrong, Vec::new());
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
