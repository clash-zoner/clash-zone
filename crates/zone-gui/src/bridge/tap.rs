//! The one subscription to the core's connections: it feeds the traffic statistics whenever a
//! core runs, window open or not, and the window's connection and statistics feeds while it
//! watches them.
//!
//! Its pace follows who needs it: a snapshot a second while the window watches either feed, one
//! every few seconds while only the statistics do, and no subscription at all with statistics
//! off and nothing watched. A change of pace reconnects but keeps what was folded so far; a new
//! core starts a new task, whose first snapshot is only a baseline (see `zone_core::Collector`).
//!
//! What the core moved goes into the ledger whatever the window sees, so it is not dropped with
//! a replaced core's answers; only the window's events go through `CoreReplies`. The ledger is
//! written every few minutes, at the end of a day, and on the way out ([`Tap::finish`]), which
//! writes without waiting on anything, before the session shuts down.

use std::{
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use futures_util::StreamExt as _;
use mihomo_client::{Client, Connections};
use tokio::{sync::watch, task::JoinHandle};
use zone_core::{
    AppPaths, Collector, Day, History, Ledger, Report, StatsError, StatsSettings, Switch, Tally,
    Tallying,
};

use super::{
    protocol::{Event, Feed},
    replies::CoreReplies,
};

/// How often the core sends a snapshot while the window watches.
const LIVE: Duration = Duration::from_secs(1);
/// How often while only the statistics need one.
const BACKGROUND: Duration = Duration::from_secs(5);
/// How often changed totals are written.
const FLUSH_EVERY: Duration = Duration::from_secs(5 * 60);

/// Which of the tap's feeds the window watches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Wanted {
    connections: Switch,
    stats: Switch,
}

/// The ledger and the days before today, once read; shared by the worker and the task.
#[derive(Debug, Default)]
struct Shared {
    /// `None` until the settings are known: opening it deletes the days they do not keep.
    ledger: Option<Ledger>,
    /// `None` until read, and again once a day ended.
    history: Option<History>,
}

impl Shared {
    /// Today's report, reading the days before first where needed.
    fn report(&mut self) -> Option<Report> {
        let ledger = self.ledger.as_ref()?;
        let history = self.history.get_or_insert_with(|| ledger.history()).clone();
        Some(ledger.report(history))
    }
}

#[derive(Debug)]
pub(super) struct Tap {
    paths: AppPaths,
    shared: Arc<Mutex<Shared>>,
    wanted: watch::Sender<Wanted>,
    settings: watch::Sender<StatsSettings>,
    task: Option<JoinHandle<()>>,
}

impl Tap {
    pub(super) fn new(paths: &AppPaths) -> Self {
        Self {
            paths: paths.clone(),
            shared: Arc::default(),
            wanted: watch::Sender::new(Wanted {
                connections: Switch::Off,
                stats: Switch::Off,
            }),
            settings: watch::Sender::new(StatsSettings::default()),
            task: None,
        }
    }

    /// Follow the settings in effect: whether statistics are on, and how long days are kept.
    pub(super) fn configure(&mut self, settings: StatsSettings) {
        {
            let mut guard = lock(&self.shared);
            let shared = &mut *guard;
            match shared.ledger.as_mut() {
                Some(ledger) if self.settings.borrow().keep != settings.keep => {
                    ledger.keep(settings.keep);
                    shared.history = None;
                }
                Some(_) => {}
                None => shared.ledger = Some(Ledger::open(&self.paths, today(), settings.keep)),
            }
        }
        self.settings.send_if_modified(|current| {
            let changed = *current != settings;
            *current = settings;
            changed
        });
    }

    /// The window watches `feed`, one of the tap's, or stops watching it; remembered with no core
    /// running too.
    pub(super) fn watch(&self, feed: Feed, switch: Switch) {
        self.wanted.send_if_modified(|wanted| {
            let before = *wanted;
            match feed {
                Feed::Connections => wanted.connections = switch,
                Feed::Stats => wanted.stats = switch,
                Feed::Traffic | Feed::Memory | Feed::Logs(_) => {}
            }
            before != *wanted
        });
    }

    /// Follow the core behind `client`, from a new baseline.
    pub(super) fn start(&mut self, client: &Client, replies: &CoreReplies) {
        self.stop();
        self.task = Some(tokio::spawn(run(
            client.clone(),
            replies.clone(),
            Arc::clone(&self.shared),
            self.wanted.subscribe(),
            self.settings.subscribe(),
        )));
    }

