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
use tokio::{
    sync::{mpsc::UnboundedSender, watch},
    task::JoinHandle,
};
use zone_core::{
    AppPaths, Collector, Completeness, Day, History, Ledger, Report, StatsError, StatsSettings,
    Switch, Tally, Tallying,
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

/// What the task and the worker share: the ledger, the days before today once read, and what was
/// folded so far.
#[derive(Debug, Default)]
struct Shared {
    /// `None` until the settings are known, since opening it deletes the days they do not keep,
    /// and again once the tap has finished.
    ledger: Option<Ledger>,
    /// `None` until read, and again once a day ended.
    history: Option<History>,
    /// What the snapshots so far add up to. It outlives a task: the same core given another
    /// config keeps its connections and counts, so a reload loses nothing between snapshots.
    collector: Collector,
    /// Whether the next snapshot comes from another core process, which starts a new baseline.
    baseline: Baseline,
    /// The task whose snapshots count. One aborted, or one following a core being replaced,
    /// may still hold a snapshot; it is dropped rather than folded.
    generation: u64,
}

/// Whether the collector carries on with the next task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Baseline {
    /// The same core, handed another config.
    #[default]
    Keep,
    /// Another core process, whose counts start again: what the last one reported is no baseline
    /// for them, even where they already passed it.
    Reset,
}

impl Shared {
    /// Today's report, reading the days before first where needed. Days that could not be read
    /// are left out of this report, and read again for the next.
    fn report(&mut self) -> Option<Report> {
        let ledger = self.ledger.as_ref()?;
        let history = match &self.history {
            Some(history) => history.clone(),
            None => match ledger.history() {
                (history, Completeness::Whole) => self.history.insert(history).clone(),
                (history, Completeness::Partial) => history,
            },
        };
        Some(ledger.report(history))
    }

    /// Turn to today, if a day ended, without waiting for a snapshot.
    fn turn(&mut self) {
        let day = today();
        if let Some(ledger) = self.ledger.as_mut()
            && ledger.day() != day
        {
            ledger.turn(day);
            self.history = None;
        }
    }

    /// Write the totals if they changed, logging a failure.
    fn flush(&mut self) {
        if let Some(ledger) = self.ledger.as_mut()
            && let Err(error) = ledger.flush()
        {
            tracing::warn!(%error, "could not write the traffic totals");
        }
    }
}

#[derive(Debug)]
pub(super) struct Tap {
    paths: AppPaths,
    /// The window, for the saved statistics while no task runs, as when the core did not start.
    events: UnboundedSender<Event>,
    shared: Arc<Mutex<Shared>>,
    wanted: watch::Sender<Wanted>,
    settings: watch::Sender<StatsSettings>,
    task: Option<JoinHandle<()>>,
}

impl Tap {
    pub(super) fn new(paths: &AppPaths, events: UnboundedSender<Event>) -> Self {
        Self {
            paths: paths.clone(),
            events,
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
                    // Today first, under the days kept so far, as no task may have turned it.
                    ledger.turn(today());
                    ledger.keep(settings.keep);
                    shared.history = None;
                }
                Some(_) => {}
                None => shared.ledger = Some(Ledger::open(&self.paths, today(), settings.keep)),
            }
            // Counting again after statistics were off: what moved meanwhile is not counted. Done
            // here, as the task that saw them off may be replaced before it sees them on.
            if !self.settings.borrow().enable && settings.enable {
                shared.baseline = Baseline::Reset;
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
        // With no task to send them, as when the core did not start, what is saved goes at once.
        // Every report goes out under the lock, so none built before a clear arrives after it.
        if let (None, Feed::Stats, Switch::On) = (&self.task, feed, switch) {
            let mut shared = lock(&self.shared);
            // No task turns the day meanwhile.
            shared.turn();
            if let Some(report) = shared.report() {
                let _ = self.events.send(Event::SavedStats(Box::new(report)));
            }
        }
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

    /// Follow the core behind `client`. The totals are written first, so that restarts, as when
    /// profiles change one after another, cannot keep putting off the next write. The counts go
    /// on from the last snapshot unless [`Tap::replace_core`] said another process comes.
    pub(super) fn start(&mut self, client: &Client, replies: &CoreReplies) {
        self.stop();
        let generation = {
            let mut shared = lock(&self.shared);
            shared.flush();
            shared.generation += 1;
            shared.generation
        };
        self.task = Some(tokio::spawn(run(
            client.clone(),
            replies.clone(),
            Arc::clone(&self.shared),
            generation,
            self.wanted.subscribe(),
            self.settings.subscribe(),
        )));
    }

    /// The core is about to be replaced by another process, as when it restarts or the settings
    /// relaunch it: the next [`Tap::start`] counts from a new baseline. Marked rather than reset
    /// now, as the task may still fold a snapshot of the old core until then.
    pub(super) fn replace_core(&self) {
        let mut shared = lock(&self.shared);
        shared.baseline = Baseline::Reset;
        // What the task still gets until it is replaced is the old core's.
        shared.generation += 1;
    }

    /// Stop following the core, as when the session is given up, and write the totals. A later
    /// [`Tap::start`] follows the next one.
    pub(super) fn pause(&mut self) {
        self.stop();
        let mut shared = lock(&self.shared);
        // A snapshot the aborted task still holds is the given-up core's, and so is what the last
        // one showed: neither counts, nor is kept while nothing follows a core.
        shared.generation += 1;
        shared.collector = Collector::default();
        shared.flush();
    }

    fn stop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }

