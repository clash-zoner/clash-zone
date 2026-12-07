use std::{collections::BTreeMap, os::unix::fs::PermissionsExt as _, path::PathBuf};

use super::*;

/// Relative path to contents for every file under `root`; directories map to `None`.
fn tree(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut entries = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let relative = path.strip_prefix(root).unwrap().to_path_buf();
            match path.is_dir() {
                true => {
                    entries.insert(relative, None);
                    pending.push(path);
                }
                false => {
                    entries.insert(relative, Some(fs::read(&path).unwrap()));
                }
            }
        }
    }
    entries
}

fn lay_out(root: &Path, files: &[(&str, &str)]) {
    files.iter().for_each(|(name, contents)| {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    });
}

/// The home before the restore. It has a `profiles.toml` the archive lacks, and no `overlays/`.
const OLD: [(&str, &str); 4] = [
    ("settings.toml", "old"),
    ("profiles.toml", "old index"),
    ("profiles/a.yaml", "a"),
    ("core/runtime.yaml", "not restored"),
];
/// The archive's files.
const NEW: [(&str, &str); 3] = [
    ("settings.toml", "new"),
    ("profiles/b.yaml", "b"),
    ("overlays/c.yaml", "c"),
];

/// A home laid out as [`OLD`], with [`NEW`] staged in it.
fn staged() -> (tempfile::TempDir, Stage) {
    let dir = tempfile::tempdir().unwrap();
    lay_out(dir.path(), &OLD);
    let stage = Stage::begin(dir.path()).unwrap();
    lay_out(&stage.files(), &NEW);
    (dir, stage)
}

/// The home as it should be once the restore is through: [`NEW`] plus what a restore leaves alone.
fn restored() -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let dir = tempfile::tempdir().unwrap();
    lay_out(dir.path(), &NEW);
    lay_out(dir.path(), &[("core/runtime.yaml", "not restored")]);
    tree(dir.path())
}

#[test]
fn commit_replaces_the_targets_and_leaves_the_rest() {
    let (dir, stage) = staged();
    stage.commit().unwrap();
    assert_eq!(tree(dir.path()), restored());
}

#[test]
fn a_move_that_fails_part_way_is_undone() {
    let (dir, stage) = staged();
    let before = {
        let original = tempfile::tempdir().unwrap();
        lay_out(original.path(), &OLD);
        tree(original.path())
    };
    // Moving a directory to another parent needs write access to it, for its `..`: parking
    // `profiles` fails after `settings.toml` was swapped and `profiles.toml` parked.
    let profiles = dir.path().join("profiles");
    fs::set_permissions(&profiles, fs::Permissions::from_mode(0o500)).unwrap();
    let outcome = stage.commit();
    fs::set_permissions(&profiles, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(
        matches!(outcome, Err(SwapError::RolledBack(_))),
        "{outcome:?}"
    );
    assert_eq!(tree(dir.path()), before);
}

/// Stop a restore after its first `forward` moves, and if `back` is given, after that many moves
/// of undoing it; then check that finishing it, twice, leaves the home whole.
fn interrupt(forward: usize, back: Option<usize>) -> (usize, BTreeMap<PathBuf, Option<Vec<u8>>>) {
    let (dir, stage) = staged();
    let (home, root) = (dir.path(), stage.root.clone());
    let journal = Journal {
        direction: Direction::Forward,
        staged: vec!["settings.toml".into(), "profiles".into(), "overlays".into()],
    };
    journal.write(&root).unwrap();
    let forward_moves = journal.moves(home, &root).unwrap();
    forward_moves[..forward]
        .iter()
        .for_each(|(from, to)| fs::rename(from, to).unwrap());
    let total = match back {
        None => forward_moves.len(),
        Some(back) => {
            let undo = Journal {
                direction: Direction::Back,
                ..journal
            };
            undo.write(&root).unwrap();
            let back_moves = undo.moves(home, &root).unwrap();
            back_moves[..back.min(back_moves.len())]
                .iter()
                .for_each(|(from, to)| fs::rename(from, to).unwrap());
            back_moves.len()
        }
    };
    // The process died here; `stage` must not clean up after itself.
    std::mem::forget(stage);
    let paths = AppPaths::at(home);
    finish_interrupted(&paths).unwrap();
    let once = tree(home);
    finish_interrupted(&paths).unwrap();
    assert_eq!(tree(home), once, "finishing again changed the home");
    (total, once)
}

#[test]
fn a_restore_cut_off_after_its_journal_is_finished_from_every_point() {
    let (moves, _) = interrupt(0, None);
    let outcomes = (0..=moves)
        .map(|forward| interrupt(forward, None).1)
        .collect::<Vec<_>>();
    assert_eq!((moves, outcomes), (6, vec![restored(); 7]));
}

#[test]
fn a_restore_cut_off_while_it_was_undone_is_undone_from_every_point() {
    let original = {
        let dir = tempfile::tempdir().unwrap();
        lay_out(dir.path(), &OLD);
        tree(dir.path())
    };
    let outcomes = (0..=6)
        .flat_map(|forward| {
            let (moves, _) = interrupt(forward, Some(0));
            (0..=moves).map(move |back| (forward, back))
        })
        .map(|(forward, back)| ((forward, back), interrupt(forward, Some(back)).1))
        .collect::<Vec<_>>();
    assert_eq!(
        outcomes.clone(),
        outcomes
            .iter()
            .map(|(point, _)| (*point, original.clone()))
            .collect::<Vec<_>>()
    );
}

#[test]
fn staged_files_without_a_journal_are_discarded() {
    let (dir, stage) = staged();
    let before = tree(dir.path());
    std::mem::forget(stage);
    finish_interrupted(&AppPaths::at(dir.path())).unwrap();
    let mut expected = before;
    expected.retain(|path, _| !path.starts_with(DIR));
    assert_eq!(tree(dir.path()), expected);
}

#[test]
fn a_new_restore_first_finishes_the_one_before() {
    let (dir, stage) = staged();
    Journal {
        direction: Direction::Forward,
        staged: vec!["settings.toml".into(), "profiles".into(), "overlays".into()],
    }
    .write(&stage.root)
    .unwrap();
    std::mem::forget(stage);
    let next = Stage::begin(dir.path()).unwrap();
    let mut expected = restored();
    expected.extend([
        (PathBuf::from(DIR), None),
        (PathBuf::from(DIR).join("new"), None),
        (PathBuf::from(DIR).join("new/profiles"), None),
        (PathBuf::from(DIR).join("new/overlays"), None),
        (PathBuf::from(DIR).join("old"), None),
    ]);
    assert_eq!(tree(dir.path()), expected);
    drop(next);
    assert_eq!(tree(dir.path()), restored());
}
