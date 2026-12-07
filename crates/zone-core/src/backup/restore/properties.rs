//! Every way a restore can be cut off, explored exhaustively on a model of the file system.
//!
//! The model records which entry sits at each path a restore touches, and takes its renames from
//! the journal's own [`Journal::plan`]. From every start, a home holding any subset of [`TARGETS`]
//! and an archive holding any subset, a search runs the steps of [`Stage::commit`] and of
//! [`finish_interrupted`], and at every point also lets the process die there, or the next rename
//! or the closing sync fail. Dying and failing write nothing, so there are finitely many states and
//! the search visits every reachable one: what it checks holds for every sequence of crashes and
//! failures, however long, including crashes while a start finishes an earlier restore.
//!
//! It takes as given what the syncs in the code are there for: a rename is atomic, and a crash
//! keeps the renames made before it.

use std::collections::{BTreeMap, HashSet, VecDeque};

use super::*;

/// Where an entry came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Origin {
    Home,
    Archive,
}

/// What a rename that fails leads to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum OnFailure {
    /// [`Stage::commit`] going forward undoes the swap.
    Undo,
    /// Undoing, or finishing at startup, gives up: the journal stays for the next start.
    GiveUp,
}

/// What the process does next.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Step {
    /// [`Stage::commit`], its journal not yet written.
    Commit,
    /// [`Journal::carry_out`]: the renames left of the plan made when it started.
    Moving {
        left: Vec<(PathBuf, PathBuf)>,
        on_failure: OnFailure,
    },
    /// [`close`] removed the journal; the restore's directory goes next.
    Closing,
    /// The process is gone; the next start runs [`finish_interrupted`].
    Down,
    Finished,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct World {
    entries: BTreeMap<PathBuf, (&'static str, Origin)>,
    journal: Option<Direction>,
    step: Step,
}

/// Paths the model uses; nothing is created there.
fn places() -> (PathBuf, PathBuf) {
    let home = PathBuf::from("/zone-home");
    let root = home.join(DIR);
    (home, root)
}

fn rename(world: &mut World, from: &Path, to: &Path) -> Result<(), String> {
    match (world.entries.contains_key(to), world.entries.remove(from)) {
        (false, Some(entry)) => {
            world.entries.insert(to.to_owned(), entry);
            Ok(())
        }
        (true, _) => Err(format!("{} would replace {}", from.display(), to.display())),
        (false, None) => Err(format!("{} is not there to move", from.display())),
    }
}

/// Every world one step on from `world`, each with what happened.
fn successors(world: &World, staged: &[&str]) -> Result<Vec<(String, World)>, String> {
    let (home, root) = places();
    let plan = |direction| {
        Journal {
            direction,
            staged: staged.iter().map(|target| (*target).to_owned()).collect(),
        }
        .plan(&home, &root, |path| Ok(world.entries.contains_key(path)))
        .map_err(|error| error.to_string())
    };
    let with = |journal, step| World {
        journal,
        step,
        ..world.clone()
    };
    let crash = ("crash".to_owned(), with(world.journal, Step::Down));
    let remove_root = |label: &str| {
        let mut next = with(None, Step::Finished);
        next.entries.retain(|path, _| !path.starts_with(&root));
        (label.to_owned(), next)
    };
    let moving = |journal, on_failure| -> Result<World, String> {
        Ok(with(
            Some(journal),
            Step::Moving {
                left: plan(journal)?,
                on_failure,
            },
        ))
    };
    let fail = |on_failure| -> Result<Vec<(String, World)>, String> {
        match on_failure {
            // Writing the journal that undoes the swap can fail too, which strands it.
            OnFailure::Undo => Ok(vec![
                (
                    "undo".to_owned(),
                    moving(Direction::Back, OnFailure::GiveUp)?,
                ),
                ("strand".to_owned(), with(world.journal, Step::Down)),
            ]),
            OnFailure::GiveUp => Ok(vec![(
                "give up".to_owned(),
                with(world.journal, Step::Down),
            )]),
        }
    };
    match &world.step {
        Step::Commit => Ok(vec![
            crash,
            // Dropping a stage whose journal could not be written deletes it.
            remove_root("journal write fails"),
            (
                "write journal".to_owned(),
                moving(Direction::Forward, OnFailure::Undo)?,
            ),
        ]),
        Step::Moving { left, on_failure } => match left.split_first() {
            Some(((from, to), rest)) => {
                let mut moved = with(
                    world.journal,
                    Step::Moving {
                        left: rest.to_vec(),
                        on_failure: *on_failure,
                    },
                );
                rename(&mut moved, from, to)?;
                Ok([crash, (format!("move {}", from.display()), moved)]
                    .into_iter()
                    .chain(fail(*on_failure)?)
                    .collect())
            }
            // The renames are done; the closing sync may still fail.
            None => Ok([crash, ("close".to_owned(), with(None, Step::Closing))]
                .into_iter()
                .chain(fail(*on_failure)?)
                .collect()),
        },
        Step::Closing => Ok(vec![crash, remove_root("remove the directory")]),
        Step::Down => match world.journal {
            Some(direction) => Ok(vec![(
                "start: finish".to_owned(),
                moving(direction, OnFailure::GiveUp)?,
            )]),
            None => Ok(vec![remove_root("start: discard")]),
        },
        Step::Finished => Ok(Vec::new()),
    }
}

/// Search every world reachable from a home holding `kept` while an archive holding `staged` is
/// restored. Returns how many there are, or the first broken rule with the steps that led to it.
fn explore(kept: &[&'static str], staged: &[&'static str]) -> Result<usize, String> {
    let (home, root) = places();
    let entries = |targets: &[&'static str], dir: &Path, origin| {
        targets
            .iter()
            .map(move |target| (dir.join(target), (*target, origin)))
            .collect::<Vec<_>>()
    };
    let old = entries(kept, &home, Origin::Home)
        .into_iter()
        .collect::<BTreeMap<_, _>>();
    let new = entries(staged, &home, Origin::Archive)
        .into_iter()
        .collect::<BTreeMap<_, _>>();
    let start = World {
        entries: old
            .clone()
            .into_iter()
            .chain(entries(staged, &root.join("new"), Origin::Archive))
            .collect(),
        journal: None,
        step: Step::Commit,
    };
    let mut seen = HashSet::from([start.clone()]);
    let mut queue = VecDeque::from([(start, Vec::<String>::new())]);
    while let Some((world, trace)) = queue.pop_front() {
        let broken = |rule: String| {
            format!(
                "home {kept:?}, archive {staged:?}: {rule}\n  after {}",
                trace.join(" → ")
            )
        };
        // A restore ends with the whole old home or the whole new one, and nothing else left.
        match (&world.step, world.entries == old || world.entries == new) {
            (Step::Finished, false) => {
                return Err(broken(format!("it ended with {:?}", world.entries)));
            }
            (Step::Finished, true)
            | (Step::Commit | Step::Moving { .. } | Step::Closing | Step::Down, _) => {}
        }
        for (label, next) in successors(&world, staged).map_err(broken)? {
            if seen.insert(next.clone()) {
                let trace = trace.iter().cloned().chain([label]).collect();
                queue.push_back((next, trace));
            }
        }
    }
    Ok(seen.len())
}

#[test]
fn every_crash_and_failure_leaves_the_old_home_or_the_new_one() {
    // Every subset of the targets, for the home and for the archive: the starts are complete.
    let subsets = (0..1_u32 << TARGETS.len())
        .map(|bits| {
            TARGETS
                .into_iter()
                .enumerate()
                .filter(|(at, _)| bits & 1 << at != 0)
                .map(|(_, target)| target)
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let outcomes = subsets
        .iter()
        .flat_map(|kept| subsets.iter().map(move |staged| explore(kept, staged)))
        .collect::<Vec<_>>();
    let states: usize = outcomes.iter().flatten().sum();
    eprintln!("explored {states} states from {} starts", outcomes.len());
    assert_eq!(
        outcomes
            .iter()
            .filter_map(|outcome| outcome.as_ref().err())
            .collect::<Vec<_>>(),
        Vec::<&String>::new()
    );
}