    /// Stop following the core and write the totals, without waiting on anything. The ledger is
    /// taken out first, so a snapshot the aborted task still holds cannot count after the write.
    pub(super) fn finish(&mut self) {
        self.stop();
        let mut shared = lock(&self.shared);
        shared.flush();
        shared.ledger = None;
    }

    /// Forget every day's totals and the closed connections, also before the settings are known,
    /// as when the core did not start, and send the window the report as it now stands. The task
    /// is left behind: a running core is followed again with [`Tap::start`].
    pub(super) fn clear(&self) -> Result<(), StatsError> {
        let mut shared = lock(&self.shared);
        let cleared = match shared.ledger.as_mut() {
            Some(ledger) => ledger.clear(),
            None => Ledger::clear_files(&self.paths),
        };
        match cleared {
            Ok(()) => {
                shared.history = Some(History::default());
                // What the last snapshot showed is no baseline for after the clear, and a snapshot
                // the task already holds, or that waits on its socket, was taken before it: the
                // task's are dropped from now on, and [`Tap::start`] follows the core afresh.
                shared.collector = Collector::default();
                shared.generation += 1;
                // Under the lock, as every report, so none built before the clear comes after.
                if let Some(report) = shared.report() {
                    let _ = self.events.send(Event::SavedStats(Box::new(report)));
                }
                Ok(())
            }
            // Some days may be gone and others not: they are read again when next needed.
            Err(error) => {
                shared.history = None;
                Err(error)
            }
        }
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
    generation: u64,
    mut wanted: watch::Receiver<Wanted>,
    mut settings: watch::Receiver<StatsSettings>,
) {
    let mut flush = tokio::time::interval(FLUSH_EVERY);
    flush.reset();
    let mut paced = pace(*wanted.borrow_and_update(), *settings.borrow_and_update());
    // Paused from the start, as when statistics went off and the task that would have seen it was
    // replaced first: the last snapshot is let go of here, as at a pause below, unless this task
    // was replaced meanwhile too.
    if paced.is_none() {
        let mut shared = lock(&shared);
        if shared.generation == generation {
            shared.collector = Collector::default();
        }
    }
    let mut stream = paced.map(|every| Box::pin(client.connection_updates(every)));
    // A window that already watches gets what is saved at once, whether or not the core answers;
    // the next snapshot brings it up to date.
    let mut owed = Switch::On;
    if wanted.borrow().stats == Switch::On {
        let mut shared = lock(&shared);
        // Today, also while the core does not answer.
        shared.turn();
        if let Some(report) = shared.report() {
            let _ = replies.send(Event::SavedStats(Box::new(report)));
        }
    }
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
                // A window that starts watching gets what is saved at once, whether or not the
                // core answers; the next snapshot brings it up to date.
                if wanted.borrow().stats == Switch::On {
                    let mut shared = lock(&shared);
                    shared.turn();
                    if let Some(report) = shared.report() {
                        let _ = replies.send(Event::SavedStats(Box::new(report)));
                    }
                }
                owed = Switch::On;
            }
            changed = settings.changed() => {
                if changed.is_err() {
                    return;
                }
            }
            _ = flush.tick() => {
                // A day that ended is Today no more for a window that watches, and a write
                // compacts today's breakdowns, which may move rows into Others: it gets both.
                let mut shared = lock(&shared);
                shared.turn();
                shared.flush();
                if wanted.borrow().stats == Switch::On
                    && let Some(report) = shared.report()
                {
                    let _ = replies.send(Event::SavedStats(Box::new(report)));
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
                        owed = take(&shared, generation, &replies, snapshot, watching, tallying, owed);
                    }
                    Some(Err(error)) => {
                        [(watching.connections, Feed::Connections), (watching.stats, Feed::Stats)]
                            .into_iter()
                            .filter(|(switch, _)| *switch == Switch::On)
                            .for_each(|(_, feed)| {
                                let _ = replies.send(Event::FeedLost(feed));
                            });
                        // The next snapshot tells the window the feed is back, changed or not.
                        owed = Switch::On;
                        match error {
                            // One that does not decode: the stream stays open, on the same core, and
                            // the next one counts from the one before.
                            mihomo_client::Error::Decode(error) => {
                                tracing::warn!(%error, "skipping a connections snapshot that does not decode");
                            }
                            // The stream broke. The next snapshot may come from another process, as
                            // when the core crashed and started again, whose counts start from zero
                            // but may have passed the old ones: it is a new baseline. Not for a task
                            // replaced meanwhile, whose successor may have one already.
                            // What the last snapshot showed is let go of now: the core may stay away.
                            _ => {
                                let mut shared = lock(&shared);
                                if shared.generation == generation {
                                    shared.baseline = Baseline::Reset;
                                    shared.collector = Collector::default();
                                }
                            }
                        }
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
            // Pausing lets go of what the last snapshot showed, and counting again starts from the
            // next: what moved during a pause is not counted.
            // Not for a task replaced meanwhile, whose successor folds into the collector now.
            if paced.is_none() || now.is_none() {
                let mut shared = lock(&shared);
                if shared.generation == generation {
                    shared.collector = Collector::default();
                }
            }
            paced = now;
            stream = paced.map(|every| Box::pin(client.connection_updates(every)));
        }
    }
}

