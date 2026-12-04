//! The window's copy of everything the worker reported, updated by one pure function.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use mihomo_client::{
    Configs, Connections, LogLevel, LogLine, Memory, Proxy, ProxyProvider, Rule, RuleProvider,
    Traffic,
};
use zone_core::{
    CoreState, IpInfo, Profile, ProfileId, RemoteBackup, Settings, Switch, UnlockCheckResult,
};

use crate::{
    bridge::{Event, Feed, Severity, WindowRequest},
    tray_menu::TrayState,
};

/// Log lines kept for the logs page.
pub const LOG_LINES: usize = 1000;
/// Traffic samples kept: ten minutes at one a second.
pub const TRAFFIC_SAMPLES: usize = 600;

/// Whether the worker got a core running.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Startup {
    #[default]
    Starting,
    Ready,
    Failed(String),
}

/// A proxy's delay as the pages show it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DelayState {
    Testing,
    Measured(u16),
    Failed,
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

#[derive(Debug, Default)]
pub struct Store {
    pub startup: Startup,
    pub core: CoreState,
    pub settings: Settings,
    pub profiles: Vec<Profile>,
    pub active_profile: Option<ProfileId>,
    pub system_proxy: Option<Switch>,
    pub configs: Option<Configs>,
    pub proxies: BTreeMap<String, Proxy>,
    /// Results of the delay tests this app ran, kept while it runs. With the history mihomo keeps
    /// per proxy as the fallback (see [`Store::delay`]), this is the delay cache: a page opened
    /// again shows the last results without testing again.
    pub delays: HashMap<String, DelayState>,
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
    /// Feeds that dropped and have not delivered since.
    pub stale: HashSet<Feed>,
    pub unlock: Vec<UnlockCheckResult>,
    pub ip: Option<Result<IpInfo, String>>,
    /// How many exit-IP answers have arrived, so a page that asked can tell its lookup was
    /// answered even when the answer equals the one it already had.
    pub ip_answers: u32,
    pub backups: Vec<RemoteBackup>,
    /// Whether the app starts at login; `None` until reported, or when it cannot be read.
    pub autostart: Option<Switch>,
}

impl Store {
    /// Take in one event from the worker.
    pub fn apply(&mut self, event: Event) -> Option<Effect> {
        match event {
            Event::StartFailed(reason) => self.startup = Startup::Failed(reason),
            Event::Core(state) => {
                self.startup = Startup::Ready;
                self.core = state;
            }
            Event::Settings(settings) => self.settings = *settings,
            Event::Profiles { profiles, active } => {
                self.profiles = profiles;
                self.active_profile = active;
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
            Event::Delay { name, delay } => {
                let state = delay
                    .filter(|delay| *delay > 0)
                    .map_or(DelayState::Failed, DelayState::Measured);
                self.delays.insert(name, state);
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
            Event::FeedLost(feed) => {
                self.stale.insert(feed);
            }
            Event::Unlock(result) => {
                self.unlock.retain(|known| known.service != result.service);
                self.unlock.push(result);
            }
            Event::IpInfo(found) => {
                self.ip = Some(found);
                self.ip_answers = self.ip_answers.wrapping_add(1);
            }
            // The tests still running went to the old core, which will not answer them.
            Event::CoreReplaced => self.delays.retain(|_, state| match state {
                DelayState::Testing => false,
                DelayState::Measured(_) | DelayState::Failed => true,
            }),
            Event::Backups(backups) => self.backups = backups,
            Event::Autostart(autostart) => self.autostart = autostart,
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

    /// Show these proxies as being tested until their results arrive.
    pub fn mark_testing(&mut self, names: impl IntoIterator<Item = String>) {
        names.into_iter().for_each(|name| {
            self.delays.insert(name, DelayState::Testing);
        });
    }

    /// A proxy's delay: a test in flight or just finished, else its last history entry.
    pub fn delay(&self, name: &str) -> Option<DelayState> {
        self.delays.get(name).copied().or_else(|| {
            self.proxies
                .get(name)
                .and_then(|proxy| proxy.history.last())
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
mod tests {
    use super::*;
    use mihomo_client::{DelayRecord, ProxyKind};

    fn proxy(name: &str, kind: ProxyKind, all: &[&str], history: &[u16]) -> Proxy {
        Proxy {
            name: name.into(),
            kind,
            alive: true,
            udp: true,
            history: history
                .iter()
                .map(|delay| DelayRecord {
                    time: String::new(),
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

    #[test]
    fn events_update_the_store_and_window_events_become_effects() {
        let mut store = Store::default();
        let effects: Vec<_> = [
            Event::Core(CoreState::Running {
                version: "1.19.34".into(),
            }),
            Event::Proxies(BTreeMap::from([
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
            ])),
            Event::Delay {
                name: "A".into(),
                delay: Some(80),
            },
            Event::Notice(Severity::Error, "boom".into()),
            Event::Window(WindowRequest::Show),
        ]
        .into_iter()
        .filter_map(|event| store.apply(event))
        .collect();
        store.mark_testing(["B".to_owned()]);
        assert_eq!(
            (
                store.startup.clone(),
                store
                    .groups()
                    .iter()
                    .map(|group| group.name.as_str())
                    .collect::<Vec<_>>(),
                [
                    store.delay("A"),
                    store.delay("B"),
                    store.delay("node"),
                    store.delay("none")
                ],
                effects,
            ),
            (
                Startup::Ready,
                vec!["B", "A"],
                [
                    Some(DelayState::Measured(80)),
                    Some(DelayState::Testing),
                    Some(DelayState::Failed),
                    None,
                ],
                vec![
                    Effect::Notice(Severity::Error, "boom".into()),
                    Effect::Window(WindowRequest::Show),
                ],
            )
        );
    }

    #[test]
    fn a_replaced_core_ends_the_tests_still_running_and_keeps_results() {
        let mut store = Store::default();
        store.apply(Event::Delay {
            name: "measured".into(),
            delay: Some(80),
        });
        store.mark_testing(["running".to_owned()]);
        store.apply(Event::CoreReplaced);
        assert_eq!(
            store.delays,
            HashMap::from([("measured".to_owned(), DelayState::Measured(80))])
        );
    }

    #[test]
    fn logs_and_traffic_keep_only_the_newest() {
        let mut store = Store::default();
        let line = |payload: usize| LogLine {
            level: mihomo_client::LogLevel::Info,
            payload: payload.to_string(),
        };
        store.apply(Event::Logs((0..LOG_LINES + 5).map(line).collect()));
        (0..TRAFFIC_SAMPLES + 3).for_each(|up| {
            store.apply(Event::Traffic(Traffic {
                up: up as u64,
                ..Traffic::default()
            }));
        });
        assert_eq!(
            (
                store.logs.len(),
                store.logs.front().map(|line| line.payload.clone()),
                store.traffic.len(),
                store.traffic.front().map(|sample| sample.up),
            ),
            (LOG_LINES, Some("5".into()), TRAFFIC_SAMPLES, Some(3))
        );
    }
}
