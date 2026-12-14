//! The window's copy of everything the worker reported, updated by one pure function.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use jiff::{SignedDuration, Timestamp};
use mihomo_client::{
    Configs, Connections, LogLevel, LogLine, Memory, Proxy, ProxyProvider, Rule, RuleProvider,
    Traffic,
};
use zone_core::{
    CoreState, CoreVersion, Cores, IpInfo, Profile, ProfileId, RemoteBackup, Report, Settings,
    Switch, UnlockCheckResult,
};

use crate::{
    bridge::{DownloadState, Event, Feed, Remedy, Severity, WindowRequest},
    tray_menu::TrayState,
};

/// Log lines kept for the logs page.
pub const LOG_LINES: usize = 1000;
/// Traffic samples kept: ten minutes at one a second.
pub const TRAFFIC_SAMPLES: usize = 600;
/// How long a delay measurement is shown and sorts the proxies; after that the proxy counts as
/// untested until it is tested again.
pub const DELAY_FRESH_FOR: SignedDuration = SignedDuration::from_mins(30);

/// Whether the worker got a core running.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Startup {
    #[default]
    Starting,
    Ready,
    Failed(String, Remedy),
}

/// A proxy's delay as the pages show it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DelayState {
    Testing,
    Measured(u16),
    Failed,
}

/// A delay test this app ran: still running, or how it ended and when the result arrived.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DelayEntry {
    Testing,
    Measured { delay: u16, at: Timestamp },
    Failed { at: Timestamp },
}

/// Settings the window sent to the worker that it has not answered yet: how many saves, and the
/// settings of the last.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unanswered {
    pub saves: u32,
    pub last: Settings,
}

/// What an event asks of the window beyond updating the store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    Notice(Severity, String),
    Window(WindowRequest),
    /// Redraw the status item the main thread owns.
    Tray(TrayState),
    /// The worker stopped; the app may exit now.
    Stopped,
}

/// What the connections page shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConnectionsTab {
    /// The connections open now.
    #[default]
    Active,
    /// The latest that closed.
    Closed,
    /// What moved, by program, host, device, proxy or rule.
    Statistics,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Store {
    pub startup: Startup,
    pub core: CoreState,
    /// The settings in effect, as the worker reported them; the defaults until it has (see
    /// [`Store::reported_settings`]).
    pub settings: Settings,
    /// Settings reports ever received.
    pub settings_received: u64,
    /// Saves the worker has not answered yet. A change builds on the last of them, not on
    /// `settings`, so two changes made before the worker answers the first both stay.
    pub unanswered: Option<Unanswered>,
    /// How many times the worker moved to another core. The answers to checks sent to a replaced
    /// core are dropped (see `bridge::replies`), so a page that waits for one stops waiting
    /// when this changes.
    pub core_replacements: u32,
    pub profiles: Vec<Profile>,
    /// How many local profiles the worker added since the window started, and the last of them
    /// as the window sent it: the profiles page empties its form once it holds what it sent.
    pub local_added: (u64, Option<(String, String)>),
    pub active_profile: Option<ProfileId>,
    pub system_proxy: Option<Switch>,
    pub configs: Option<Configs>,
    pub proxies: BTreeMap<String, Proxy>,
    /// Results of the delay tests this app ran. With the history mihomo keeps per proxy as the
    /// fallback, this is the delay cache: a page opened again shows the last results without
    /// testing again, for [`DELAY_FRESH_FOR`] (see [`Store::delay`]).
    pub delays: HashMap<String, DelayEntry>,
    pub proxy_providers: BTreeMap<String, ProxyProvider>,
    pub rules: Vec<Rule>,
    /// Rule lists ever received, to tell a new one from a redraw of the same.
    pub rules_received: u64,
    pub rule_providers: BTreeMap<String, RuleProvider>,
    /// Oldest first.
    pub traffic: VecDeque<Traffic>,
    pub memory: Option<Memory>,
    /// Oldest first.
    pub logs: VecDeque<LogLine>,
    /// Log lines ever received. The ring above drops its oldest lines, so a view that wants to
    /// remember a place in it (cleared up to here, frozen at here) remembers this count instead.
    pub logs_received: u64,
    /// The level the logs page asks the core for. It lives here, not on the page, because the
    /// page is dropped when left and the feed to run is read from the store.
    pub log_level: LogLevel,
    pub connections: Option<Connections>,
    /// Connection snapshots ever received, to tell a new one from a redraw of the same.
    pub connections_received: u64,
    /// The traffic statistics and closed connections, while a page watches them.
    pub stats: Option<Report>,
    /// The tab the connections page shows. It lives here, not on the page, because the page is
    /// dropped when left and the feed to run is read from the store.
    pub connections_tab: ConnectionsTab,
    /// Feeds that dropped and have not delivered since.
    pub stale: HashSet<Feed>,
    pub unlock: Vec<UnlockCheckResult>,
    /// Unlock checks the worker runs. It lives here, not on the page, so a page built again while
    /// checks run still keeps the unlock group's node.
    pub unlock_checks: usize,
    pub ip: Option<Result<IpInfo, String>>,
    /// How many exit-IP answers have arrived, so a page that asked can tell its lookup was
    /// answered even when the answer equals the one it already had.
    pub ip_answers: u32,
    pub backups: Vec<RemoteBackup>,
    /// Whether the app starts at login; `None` until reported, or when it cannot be read.
    pub autostart: Option<Switch>,
    /// Where the core download is.
    pub core_download: DownloadState,
    /// The cores this machine has; `None` until reported.
    pub cores: Option<Cores>,
    /// The latest release's version, or why it could not be looked up; `None` until reported.
    pub latest_core: Option<Result<CoreVersion, String>>,
}

