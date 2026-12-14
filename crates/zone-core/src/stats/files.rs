use std::{
    fs::{self, DirBuilder},
    io,
    os::unix::fs::DirBuilderExt as _,
    path::{Path, PathBuf},
};

use jiff::ToSpan as _;
use serde::{Deserialize, Serialize};

use super::{Day, DayTotals, Keep, StatsError};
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

/// `day`'s totals, or `None` without a file. A file that does not read is skipped, with a log
/// line, and is written over by the next flush of that day.
pub(super) fn read(dir: &Path, day: Day) -> Option<DayTotals> {
    let path = path(dir, day);
    let text = match fs::read(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "could not read traffic totals");
            return None;
        }
    };
    match serde_json::from_slice::<File>(&text) {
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
    }
}

pub(super) fn write(dir: &Path, day: Day, totals: &DayTotals) -> Result<(), StatsError> {
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let text = serde_json::to_vec(&File {
        version: VERSION,
        totals: totals.clone(),
    })?;
    Ok(write_atomic(&path(dir, day), &text)?)
}

/// The days that have a file, in no order.
fn days(dir: &Path) -> Vec<Day> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|entry| {
            entry
                .file_name()
                .to_str()?
                .strip_suffix(".json")?
                .parse::<Day>()
                .ok()
        })
        .collect()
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
    days(dir)
        .into_iter()
        .filter(|day| *day < first)
        .for_each(|day| {
            if let Err(error) = fs::remove_file(path(dir, day)) {
                tracing::warn!(%error, %day, "could not delete old traffic totals");
            }
        });
}

/// The days from `first` up to before `today` that have a readable file, oldest first.
pub(super) fn history(dir: &Path, today: Day, first: Day) -> Vec<(Day, DayTotals)> {
    let mut kept: Vec<Day> = days(dir)
        .into_iter()
        .filter(|day| first <= *day && *day < today)
        .collect();
    kept.sort();
    kept.into_iter()
        .filter_map(|day| read(dir, day).map(|totals| (day, totals)))
        .collect()
}

/// Delete what an atomic write left behind when the app stopped between staging a day and putting
/// it in place (`.<day>.json.<suffix>.tmp`): a copy of a day no clear or retention would reach.
pub(super) fn sweep(dir: &Path) {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with('.') && name.ends_with(".tmp"))
        })
        .for_each(|entry| {
            if let Err(error) = fs::remove_file(entry.path()) {
                tracing::warn!(%error, "could not delete a staged traffic totals file");
            }
        });
}

/// Delete every day's file. A directory that cannot be read is an error, so a clear never
/// reports done while days are left.
pub(super) fn remove_all(dir: &Path) -> Result<(), StatsError> {
    sweep(dir);
    let listing = match fs::read_dir(dir) {
        Ok(listing) => listing,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    listing
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect::<io::Result<Vec<_>>>()?
        .into_iter()
        .filter_map(|name| name.to_str()?.strip_suffix(".json")?.parse::<Day>().ok())
        .try_for_each(|day| fs::remove_file(path(dir, day)))
        .map_err(StatsError::from)
}
