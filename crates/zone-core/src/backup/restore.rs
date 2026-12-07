//! Replacing the restored files as one transaction that survives being cut off at any point.
//!
//! A restore works in `<home>/.restore/`: the archive's files are staged in `new/`, and the
//! entries they replace are parked in `old/`. Once everything is staged and synced to disk, a
//! journal is written there, and from that moment the swap is committed: whatever stops it, the
//! next start carries it through before anything reads the home ([`finish_interrupted`]). Without a
//! journal nothing in the home has moved yet, so an interrupted restore is simply discarded.
//!
//! The journal records only which way to go and which entries the archive has. Every step is
//! worked out from where the entries are now, so finishing can itself be cut off and run again:
//!
//! - an entry in `new/` has not been moved in yet, so the one in the home, if any, is the old one;
//! - an entry the archive has but `new/` no longer holds is the one in the home now;
//! - anything in `old/` is a displaced old entry.

use std::{
    fs::{self, DirBuilder, File},
    io,
    os::unix::fs::DirBuilderExt as _,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::{AppPaths, atomic::write_atomic};

/// The entries of the app's home that a backup replaces. Everything else under the home, such as
/// the core's own files, is left alone.
const TARGETS: [&str; 4] = ["settings.toml", "profiles.toml", "profiles", "overlays"];
/// Where a restore in progress keeps its files, inside the home.
const DIR: &str = ".restore";
const JOURNAL: &str = "journal.json";

/// How a failed [`Stage::commit`] left the home.
#[derive(Debug)]
pub(super) enum SwapError {
    /// The swap failed and every move was undone: the home is as it was before.
    RolledBack(io::Error),
    /// The swap failed and undoing it failed too. The journal stays, so the next start finishes
    /// undoing it before anything reads the home.
    Stranded(io::Error),
}

/// Which way a committed restore is going.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Direction {
    /// Put the archive's entries in place of the home's.
    Forward,
    /// The swap failed: put the home's own entries back.
    Back,
}

/// The record that makes a restore a transaction; see the module docs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Journal {
    direction: Direction,
    /// The [`TARGETS`] the archive has. A target missing from it is removed from the home.
    staged: Vec<String>,
}

impl Journal {
    fn read(root: &Path) -> io::Result<Self> {
        serde_json::from_slice(&fs::read(root.join(JOURNAL))?)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
    }

    /// Store the journal durably: once this returns, a crash cannot lose it.
    fn write(&self, root: &Path) -> io::Result<()> {
        write_atomic(&root.join(JOURNAL), &serde_json::to_vec(self)?)?;
        sync_dir(root)
    }

    /// Every rename still needed to reach the journal's direction from where the entries are.
    fn moves(&self, home: &Path, root: &Path) -> io::Result<Vec<(PathBuf, PathBuf)>> {
        self.plan(home, root, |path| match path.symlink_metadata() {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        })
    }

    /// [`Journal::moves`], with `exists` saying which paths hold an entry, so that the plan can
    /// also be worked out on a model of the file system.
    fn plan(
        &self,
        home: &Path,
        root: &Path,
        exists: impl Fn(&Path) -> io::Result<bool>,
    ) -> io::Result<Vec<(PathBuf, PathBuf)>> {
        let ordered = match self.direction {
            Direction::Forward => TARGETS.to_vec(),
            Direction::Back => TARGETS.into_iter().rev().collect(),
        };
        ordered
            .into_iter()
            .try_fold(Vec::new(), |mut moves, target| {
                let (current, new, old) = (
                    home.join(target),
                    root.join("new").join(target),
                    root.join("old").join(target),
                );
                let staged = self.staged.iter().any(|staged| staged == target);
                let (in_home, in_new, in_old) = (exists(&current)?, exists(&new)?, exists(&old)?);
                let (first, then) = match self.direction {
                    // The entry in the home is the old one, unless the new one already left `new/`.
                    Direction::Forward => (
                        match (in_home, staged, in_new) {
                            (true, false, _) | (true, true, true) => Some((current.clone(), old)),
                            (true, true, false) | (false, _, _) => None,
                        },
                        match (staged, in_new) {
                            (true, true) => Some((new, current)),
                            (true, false) | (false, _) => None,
                        },
                    ),
                    // The new entry is in the home once it left `new/`; the old one waits in `old/`.
                    Direction::Back => (
                        match (staged, in_new, in_home) {
                            (true, false, true) => Some((current.clone(), new)),
                            (true, false, false) | (true, true, _) | (false, _, _) => None,
                        },
                        match in_old {
                            true => Some((old, current)),
                            false => None,
                        },
                    ),
                };
                moves.extend(first.into_iter().chain(then));
                Ok(moves)
            })
    }

    /// Make every remaining move, then sync the directories they changed.
    fn carry_out(&self, home: &Path, root: &Path) -> io::Result<()> {
        self.moves(home, root)?
            .into_iter()
            .try_for_each(|(from, to)| fs::rename(from, to))?;
        [home.to_path_buf(), root.join("new"), root.join("old")]
            .iter()
            .try_for_each(|dir| sync_dir(dir))
    }
}