impl Store {
    /// Take in one event from the worker.
    pub fn apply(&mut self, event: Event) -> Option<Effect> {
        match event {
            Event::StartFailed(reason, remedy) => self.startup = Startup::Failed(reason, remedy),
            Event::Core(state) => {
                self.startup = Startup::Ready;
                self.core = state;
            }
            Event::Settings(settings) => {
                self.settings_received += 1;
                self.settings = *settings;
            }
            // Once all are answered, `settings` holds what became of the last, whether the
            // worker took it or put the old settings back.
            Event::SaveAnswered => {
                self.unanswered =
                    self.unanswered
                        .take()
                        .and_then(|unanswered| match unanswered.saves {
                            0 | 1 => None,
                            saves => Some(Unanswered {
                                saves: saves - 1,
                                ..unanswered
                            }),
                        })
            }
            Event::Profiles { profiles, active } => {
                self.profiles = profiles;
                self.active_profile = active;
            }
            Event::LocalProfileAdded { name, yaml } => {
                self.local_added = (self.local_added.0 + 1, Some((name, yaml)));
            }
            Event::SystemProxy(switch) => self.system_proxy = Some(switch),
            Event::Configs(configs) => self.configs = Some(*configs),
            Event::Proxies(proxies) => self.proxies = proxies,
            Event::ProxyProviders(providers) => self.proxy_providers = providers,
            Event::Rules(rules) => {
                self.rules_received += 1;
                self.rules = rules;
            }
            Event::RuleProviders(providers) => self.rule_providers = providers,
            Event::Delay { name, delay, at } => {
                let entry = match delay.filter(|delay| *delay > 0) {
                    Some(delay) => DelayEntry::Measured { delay, at },
                    None => DelayEntry::Failed { at },
                };
                self.delays.insert(name, entry);
            }
            Event::Traffic(sample) => {
                self.stale.remove(&Feed::Traffic);
                push_bounded(&mut self.traffic, [sample], TRAFFIC_SAMPLES);
            }
            Event::Memory(memory) => {
                self.stale.remove(&Feed::Memory);
                self.memory = Some(memory);
            }
            Event::Logs(lines) => {
                self.stale.retain(|feed| !matches!(feed, Feed::Logs(_)));
                self.logs_received += lines.len() as u64;
                push_bounded(&mut self.logs, lines, LOG_LINES);
            }
            Event::Connections(snapshot) => {
                self.stale.remove(&Feed::Connections);
                self.connections_received += 1;
                self.connections = Some(*snapshot);
            }
            Event::Stats(report) => {
                self.stale.remove(&Feed::Stats);
                self.stats = Some(*report);
            }
            Event::SavedStats(report) => self.stats = Some(*report),
            Event::FeedLost(feed) => {
                self.stale.insert(feed);
            }
            Event::Unlock(result) => {
                self.unlock.retain(|known| known.service != result.service);
                self.unlock.push(result);
            }
            Event::UnlockChecks(running) => self.unlock_checks = running,
            Event::IpInfo(found) => {
                self.ip = Some(found);
                self.ip_answers = self.ip_answers.wrapping_add(1);
            }
            // The tests still running went to the old core, or the config it ran before, whose
            // answers are dropped. Results that arrived stay: each came while its core and config
            // were the worker's, which moves on before it leaves either, so none was measured
            // through a core being stopped or left. They show as the last results, delays for
            // DELAY_FRESH_FOR and unlock results with their time, as the unlock cache shows them
            // after a restart of the app; and a node picked since changes them as much without
            // replacing any core.
            Event::CoreReplaced => {
                self.core_replacements = self.core_replacements.wrapping_add(1);
                self.delays.retain(|_, entry| match entry {
                    DelayEntry::Testing => false,
                    DelayEntry::Measured { .. } | DelayEntry::Failed { .. } => true,
                })
            }
            Event::Backups(backups) => self.backups = backups,
            Event::Autostart(autostart) => self.autostart = autostart,
            Event::CoreDownload(state) => self.core_download = state,
            Event::Cores(cores) => self.cores = Some(cores),
            Event::LatestCore(latest) => self.latest_core = Some(latest),
            Event::Notice(severity, message) => return Some(Effect::Notice(severity, message)),
            Event::Window(request) => return Some(Effect::Window(request)),
            Event::Tray(state) => return Some(Effect::Tray(state)),
            Event::Stopped => return Some(Effect::Stopped),
        }
        None
    }

