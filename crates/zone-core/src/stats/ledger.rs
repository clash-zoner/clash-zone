use std::{cmp::Reverse, collections::BTreeMap, collections::VecDeque, path::PathBuf, sync::Arc};

use serde::{Deserialize, Serialize};

use super::{
    Closed, Day, Dimension, Folded, Keep, Report, StatsError, Tally, files, report::History,
};
use crate::paths::AppPaths;

/// The most keys a breakdown names for one day; the rest add up in its `other`.
pub const BREAKDOWN_KEYS: usize = 200;
/// The most closed connections kept, the latest.
pub const CLOSED_KEPT: usize = 300;

/// One day's traffic by the keys of one [`Dimension`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Breakdown {
    pub rows: BTreeMap<String, Tally>,
    /// What keys no longer named moved.
    pub other: Tally,
}

impl Breakdown {
    /// Count `bytes` for `key`. A breakdown that grew to twice [`BREAKDOWN_KEYS`] is compacted,
    /// so that one with many hosts stays small; a key dropped and seen again starts from zero.
    fn add(&mut self, key: &str, bytes: Tally) {
        let entry = self.rows.entry(key.to_owned()).or_default();
        *entry = entry.plus(bytes);
        if self.rows.len() >= 2 * BREAKDOWN_KEYS {
            self.compact();
        }
    }

    /// Keep the [`BREAKDOWN_KEYS`] busiest keys and add up the rest in `other`.
    fn compact(&mut self) {
        let mut rows: Vec<(String, Tally)> = std::mem::take(&mut self.rows).into_iter().collect();
        rows.sort_by_key(|(_, tally)| Reverse(tally.upload.saturating_add(tally.download)));
        let rest = rows.split_off(BREAKDOWN_KEYS.min(rows.len()));
        self.other = rest
            .into_iter()
            .fold(self.other, |other, (_, tally)| other.plus(tally));
        self.rows = rows.into_iter().collect();
    }
}

/// One day's traffic: everything the core moved, and each breakdown of what open connections
/// moved.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DayTotals {
    pub total: Tally,
    pub process: Breakdown,
    pub host: Breakdown,
    pub source: Breakdown,
    pub proxy: Breakdown,
    pub rule: Breakdown,
}

impl DayTotals {
    pub fn breakdown(&self, dimension: Dimension) -> &Breakdown {
        match dimension {
            Dimension::Process => &self.process,
            Dimension::Host => &self.host,
            Dimension::Source => &self.source,
            Dimension::Proxy => &self.proxy,
            Dimension::Rule => &self.rule,
        }
    }

    pub(super) fn record(&mut self, folded: &Folded) {
        self.total = self.total.plus(folded.total);
        folded.moved.iter().for_each(|moved| {
            Dimension::ALL.into_iter().for_each(|dimension| {
                let key = moved.keys.get(dimension);
                match dimension {
                    Dimension::Process => self.process.add(key, moved.bytes),
                    Dimension::Host => self.host.add(key, moved.bytes),
                    Dimension::Source => self.source.add(key, moved.bytes),
                    Dimension::Proxy => self.proxy.add(key, moved.bytes),
                    Dimension::Rule => self.rule.add(key, moved.bytes),
                }
            })
        });
    }
}

/// Whether what moved is counted, or only the closed connections kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tallying {
    On,
    Off,
}

/// Whether today's totals changed since they were last written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Written {
    Yes,
    No,
}

/// Today's totals and the latest closed connections, with the files of the days before.
///
/// One file per local day, `stats/<yyyy-mm-dd>.json`, holds that day's [`DayTotals`]. Only
/// today's is written, by [`Ledger::flush`]; a day older than the settings keep is deleted.
/// Closed connections are kept in memory only.
#[derive(Debug)]
pub struct Ledger {
    dir: PathBuf,
    keep: Keep,
    day: Day,
    totals: DayTotals,
    /// Oldest first.
    closed: VecDeque<Closed>,
    written: Written,
    /// Finished days whose write failed, oldest first, written again with the next flush.
    unsaved: Vec<(Day, DayTotals)>,
}

