use std::{cmp::Reverse, collections::BTreeMap, collections::VecDeque, path::PathBuf, sync::Arc};

use serde::{Deserialize, Serialize};

use super::{
    Closed, Day, Dimension, Folded, Keep, Keys, Range, Report, StatsError, Tally,
    files::{self, Sweep},
    report::History,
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
            let Keys {
                process,
                host,
                source,
                proxy,
                rule,
            } = &moved.keys;
            [
                (&mut self.process, process),
                (&mut self.host, host),
                (&mut self.source, source),
                (&mut self.proxy, proxy),
                (&mut self.rule, rule),
            ]
            .into_iter()
            .for_each(|(breakdown, key)| {
                let entry = breakdown.rows.entry(key.clone()).or_default();
                *entry = entry.plus(moved.bytes);
                // One that grew to twice BREAKDOWN_KEYS is compacted, so that one with many hosts
                // stays small; a key dropped and seen again starts from zero.
                if breakdown.rows.len() >= 2 * BREAKDOWN_KEYS {
                    breakdown.compact();
                }
            });
        });
    }
}

/// Whether [`Ledger::history`] read every day it reaches back to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Completeness {
    Whole,
    /// Some files could not be read: worth reading again rather than keeping.
    Partial,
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
    /// Finished days whose write failed, by day, each tried again with every flush until it is
    /// written or no longer kept.
    unsaved: BTreeMap<Day, DayTotals>,
}

/// What `day`'s file holds, to count on from: nothing without one, or with one that cannot be
/// read, which is logged, and written over by the next flush of that day.
fn carried(dir: &std::path::Path, day: Day) -> DayTotals {
    files::read(dir, day)
        .unwrap_or_else(|error| {
            tracing::warn!(%error, %day, "could not read traffic totals");
            None
        })
        .unwrap_or_default()
}

impl Ledger {
    /// The ledger of `paths` on `today`, carrying on with what today's file holds; days older
    /// than `keep` are deleted.
    pub fn open(paths: &AppPaths, today: Day, keep: Keep) -> Self {
        let dir = paths.stats_dir();
        files::prune(&dir, today, keep);
        if let Err(error) = files::sweep(&dir, Sweep::Staged) {
            tracing::warn!(%error, "could not delete staged traffic totals");
        }
        Self {
            totals: carried(&dir, today),
            dir,
            keep,
            day: today,
            closed: VecDeque::new(),
            written: Written::Yes,
            unsaved: BTreeMap::new(),
        }
    }

    /// Move on to `day`, if it is another: write the finished day, or keep it to write later,
    /// delete the days no longer kept, and start the new one from where it was left: a day still
    /// waiting to be written, as when the clock went back, or its file. Called with every
    /// snapshot, and now and then without, so days are deleted on time also when none arrive.
    pub fn turn(&mut self, day: Day) {
        if day != self.day {
            if let Err(error) = self.flush() {
                tracing::warn!(%error, "could not write the traffic totals; trying again later");
            }
            if self.written == Written::No {
                // Compacted by the flush that failed, as a day on disk is.
                self.unsaved.insert(self.day, self.totals.clone());
            }
            self.day = day;
            self.prune();
            (self.totals, self.written) = match self.unsaved.remove(&day) {
                Some(totals) => (totals, Written::No),
                None => (carried(&self.dir, day), Written::Yes),
            };
        }
    }

    /// Delete the days no longer kept, on disk and waiting to be written.
    fn prune(&mut self) {
        files::prune(&self.dir, self.day, self.keep);
        let first = files::first_kept(self.day, self.keep);
        self.unsaved.retain(|day, _| first <= *day);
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
        // Room is made before the newest are added, and only for as many as are kept, so a batch
        // of thousands closing at once does not leave the list holding room for all of them.
        let arriving = folded.closed.len().min(CLOSED_KEPT);
        let excess = (self.closed.len() + arriving).saturating_sub(CLOSED_KEPT);
        self.closed.drain(..excess);
        let skipped = folded.closed.len() - arriving;
        self.closed.extend(folded.closed.into_iter().skip(skipped));
    }

    /// The day the ledger counts for.
    pub fn day(&self) -> Day {
        self.day
    }

    /// Write the days waiting to be written and today's totals, if they changed since. Each is
    /// tried on its own, so one that fails does not hold the others back; the first failure is
    /// reported once all were tried.
    pub fn flush(&mut self) -> Result<(), StatsError> {
        let mut failed = None;
        let dir = &self.dir;
        self.unsaved
            .retain(|day, totals| match files::write(dir, *day, totals) {
                Ok(()) => false,
                Err(error) => {
                    failed.get_or_insert(error);
                    true
                }
            });
        match self.written {
            Written::Yes => {}
            Written::No => {
                // A day on disk names at most BREAKDOWN_KEYS keys in each breakdown.
                let totals = &mut self.totals;
                [
                    &mut totals.process,
                    &mut totals.host,
                    &mut totals.source,
                    &mut totals.proxy,
                    &mut totals.rule,
                ]
                .into_iter()
                .for_each(Breakdown::compact);
                match files::write(&self.dir, self.day, &self.totals) {
                    Ok(()) => self.written = Written::Yes,
                    Err(error) => {
                        failed.get_or_insert(error);
                    }
                }
            }
        }
        failed.map_or(Ok(()), Err)
    }

    /// Forget everything: every day's file, today's totals and the closed connections. The files go
    /// first: a clear that fails leaves what is in memory as it was, to be written again.
    pub fn clear(&mut self) -> Result<(), StatsError> {
        files::sweep(&self.dir, Sweep::Everything)?;
        self.totals = DayTotals::default();
        self.unsaved.clear();
        self.closed.clear();
        self.written = Written::Yes;
        Ok(())
    }

    /// Delete every day's file of `paths`, with no ledger open, as before the settings are known.
    pub fn clear_files(paths: &AppPaths) -> Result<(), StatsError> {
        Ok(files::sweep(&paths.stats_dir(), Sweep::Everything)?)
    }

    /// Keep the days of `keep` from now on, deleting older ones.
    pub fn keep(&mut self, keep: Keep) {
        self.keep = keep;
        self.prune();
    }

    /// The days before today that a report reaches back to, as far as they are kept: those
    /// waiting to be written as they stand in memory, the others as their files have them. Kept
    /// days older than the longest view are left on disk, as no view adds them up. Partial when
    /// the files could not all be read, which may pass: the days waiting to be written and those
    /// that did read are there, the others are not, and are not to be taken for days without
    /// traffic.
    pub fn history(&self) -> (History, Completeness) {
        let first = files::first_kept(self.day, self.keep).max(
            self.day
                .checked_sub(jiff::Span::new().days(i64::from(Range::LONGEST.days() - 1)))
                .unwrap_or(Day::MIN),
        );
        let (on_disk, completeness) = files::history(&self.dir, self.day, first);
        let mut days: Vec<(Day, DayTotals)> = on_disk
            .into_iter()
            .filter(|(day, _)| !self.unsaved.contains_key(day))
            .chain(
                self.unsaved
                    .iter()
                    .filter(|(day, _)| first <= **day && **day < self.day)
                    .map(|(day, totals)| (*day, totals.clone())),
            )
            .collect();
        days.sort_by_key(|(day, _)| *day);
        (Arc::new(days), completeness)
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