    fn stop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }

    /// Stop following the core and write the totals, without waiting on anything.
    pub(super) fn finish(&mut self) {
        self.stop();
        if let Some(ledger) = lock(&self.shared).ledger.as_mut()
            && let Err(error) = ledger.flush()
        {
            tracing::warn!(%error, "could not write the traffic totals");
        }
    }

    /// Forget every day's totals and the closed connections. The report as it now stands, for a
    /// window that watches the statistics.
    pub(super) fn clear(&self) -> Result<Option<Report>, StatsError> {
        let mut shared = lock(&self.shared);
        if let Some(ledger) = shared.ledger.as_mut() {
            ledger.clear()?;
        }
        shared.history = Some(History::default());
        Ok(match self.wanted.borrow().stats {
            Switch::On => shared.report(),
            Switch::Off => None,
        })
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        self.stop();
    }
}

/// A lock that a task which panicked holding it does not keep from the ledger.
fn lock(shared: &Mutex<Shared>) -> std::sync::MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

fn today() -> Day {
    jiff::ZonedDateTime::now().date()
}

/// How often a snapshot is needed, if at all.
fn pace(wanted: Wanted, settings: StatsSettings) -> Option<Duration> {
    match (wanted.connections, wanted.stats, settings.enable) {
        (Switch::On, _, _) | (_, Switch::On, _) => Some(LIVE),
        (Switch::Off, Switch::Off, true) => Some(BACKGROUND),
        (Switch::Off, Switch::Off, false) => None,
    }
}

async fn run(
    client: Client,
    replies: CoreReplies,
    shared: Arc<Mutex<Shared>>,
    mut wanted: watch::Receiver<Wanted>,
    mut settings: watch::Receiver<StatsSettings>,
) {
    let mut collector = Collector::default();
    let mut flush = tokio::time::interval(FLUSH_EVERY);
    flush.reset();
    let mut paced = pace(*wanted.borrow_and_update(), *settings.borrow_and_update());
    let mut stream = paced.map(|every| Box::pin(client.connection_updates(every)));
    // A window that watches the statistics gets them at once, not with the next change.
    let mut owed = Switch::On;
    loop {
        let next = async {
            match stream.as_mut() {
                Some(stream) => stream.next().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            changed = wanted.changed() => {
                if changed.is_err() {
                    return;
                }
                owed = Switch::On;
            }
            changed = settings.changed() => {
                if changed.is_err() {
                    return;
                }
            }
            _ = flush.tick() => {
                if let Some(ledger) = lock(&shared).ledger.as_mut()
                    && let Err(error) = ledger.flush()
                {
                    tracing::warn!(%error, "could not write the traffic totals");
                }
                continue;
            }
            item = next => {
                let watching = *wanted.borrow();
                let tallying = match settings.borrow().enable {
                    true => Tallying::On,
                    false => Tallying::Off,
                };
                match item {
                    Some(Ok(snapshot)) => {
                        owed = take(&shared, &mut collector, &replies, snapshot, watching, tallying, owed);
                    }
                    Some(Err(_)) => {
                        [(watching.connections, Feed::Connections), (watching.stats, Feed::Stats)]
                            .into_iter()
                            .filter(|(switch, _)| *switch == Switch::On)
                            .for_each(|(_, feed)| {
                                let _ = replies.send(Event::FeedLost(feed));
                            });
                    }
                    // The stream reconnects for good; it ends only with the task.
                    None => return,
                }
                continue;
            }
        }
        // The window's feeds or the settings changed: subscribe again at the pace they need,
        // keeping what was folded so far.
        let now = pace(*wanted.borrow(), *settings.borrow());
        if now != paced {
            paced = now;
            stream = paced.map(|every| Box::pin(client.connection_updates(every)));
        }
    }
}

/// Fold `snapshot` into the ledger and tell the window what it watches. Returns whether the
/// statistics are still owed to the window.
fn take(
    shared: &Mutex<Shared>,
    collector: &mut Collector,
    replies: &CoreReplies,
    snapshot: Connections,
    watching: Wanted,
    tallying: Tallying,
    owed: Switch,
) -> Switch {
    let folded = collector.fold(&snapshot, jiff::Timestamp::now().as_second());
    let moved =
        folded.total != Tally::default() || !folded.moved.is_empty() || !folded.closed.is_empty();
    let report = {
        let mut shared = lock(shared);
        let day = today();
        let Some(ledger) = shared.ledger.as_mut() else {
            return owed;
        };
        let new_day = ledger.day() != day;
        ledger.record(day, folded, tallying);
        if new_day {
            shared.history = None;
        }
        match (watching.stats, moved || new_day, owed) {
            (Switch::On, true, _) | (Switch::On, _, Switch::On) => shared.report(),
            (Switch::On, false, Switch::Off) | (Switch::Off, _, _) => None,
        }
    };
    // A window that has moved on to another core hears none of this.
    if watching.connections == Switch::On {
        let _ = replies.send(Event::Connections(Box::new(snapshot)));
    }
    match report {
        Some(report) => {
            let _ = replies.send(Event::Stats(Box::new(report)));
            Switch::Off
        }
        None => owed,
    }
}
