use std::{
    fs::{self, DirBuilder},
    io,
    os::unix::fs::DirBuilderExt as _,
    path::{Path, PathBuf},
};

use jiff::ToSpan as _;
use serde::{Deserialize, Serialize};

use super::{Completeness, Day, DayTotals, Keep, StatsError};
use crate::atomic::write_atomic;

/// The format of a day's file; one of another version is skipped.
const VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct File {
    version: u32,
    #[serde(flatten)]
    totals: DayTotals,
}

fn path(dir: &Path, day: Day) -> PathBuf {
    dir.join(format!("{day}.json"))
}

/// `day`'s totals, or `None` without a file. A file that does not parse, or of another version,
/// is skipped with a log line, and is written over by the next flush of that day. `Err` for one
/// that is there but could not be read, which may pass.
pub(super) fn read(dir: &Path, day: Day) -> io::Result<Option<DayTotals>> {
    let path = path(dir, day);
    let text = match fs::read(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    Ok(match serde_json::from_slice::<File>(&text) {
        Ok(File {
            version: VERSION,
            totals,
        }) => Some(totals),
        Ok(File { version, .. }) => {
            tracing::warn!(version, path = %path.display(), "skipping traffic totals of another version");
            None
        }
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "skipping traffic totals that do not parse");
            None
        }
    })
}

pub(super) fn write(dir: &Path, day: Day, totals: &DayTotals) -> Result<(), StatsError> {
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let text = serde_json::to_vec(&File {
        version: VERSION,
        totals: totals.clone(),
    })?;
    Ok(write_atomic(&path(dir, day), &text)?)
}

/// The day a file of the statistics is for, if it is one: exactly `<yyyy-mm-dd>.json`, the name
/// [`write`] gives it, and not another spelling of the same day.
fn day_of(name: &str) -> Option<Day> {
    let day = name.strip_suffix(".json")?.parse::<Day>().ok()?;
    (format!("{day}.json") == name).then_some(day)
}

/// Whether `name` is what an atomic write of a day stages before putting it in place,
/// `.<yyyy-mm-dd>.json.<16 lowercase hex digits>.tmp` (`atomic::write_atomic`), left behind when
/// the app stopped halfway. A name the writer never makes is someone else's, and stays.
fn staged(name: &str) -> bool {
    name.strip_prefix('.')
        .and_then(|name| name.strip_suffix(".tmp"))
        .and_then(|name| name.rsplit_once('.'))
        .is_some_and(|(file, suffix)| {
            day_of(file).is_some()
                && suffix.len() == 16
                && suffix
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        })
}

/// The names in `dir`, none for a directory that is not there.
fn names(dir: &Path) -> io::Result<Vec<String>> {
    match fs::read_dir(dir) {
        Ok(listing) => listing
            .map(|entry| entry.map(|entry| entry.file_name().to_string_lossy().into_owned()))
            .collect(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

/// The days that have a file, in no order.
fn days(dir: &Path) -> io::Result<Vec<Day>> {
    Ok(names(dir)?.iter().filter_map(|name| day_of(name)).collect())
}

/// The first day `keep` keeps, counting back from `today`.
pub(super) fn first_kept(today: Day, keep: Keep) -> Day {
    today
        .checked_sub((keep.days() - 1).days())
        .unwrap_or(Day::MIN)
}

/// Delete the files of the days before what `keep` keeps.
pub(super) fn prune(dir: &Path, today: Day, keep: Keep) {
    let first = first_kept(today, keep);
    match days(dir) {
        Ok(days) => days.into_iter().filter(|day| *day < first).for_each(|day| {
            if let Err(error) = fs::remove_file(path(dir, day)) {
                tracing::warn!(%error, %day, "could not delete old traffic totals");
            }
        }),
        // Tried again as the day turns or the retention changes.
        Err(error) => {
            tracing::warn!(%error, "could not list the traffic totals to delete old ones")
        }
    }
}

/// The days from `first` up to before `today` that have a file that parses, oldest first; partial
/// when the directory cannot be listed or a file cannot be read, which is logged: what did read
/// is there all the same.
pub(super) fn history(dir: &Path, today: Day, first: Day) -> (Vec<(Day, DayTotals)>, Completeness) {
    let listed = match days(dir) {
        Ok(days) => days,
        Err(error) => {
            tracing::warn!(%error, "could not list the traffic totals; trying again later");
            return (Vec::new(), Completeness::Partial);
        }
    };
    let mut kept: Vec<Day> = listed
        .into_iter()
        .filter(|day| first <= *day && *day < today)
        .collect();
    kept.sort();
    kept.into_iter().fold(
        (Vec::new(), Completeness::Whole),
        |(mut read_days, completeness), day| match read(dir, day) {
            Ok(Some(totals)) => {
                read_days.push((day, totals));
                (read_days, completeness)
            }
            Ok(None) => (read_days, completeness),
            Err(error) => {
                tracing::warn!(%error, %day, "could not read traffic totals; trying again later");
                (read_days, Completeness::Partial)
            }
        },
    )
}

/// Delete what an atomic write left behind when the app stopped between staging a day and putting
/// it in place: a copy of a day no clear or retention would reach otherwise.
pub(super) fn sweep(dir: &Path) -> io::Result<()> {
    names(dir)?
        .iter()
        .filter(|name| staged(name))
        .try_for_each(|name| fs::remove_file(dir.join(name)))
}

/// Delete every day's file, and what was staged for one. A directory that cannot be read, or a
/// file that cannot be deleted, is an error, so a clear never reports done while days are left.
pub(super) fn remove_all(dir: &Path) -> Result<(), StatsError> {
    sweep(dir)?;
    names(dir)?
        .iter()
        .filter(|name| day_of(name).is_some())
        .try_for_each(|name| fs::remove_file(dir.join(name)))
        .map_err(StatsError::from)
}