/// Make the entries of `dir` durable, such as a file just renamed into it.
fn sync_dir(dir: &Path) -> io::Result<()> {
    File::open(dir)?.sync_all()
}

/// Remove the journal, and only once that is on disk, the rest of the restore's directory. In
/// the other order a crash could leave a journal pointing at entries already deleted.
fn close(root: &Path) {
    let removed = fs::remove_file(root.join(JOURNAL))
        .and_then(|()| sync_dir(root))
        .and_then(|()| fs::remove_dir_all(root));
    if let Err(error) = removed {
        tracing::warn!(%error, dir = %root.display(), "a finished restore was not cleaned up; the next start does it");
    }
}

/// Carry a restore that was cut off, by a crash or a kill, to its end; call it before anything
/// reads the files a backup replaces.
///
/// A journal means the swap was committed, so it is finished in the journal's direction. A
/// restore directory without one had not moved anything yet, so it is deleted. Running this again
/// at any point, also after it was cut off itself, gives the same result.
pub(crate) fn finish_interrupted(paths: &AppPaths) -> io::Result<()> {
    let root = paths.home().join(DIR);
    match Journal::read(&root) {
        Ok(journal) => {
            journal.carry_out(paths.home(), &root)?;
            tracing::warn!(direction = ?journal.direction, "finished a backup restore that was cut off");
            close(&root);
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => match fs::remove_dir_all(&root) {
            Ok(()) => {
                tracing::warn!("discarded the staged files of a backup restore that was cut off");
                Ok(())
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        },
        Err(error) => Err(error),
    }
}

/// Whether dropping a [`Stage`] deletes it.
#[derive(Debug, Clone, Copy)]
enum Phase {
    /// Only staged files: nothing in the home has moved, and dropping the stage deletes them.
    Staging,
    /// The journal is written: only finishing or undoing the swap may remove the directory.
    Committed,
}

/// A restore in progress: the archive's files are written to [`Stage::files`], laid out like the
/// home, then [`Stage::commit`] swaps them in.
#[derive(Debug)]
pub(super) struct Stage {
    home: PathBuf,
    root: PathBuf,
    phase: Phase,
}

impl Stage {
    /// Finish whatever an earlier restore left behind, then start an empty stage in `home`.
    pub(super) fn begin(home: &Path) -> io::Result<Self> {
        finish_interrupted(&AppPaths::at(home))?;
        let root = home.join(DIR);
        fs::create_dir_all(home)?;
        DirBuilder::new().mode(0o700).create(&root)?;
        let stage = Self {
            home: home.to_path_buf(),
            root,
            phase: Phase::Staging,
        };
        ["new/profiles", "new/overlays", "old"]
            .iter()
            .try_for_each(|dir| {
                DirBuilder::new()
                    .recursive(true)
                    .create(stage.root.join(dir))
            })?;
        Ok(stage)
    }

    /// Where the archive's files go, as if this were the home.
    pub(super) fn files(&self) -> PathBuf {
        self.root.join("new")
    }

    /// Swap the staged files into the home, parking the entries they replace, as one transaction.
    ///
    /// The staged files are synced and the journal written before anything moves. If a move
    /// fails, the swap is undone in the same journalled way.
    pub(super) fn commit(mut self) -> Result<(), SwapError> {
        let files = self.files();
        let staged = TARGETS
            .into_iter()
            .filter_map(|target| match files.join(target).symlink_metadata() {
                Ok(_) => Some(Ok(target.to_owned())),
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                Err(error) => Some(Err(error)),
            })
            .collect::<io::Result<Vec<_>>>()
            .map_err(SwapError::RolledBack)?;
        let journal = Journal {
            direction: Direction::Forward,
            staged,
        };
        // Until the journal is on disk, nothing in the home has moved and dropping `self` deletes
        // the stage; the staged files must be on disk before the journal that relies on them.
        [
            files.join("profiles"),
            files.join("overlays"),
            files,
            self.root.clone(),
        ]
        .iter()
        .try_for_each(|dir| sync_dir(dir))
        .and_then(|()| journal.write(&self.root))
        .map_err(SwapError::RolledBack)?;
        self.phase = Phase::Committed;
        match journal.carry_out(&self.home, &self.root) {
            Ok(()) => {
                close(&self.root);
                Ok(())
            }
            Err(cause) => {
                let back = Journal {
                    direction: Direction::Back,
                    ..journal
                };
                match back
                    .write(&self.root)
                    .and_then(|()| back.carry_out(&self.home, &self.root))
                {
                    Ok(()) => {
                        close(&self.root);
                        Err(SwapError::RolledBack(cause))
                    }
                    Err(_) => Err(SwapError::Stranded(cause)),
                }
            }
        }
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        match self.phase {
            Phase::Staging => {
                let _ = fs::remove_dir_all(&self.root);
            }
            Phase::Committed => {}
        }
    }
}

#[cfg(test)]
mod properties;
#[cfg(test)]
mod tests;