    /// Watch another log level. The lines kept came from the old level's stream, so they go.
    pub fn watch_log_level(&mut self, level: LogLevel) {
        self.log_level = level;
        self.logs.clear();
    }

    /// Remember a save the window sends, until the worker answers it.
    pub fn sent_settings(&mut self, settings: Settings) {
        let saves = self
            .unanswered
            .as_ref()
            .map_or(0, |unanswered| unanswered.saves);
        self.unanswered = Some(Unanswered {
            saves: saves.saturating_add(1),
            last: settings,
        });
    }

    /// The settings in effect, once the worker has reported them. Before that `settings` holds
    /// the defaults the store starts with, which are no one's settings, and a running core does
    /// not tell they are known: a session reports the core's state first.
    pub fn reported_settings(&self) -> Option<&Settings> {
        match self.settings_received {
            0 => None,
            1.. => Some(&self.settings),
        }
    }

    /// The settings a change builds on: the last the window sent while the worker has not
    /// answered all of them, else the ones in effect.
    pub fn settings_to_change(&self) -> &Settings {
        self.unanswered
            .as_ref()
            .map_or(&self.settings, |unanswered| &unanswered.last)
    }

    /// Show these proxies as being tested until their results arrive.
    pub fn mark_testing(&mut self, names: impl IntoIterator<Item = String>) {
        names.into_iter().for_each(|name| {
            self.delays.insert(name, DelayEntry::Testing);
        });
    }

    /// The proxy of that name: `/proxies`' entry, else the node of a proxy provider.
    ///
    /// mihomo leaves the nodes of proxy providers out of `/proxies`, though their groups list them
    /// as members; the details of such a node (its type, its history) come with its provider.
    pub fn node(&self, name: &str) -> Option<&Proxy> {
        self.proxies.get(name).or_else(|| {
            self.proxy_providers
                .values()
                .flat_map(|provider| &provider.proxies)
                .find(|proxy| proxy.name == name)
        })
    }

