use std::{cmp::Reverse, collections::BTreeMap, sync::Arc};

use jiff::ToSpan as _;

use super::{Closed, Day, DayTotals, Dimension, Tally};

/// The days before today, oldest first, shared because they do not change during the day.
pub type History = Arc<Vec<(Day, DayTotals)>>;

/// What the statistics show: today's totals as they stand, the days kept before, and the latest
/// closed connections, oldest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub day: Day,
    pub today: DayTotals,
    pub history: History,
    pub closed: Vec<Closed>,
}

/// The days a view adds up, today among them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Range {
    #[default]
    Today,
    Week,
    Month,
}

impl Range {
    /// The longest range a view adds up: no report needs days before it.
    pub(super) const LONGEST: Self = Self::Month;

    pub(super) const fn days(self) -> i32 {
        match self {
            Self::Today => 1,
            Self::Week => 7,
            Self::Month => 30,
        }
    }
}

/// One breakdown over a range, busiest first.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Ranked {
    pub rows: Vec<(String, Tally)>,
    /// What the rows left out moved, and what keys dropped from a day's breakdown moved.
    pub other: Tally,
    /// Everything the core moved.
    pub total: Tally,
    /// What the core moved that no open connection showed: connections that opened and closed
    /// between two snapshots, and the last bytes of those that closed.
    pub unattributed: Tally,
}

impl Report {
    /// The `limit` busiest keys of `dimension` over `range`, the rest added up in `other`.
    pub fn top(&self, range: Range, dimension: Dimension, limit: usize) -> Ranked {
        let first = self
            .day
            .checked_sub((range.days() - 1).days())
            .unwrap_or(Day::MIN);
        let days: Vec<&DayTotals> = self
            .history
            .iter()
            .filter(|(day, _)| first <= *day)
            .map(|(_, totals)| totals)
            .chain([&self.today])
            .collect();
        let mut keys: BTreeMap<&str, Tally> = BTreeMap::new();
        days.iter()
            .flat_map(|totals| &totals.breakdown(dimension).rows)
            .for_each(|(key, tally)| {
                let entry = keys.entry(key.as_str()).or_default();
                *entry = entry.plus(*tally);
            });
        let mut rows: Vec<(String, Tally)> = keys
            .into_iter()
            .map(|(key, tally)| (key.to_owned(), tally))
            .collect();
        rows.sort_by_key(|(_, tally)| Reverse(tally.upload.saturating_add(tally.download)));
        let rest = rows.split_off(limit.min(rows.len()));
        let other = days
            .iter()
            .map(|totals| totals.breakdown(dimension).other)
            .chain(rest.into_iter().map(|(_, tally)| tally))
            .fold(Tally::default(), Tally::plus);
        let total = days
            .iter()
            .map(|totals| totals.total)
            .fold(Tally::default(), Tally::plus);
        let shown = rows
            .iter()
            .map(|(_, tally)| *tally)
            .fold(other, Tally::plus);
        Ranked {
            unattributed: Tally {
                upload: total.upload.saturating_sub(shown.upload),
                download: total.download.saturating_sub(shown.download),
                connections: total.connections.saturating_sub(shown.connections),
            },
            rows,
            other,
            total,
        }
    }
}
