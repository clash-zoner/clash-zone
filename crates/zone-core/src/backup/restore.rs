use std::{fs, io, path::Path};

/// The entries of the app's home that a backup replaces. Everything else under the home, such as
/// the core's own files, is left alone.
pub(super) const TARGETS: [&str; 4] = ["settings.toml", "profiles.toml", "profiles", "overlays"];

/// How a failed [`swap`] left the home.
#[derive(Debug)]
pub(super) enum SwapError {
    /// The swap failed and every move was undone: the home is as it was before.
    RolledBack(io::Error),
    /// The swap failed and undoing it failed too: what it displaced is still parked in `old`.
    Stranded(io::Error),
}

/// Swap the staged entries in `new` into `home`, parking the entries they replace in `old`.
///
/// It first parks every existing target, then moves the staged ones in; both are renames within one
/// filesystem. On a failure the moves already made are undone in reverse order.
pub(super) fn swap(home: &Path, new: &Path, old: &Path) -> Result<(), SwapError> {
    let (mut parked, mut placed) = (Vec::new(), Vec::new());
    let moved = relocate(home, old, &mut parked).and_then(|()| relocate(new, home, &mut placed));
    match moved {
        Ok(()) => Ok(()),
        Err(cause) => match undo(&placed, home, new).and(undo(&parked, old, home)) {
            Ok(()) => Err(SwapError::RolledBack(cause)),
            Err(_) => Err(SwapError::Stranded(cause)),
        },
    }
}

/// Move each target that exists in `from` into `to`, noting in `moved` the ones that made it.
fn relocate(from: &Path, to: &Path, moved: &mut Vec<&'static str>) -> io::Result<()> {
    TARGETS
        .iter()
        .copied()
        .try_for_each(|name| match from.join(name).symlink_metadata() {
            Ok(_) => fs::rename(from.join(name), to.join(name)).map(|()| moved.push(name)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        })
}

/// Move `names` back from `from` to `to`, newest first. It tries every one and reports the first
/// failure.
fn undo(names: &[&str], from: &Path, to: &Path) -> io::Result<()> {
    names
        .iter()
        .rev()
        .map(|name| fs::rename(from.join(name), to.join(name)))
        .collect::<Vec<_>>()
        .into_iter()
        .collect()
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeMap, path::PathBuf};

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

    #[test]
    fn replaces_targets_and_leaves_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let (home, new, old) = (
            dir.path().join("home"),
            dir.path().join("new"),
            dir.path().join("old"),
        );
        fs::create_dir(&old).unwrap();
        lay_out(
            &home,
            &[
                ("settings.toml", "old"),
                ("profiles.toml", "old index"),
                ("profiles/stale.yaml", "stale"),
                ("core/runtime.yaml", "keep"),
            ],
        );
        lay_out(
            &new,
            &[("settings.toml", "new"), ("profiles/fresh.yaml", "fresh")],
        );
        swap(&home, &new, &old).unwrap();
        assert_eq!(
            (tree(&home), tree(&old)),
            (
                tree_of(&[
                    ("settings.toml", Some("new")),
                    ("profiles", None),
                    ("profiles/fresh.yaml", Some("fresh")),
                    ("core", None),
                    ("core/runtime.yaml", Some("keep")),
                ]),
                tree_of(&[
                    ("profiles.toml", Some("old index")),
                    ("profiles", None),
                    ("profiles/stale.yaml", Some("stale")),
                    ("settings.toml", Some("old")),
                ]),
            )
        );
    }

    fn tree_of(entries: &[(&str, Option<&str>)]) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
        entries
            .iter()
            .map(|(name, contents)| {
                (
                    PathBuf::from(name),
                    contents.map(|contents| contents.as_bytes().to_vec()),
                )
            })
            .collect()
    }

    #[test]
    fn failure_part_way_restores_the_home() {
        let dir = tempfile::tempdir().unwrap();
        let (home, new, old) = (
            dir.path().join("home"),
            dir.path().join("new"),
            dir.path().join("old"),
        );
        fs::create_dir(&old).unwrap();
        lay_out(
            &home,
            &[
                ("settings.toml", "old"),
                ("profiles/a.yaml", "a"),
                ("overlays/b.yaml", "b"),
            ],
        );
        lay_out(&new, &[("settings.toml", "new"), ("overlays/c.yaml", "c")]);
        // A directory cannot be renamed onto a non-empty one, so parking `overlays`, the last
        // target, fails after `settings.toml` and `profiles` were already parked.
        lay_out(&old, &[("overlays/blocker.yaml", "x")]);
        let before = tree(&home);
        let outcome = swap(&home, &new, &old);
        assert!(
            matches!(outcome, Err(SwapError::RolledBack(_))),
            "{outcome:?}"
        );
        assert_eq!(tree(&home), before);
    }
}