    /// A proxy's delay at `now`: a test running, else the result of the last test this app ran,
    /// else the last entry of mihomo's history, read from [`Store::node`]. A measurement older
    /// than [`DELAY_FRESH_FOR`] counts as none.
    pub fn delay(&self, name: &str, now: Timestamp) -> Option<DelayState> {
        let fresh = |at: Timestamp| now.duration_since(at) < DELAY_FRESH_FOR;
        let tested = self.delays.get(name).and_then(|entry| match *entry {
            DelayEntry::Testing => Some(DelayState::Testing),
            DelayEntry::Measured { delay, at } => fresh(at).then_some(DelayState::Measured(delay)),
            DelayEntry::Failed { at } => fresh(at).then_some(DelayState::Failed),
        });
        tested.or_else(|| {
            self.node(name)
                .and_then(|proxy| proxy.history.last())
                // mihomo writes RFC 3339 with an offset (`2026-12-03T20:17:22.147477694+08:00`);
                // an entry whose time does not parse has no known age, so it is not shown.
                .filter(|record| record.time.parse::<Timestamp>().is_ok_and(fresh))
                .map(|record| match record.delay {
                    0 => DelayState::Failed,
                    delay => DelayState::Measured(delay),
                })
        })
    }

    /// The policy groups in config order (the order of `GLOBAL`'s members), with `GLOBAL` itself
    /// first in global mode, where it is the group that routes everything.
    pub fn groups(&self) -> Vec<&Proxy> {
        let global = self.proxies.get("GLOBAL");
        let ordered = global
            .map(|global| global.all.as_slice())
            .unwrap_or_default()
            .iter()
            .filter_map(|name| self.proxies.get(name))
            .filter(|proxy| proxy.kind.is_group() && !proxy.hidden);
        let global_first = match self.configs.as_ref().map(|configs| configs.mode) {
            Some(mihomo_client::Mode::Global) => global,
            Some(mihomo_client::Mode::Rule | mihomo_client::Mode::Direct) | None => None,
        };
        global_first.into_iter().chain(ordered).collect()
    }

    /// The core answers on its controller.
    pub fn core_running(&self) -> bool {
        matches!(
            self.core,
            CoreState::Running { .. } | CoreState::Attached { .. }
        )
    }
}

fn push_bounded<T>(ring: &mut VecDeque<T>, items: impl IntoIterator<Item = T>, cap: usize) {
    ring.extend(items);
    let excess = ring.len().saturating_sub(cap);
    ring.drain(..excess);
}

#[cfg(test)]
mod properties;

#[cfg(test)]
mod tests {
    use super::*;
    use mihomo_client::{DelayRecord, ProxyKind};

    /// A history time as mihomo writes it (see mihomo-client's `proxy-tested.json` fixture).
    const MEASURED: &str = "2026-12-03T20:17:22.147477694+08:00";

    fn measured() -> Timestamp {
        MEASURED.parse().unwrap()
    }

    fn proxy(name: &str, kind: ProxyKind, all: &[&str], history: &[u16]) -> Proxy {
        Proxy {
            name: name.into(),
            kind,
            alive: true,
            udp: true,
            history: history
                .iter()
                .map(|delay| DelayRecord {
                    time: MEASURED.into(),
                    delay: *delay,
                })
                .collect(),
            extra: BTreeMap::new(),
            provider_name: None,
            now: None,
            all: all.iter().map(|member| (*member).into()).collect(),
            fixed: None,
            test_url: None,
            hidden: false,
            icon: None,
        }
    }

    /// `GLOBAL` lists `B` before `A`; `node` was measured at 120 ms, then failed.
    fn proxies() -> BTreeMap<String, Proxy> {
        BTreeMap::from([
            (
                "GLOBAL".into(),
                proxy("GLOBAL", ProxyKind::Selector, &["B", "A", "node"], &[]),
            ),
            ("A".into(), proxy("A", ProxyKind::Selector, &["node"], &[])),
            ("B".into(), proxy("B", ProxyKind::UrlTest, &["node"], &[])),
            (
                "node".into(),
                proxy("node", ProxyKind::Shadowsocks, &[], &[120, 0]),
            ),
        ])
    }

    #[test]
    fn events_update_the_store_and_window_events_become_effects() {
        let mut store = Store::default();
        let effects: Vec<_> = [
            Event::Core(CoreState::Running {
                version: "1.19.34".into(),
            }),
            Event::Proxies(proxies()),
            Event::Delay {
                name: "A".into(),
                delay: Some(80),
                at: measured(),
            },
            Event::Notice(Severity::Error, "boom".into()),
            Event::Window(WindowRequest::Show),
        ]
        .into_iter()
        .filter_map(|event| store.apply(event))
        .collect();
        store.mark_testing(["B".to_owned()]);
        assert_eq!(
            (store, effects),
            (
                Store {
                    startup: Startup::Ready,
                    core: CoreState::Running {
                        version: "1.19.34".into(),
                    },
                    proxies: proxies(),
                    delays: HashMap::from([
                        (
                            "A".to_owned(),
                            DelayEntry::Measured {
                                delay: 80,
                                at: measured(),
                            },
                        ),
                        ("B".to_owned(), DelayEntry::Testing),
                    ]),
                    ..Store::default()
                },
                vec![
                    Effect::Notice(Severity::Error, "boom".into()),
                    Effect::Window(WindowRequest::Show),
                ],
            )
        );
    }