impl Ledger {
    /// The ledger of `paths` on `today`, carrying on with what today's file holds; days older
    /// than `keep` are deleted.
    pub fn open(paths: &AppPaths, today: Day, keep: Keep) -> Self {
        let dir = paths.stats_dir();
        files::prune(&dir, today, keep);
        Self {
            totals: files::read(&dir, today).unwrap_or_default(),
            dir,
            keep,
            day: today,
            closed: VecDeque::new(),
            written: Written::Yes,
            unsaved: Vec::new(),
        }
    }

    /// Move on to `day`, if it is another: write the finished day, delete the days no longer kept,
    /// and start the new one from its file where there is one. Called with every snapshot, and
    /// now and then without, so days are deleted on time also when none arrive.
    pub fn turn(&mut self, day: Day) {
        if day != self.day {
            if let Err(error) = self.flush() {
                tracing::warn!(%error, "could not write the day's traffic totals; trying again later");
                self.unsaved.push((self.day, self.totals.clone()));
            }
            files::prune(&self.dir, day, self.keep);
            self.day = day;
            self.totals = files::read(&self.dir, day).unwrap_or_default();
            // The new day is as its file has it, or empty: nothing of it to write yet.
            self.written = Written::Yes;
        }
    }

    /// Count what moved on `day`, turning to it first ([`Ledger::turn`]).
    pub fn record(&mut self, day: Day, folded: Folded, tallying: Tallying) {
        self.turn(day);
        match (
            tallying,
            folded.total == Tally::default() && folded.moved.is_empty(),
        ) {
            (Tallying::On, false) => {
                self.totals.record(&folded);
                self.written = Written::No;
            }
            (Tallying::On, true) | (Tallying::Off, _) => {}
        }
        self.closed.extend(folded.closed);
        let excess = self.closed.len().saturating_sub(CLOSED_KEPT);
        self.closed.drain(..excess);
    }

    /// The day the ledger counts for.
    pub fn day(&self) -> Day {
        self.day
    }

    /// Write today's totals, if they changed since.
    pub fn flush(&mut self) -> Result<(), StatsError> {
        while let Some((day, totals)) = self.unsaved.first() {
            files::write(&self.dir, *day, totals)?;
            self.unsaved.remove(0);
        }
        match self.written {
            Written::Yes => Ok(()),
            Written::No => {
                // A day on disk names at most BREAKDOWN_KEYS keys in each breakdown.
                [
                    &mut self.totals.process,
                    &mut self.totals.host,
                    &mut self.totals.source,
                    &mut self.totals.proxy,
                    &mut self.totals.rule,
                ]
                .into_iter()
                .for_each(Breakdown::compact);
                files::write(&self.dir, self.day, &self.totals)?;
                self.written = Written::Yes;
                Ok(())
            }
        }
    }

    /// Forget everything: every day's file, today's totals and the closed connections.
    pub fn clear(&mut self) -> Result<(), StatsError> {
        self.totals = DayTotals::default();
        self.unsaved.clear();
        self.closed.clear();
        self.written = Written::Yes;
        files::remove_all(&self.dir)
    }

    /// Delete every day's file of `paths`, with no ledger open, as before the settings are known.
    pub fn clear_files(paths: &AppPaths) -> Result<(), StatsError> {
        files::remove_all(&paths.stats_dir())
    }

    /// Keep the days of `keep` from now on, deleting older ones.
    pub fn keep(&mut self, keep: Keep) {
        self.keep = keep;
        files::prune(&self.dir, self.day, keep);
    }

    /// The days before today that are kept, read from their files, and those still to be written
    /// as they stand in memory.
    pub fn history(&self) -> History {
        let mut days: Vec<(Day, DayTotals)> = files::history(&self.dir, self.day, self.keep)
            .into_iter()
            .filter(|(day, _)| !self.unsaved.iter().any(|(unsaved, _)| unsaved == day))
            .chain(self.unsaved.iter().cloned())
            .collect();
        days.sort_by_key(|(day, _)| *day);
        Arc::new(days)
    }

    /// Today's totals and closed connections, with `history` for the days before.
    pub fn report(&self, history: History) -> Report {
        Report {
            day: self.day,
            today: self.totals.clone(),
            history,
            closed: self.closed.iter().cloned().collect(),
        }
    }
}