/// Fold `snapshot` into the ledger and tell the window what it watches. Returns whether the
/// statistics are still owed to the window.
fn take(
    shared: &Mutex<Shared>,
    generation: u64,
    replies: &CoreReplies,
    snapshot: Connections,
    watching: Wanted,
    tallying: Tallying,
    owed: Switch,
) -> Switch {
    let report = {
        let mut shared = lock(shared);
        // A task replaced meanwhile holds another core's snapshot.
        if shared.generation != generation {
            return owed;
        }
        if shared.baseline == Baseline::Reset {
            shared.collector = Collector::default();
            shared.baseline = Baseline::Keep;
        }
        let folded = shared
            .collector
            .fold(&snapshot, jiff::Timestamp::now().as_second());
        // Bytes change the report only while they are counted; closed connections always do.
        let moved = match tallying {
            Tallying::On => folded.total != Tally::default() || !folded.moved.is_empty(),
            Tallying::Off => false,
        } || !folded.closed.is_empty();
        let day = today();
        let Some(ledger) = shared.ledger.as_mut() else {
            return owed;
        };
        let new_day = ledger.day() != day;
        ledger.record(day, folded, tallying);
        if new_day {
            shared.history = None;
        }
        // Sent under the lock, so a report built before a clear cannot arrive after it.
        match (watching.stats, moved || new_day, owed) {
            (Switch::On, true, _) | (Switch::On, _, Switch::On) => shared.report().map(|report| {
                let _ = replies.send(Event::Stats(Box::new(report)));
            }),
            (Switch::On, false, Switch::Off) | (Switch::Off, _, _) => None,
        }
    };
    // A window that has moved on to another core hears none of this.
    if watching.connections == Switch::On {
        let _ = replies.send(Event::Connections(Box::new(snapshot)));
    }
    match report {
        Some(()) => Switch::Off,
        None => owed,
    }
}