    #[test]
    fn groups_follow_global_and_delays_fall_back_to_the_history() {
        let store = Store {
            proxies: proxies(),
            delays: HashMap::from([
                (
                    "A".to_owned(),
                    DelayEntry::Measured {
                        delay: 80,
                        at: measured(),
                    },
                ),
                ("B".to_owned(), DelayEntry::Testing),
            ]),
            ..Store::default()
        };
        assert_eq!(
            (
                store
                    .groups()
                    .iter()
                    .map(|group| group.name.as_str())
                    .collect::<Vec<_>>(),
                ["A", "B", "node", "none"].map(|name| store.delay(name, measured())),
            ),
            (
                vec!["B", "A"],
                [
                    Some(DelayState::Measured(80)),
                    Some(DelayState::Testing),
                    Some(DelayState::Failed),
                    None,
                ],
            )
        );
    }

    /// mihomo leaves a provider's nodes out of `/proxies`: their history comes with the
    /// provider. A name that is in both is read from `/proxies`.
    #[test]
    fn a_provider_node_has_the_history_its_provider_reported() {
        let store = Store {
            proxies: proxies(),
            proxy_providers: BTreeMap::from([(
                "sub".to_owned(),
                ProxyProvider {
                    name: "sub".into(),
                    vehicle: mihomo_client::Vehicle::Http,
                    test_url: None,
                    updated_at: MEASURED.into(),
                    proxies: vec![
                        proxy("provided", ProxyKind::Vmess, &[], &[90]),
                        proxy("node", ProxyKind::Vmess, &[], &[55]),
                    ],
                    subscription: None,
                },
            )]),
            ..Store::default()
        };
        assert_eq!(
            ["provided", "node"].map(|name| store.delay(name, measured())),
            [Some(DelayState::Measured(90)), Some(DelayState::Failed)]
        );
    }

    #[test]
    fn a_replaced_core_ends_the_tests_still_running_and_keeps_results() {
        let result = DelayEntry::Measured {
            delay: 80,
            at: measured(),
        };
        let mut store = Store {
            delays: HashMap::from([
                ("measured".to_owned(), result),
                ("running".to_owned(), DelayEntry::Testing),
            ]),
            ..Store::default()
        };
        let effect = store.apply(Event::CoreReplaced);
        assert_eq!(
            (store, effect),
            (
                Store {
                    delays: HashMap::from([("measured".to_owned(), result)]),
                    core_replacements: 1,
                    ..Store::default()
                },
                None
            )
        );
    }

    #[test]
    fn changes_build_on_the_last_save_until_every_save_is_answered() {
        let with_port = |mixed_port| Settings {
            core: zone_core::CoreSettings {
                mixed_port,
                ..zone_core::CoreSettings::default()
            },
            ..Settings::default()
        };
        let mut store = Store::default();
        store.sent_settings(with_port(1));
        store.sent_settings(with_port(2));
        // The first is refused: the worker puts the settings in effect back.
        store.apply(Event::Settings(Box::default()));
        store.apply(Event::SaveAnswered);
        let one_answered = store.settings_to_change().clone();
        store.apply(Event::Settings(Box::new(with_port(2))));
        store.apply(Event::SaveAnswered);
        assert_eq!(
            (one_answered, store),
            (
                with_port(2),
                Store {
                    settings: with_port(2),
                    settings_received: 2,
                    ..Store::default()
                }
            )
        );
    }

    #[test]
    fn feeds_turn_stale_until_they_deliver_and_counters_count_answers() {
        let mut store = Store {
            ip: Some(Err("offline".into())),
            ip_answers: 1,
            ..Store::default()
        };
        let sample = Traffic {
            up: 1,
            ..Traffic::default()
        };
        [
            Event::FeedLost(Feed::Traffic),
            Event::FeedLost(Feed::Memory),
            Event::Traffic(sample),
            Event::Rules(Vec::new()),
            Event::IpInfo(Err("offline".into())),
        ]
        .into_iter()
        .for_each(|event| {
            store.apply(event);
        });
        assert_eq!(
            store,
            Store {
                stale: HashSet::from([Feed::Memory]),
                traffic: VecDeque::from([sample]),
                rules_received: 1,
                ip: Some(Err("offline".into())),
                ip_answers: 2,
                ..Store::default()
            }
        );
    }

    #[test]
    fn mihomos_history_times_parse() {
        let tested: Proxy = serde_json::from_str(include_str!(
            "../../mihomo-client/tests/fixtures/proxy-tested.json"
        ))
        .unwrap();
        assert_eq!(
            tested
                .history
                .iter()
                .map(|record| record.time.parse::<Timestamp>().ok())
                .collect::<Vec<_>>(),
            [
                "2026-12-03T12:17:20.846694183Z",
                "2026-12-03T12:17:21.179568149Z",
                "2026-12-03T12:17:22.037137334Z",
                "2026-12-03T12:17:22.147477694Z",
            ]
            .map(|utc| utc.parse().ok())
        );
    }

    #[test]
    fn delays_count_for_thirty_minutes_then_the_proxy_is_untested() {
        let later = |minutes| measured() + SignedDuration::from_mins(minutes);
        let mut store = Store::default();
        store.apply(Event::Proxies(BTreeMap::from([
            (
                "history".into(),
                proxy("history", ProxyKind::Vmess, &[], &[102]),
            ),
            (
                "unparsed".into(),
                Proxy {
                    history: vec![DelayRecord {
                        time: "yesterday".into(),
                        delay: 90,
                    }],
                    ..proxy("unparsed", ProxyKind::Vmess, &[], &[])
                },
            ),
            // Tested by this app, then by mihomo itself (a url-test group) 20 minutes later.
            (
                "retested".into(),
                Proxy {
                    history: vec![DelayRecord {
                        time: later(20).to_string(),
                        delay: 60,
                    }],
                    ..proxy("retested", ProxyKind::Vmess, &[], &[])
                },
            ),
        ])));
        [
            ("tested", Some(80)),
            ("failed", None),
            ("retested", Some(70)),
        ]
        .into_iter()
        .for_each(|(name, delay)| {
            store.apply(Event::Delay {
                name: name.into(),
                delay,
                at: measured(),
            });
        });
        store.mark_testing(["running".to_owned()]);
        let names = [
            "history", "unparsed", "tested", "failed", "retested", "running",
        ];
        assert_eq!(
            [29, 30, 50].map(|minutes| names.map(|name| store.delay(name, later(minutes)))),
            [
                [
                    Some(DelayState::Measured(102)),
                    None,
                    Some(DelayState::Measured(80)),
                    Some(DelayState::Failed),
                    Some(DelayState::Measured(70)),
                    Some(DelayState::Testing),
                ],
                [
                    None,
                    None,
                    None,
                    None,
                    Some(DelayState::Measured(60)),
                    Some(DelayState::Testing),
                ],
                [None, None, None, None, None, Some(DelayState::Testing)],
            ]
        );
    }

    #[test]
    fn logs_and_traffic_keep_only_the_newest() {
        let mut store = Store::default();
        let line = |payload: usize| LogLine {
            level: mihomo_client::LogLevel::Info,
            payload: payload.to_string(),
        };
        let sample = |up: usize| Traffic {
            up: up as u64,
            ..Traffic::default()
        };
        store.apply(Event::Logs((0..LOG_LINES + 5).map(line).collect()));
        (0..TRAFFIC_SAMPLES + 3).for_each(|up| {
            store.apply(Event::Traffic(sample(up)));
        });
        assert_eq!(
            store,
            Store {
                logs: (5..LOG_LINES + 5).map(line).collect(),
                logs_received: (LOG_LINES + 5) as u64,
                traffic: (3..TRAFFIC_SAMPLES + 3).map(sample).collect(),
                ..Store::default()
            }
        );
    }
}
