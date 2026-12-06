use std::{
    fs::{self, OpenOptions, Permissions},
    io::{self, Write as _},
    os::unix::fs::{MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _},
    path::Path,
};

/// How many random staging names [`write_atomic_for`] tries before giving up on collisions.
const STAGING_ATTEMPTS: usize = 16;

/// Who may read a file [`write_atomic_for`] writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Readers {
    /// Its owner only (`0600`): settings, profiles and the runtime config carry subscription
    /// tokens, proxy credentials and the controller secret.
    Owner,
    /// Its owner and the group of the directory it is in (`0640`, in that group): the config
    /// directory a service core shares with a group, where the next member to hand the core a
    /// config first reads back the one before it, to put it back if the new one fails.
    DirectoryGroup,
}

/// [`write_atomic_for`] a file only its owner may read.
pub(crate) fn write_atomic(path: &Path, contents: &[u8]) -> io::Result<()> {
    write_atomic_for(path, contents, Readers::Owner)
}

/// Replace `path` with `contents` so readers see either the old or the new file, never a torn one.
///
/// Writes a sibling temporary file, syncs it, renames it over `path` and syncs the directory, so
/// the new file survives a power loss once this returns; parent directories are created as needed. `readers` decides who may read the result.
pub(crate) fn write_atomic_for(path: &Path, contents: &[u8], readers: Readers) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no parent"))?;
    fs::create_dir_all(parent)?;
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no file name"))?;
    // Each write stages in a file of its own, created exclusively under a random name: writers
    // that share a directory without sharing a lock (two app homes handing one service the same
    // config) must never open, unlink or rename each other's staging file.
    let (staging, mut file) = (0..STAGING_ATTEMPTS)
        .map(|_| {
            let mut suffix = [0_u8; 8];
            getrandom::fill(&mut suffix).map_err(io::Error::other)?;
            let suffix: String = suffix.iter().map(|byte| format!("{byte:02x}")).collect();
            let staging = parent.join(format!(".{}.{suffix}.tmp", name.to_string_lossy()));
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&staging)
                .map(|file| (staging, file))
        })
        .find(|created| {
            created
                .as_ref()
                .err()
                .is_none_or(|error| error.kind() != io::ErrorKind::AlreadyExists)
        })
        .unwrap_or_else(|| Err(io::Error::from(io::ErrorKind::AlreadyExists)))?;
    let published = (|| {
        match readers {
            Readers::Owner => file.set_permissions(Permissions::from_mode(0o600))?,
            Readers::DirectoryGroup => {
                // A setgid directory hands its group down already; any other would leave the
                // user's own group on the file, which is not the one sharing the directory.
                std::os::unix::fs::fchown(&file, None, Some(fs::metadata(parent)?.gid()))?;
                file.set_permissions(Permissions::from_mode(0o640))?;
            }
        }
        file.write_all(contents)?;
        file.sync_all()?;
        fs::rename(&staging, path)?;
        // The rename is an entry in the directory: until the directory is synced too, a power loss
        // can bring back the old file, or none, after this returned. Callers rely on it having
        // lasted, such as the system proxy's restore file before the desktop is changed.
        fs::File::open(parent)?.sync_all()
    })();
    // A failed write must not leave its staging file behind: names are unique now, so nothing
    // else would ever reuse or replace it.
    published.inspect_err(|_| {
        let _ = fs::remove_file(&staging);
    })
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};

    use super::{Readers, write_atomic, write_atomic_for};

    #[test]
    fn replaces_contents_privately() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested/settings.toml");
        write_atomic(&path, b"old").unwrap();
        write_atomic(&path, b"new").unwrap();
        let names: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(
            (
                std::fs::read(&path).unwrap(),
                names,
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            ),
            (b"new".to_vec(), vec!["settings.toml".into()], 0o600)
        );
    }

    #[test]
    fn a_file_for_the_directory_group_is_in_that_group_and_readable_by_it() {
        let dir = tempfile::tempdir().unwrap();
        // Another group of this user's than the one its new files get, where it has one, so the
        // file has to be given the directory's group; the directory is not setgid.
        let own = nix::unistd::getegid();
        let group = nix::unistd::getgroups()
            .unwrap()
            .into_iter()
            .find(|gid| *gid != own)
            .unwrap_or(own);
        std::os::unix::fs::chown(dir.path(), None, Some(group.as_raw())).unwrap();
        let shared = dir.path().join("config.yaml");
        write_atomic_for(&shared, b"shared", Readers::DirectoryGroup).unwrap();
        let private = dir.path().join("settings.toml");
        write_atomic_for(&private, b"private", Readers::Owner).unwrap();
        let shown = |path: &std::path::Path| {
            let metadata = std::fs::metadata(path).unwrap();
            (
                std::fs::read_to_string(path).unwrap(),
                metadata.permissions().mode() & 0o777,
            )
        };
        assert_eq!(
            (
                [shown(&shared), shown(&private)],
                std::fs::metadata(&shared).unwrap().gid(),
            ),
            (
                [("shared".into(), 0o640), ("private".into(), 0o600)],
                group.as_raw(),
            )
        );
    }

    #[test]
    fn a_write_that_fails_leaves_no_staging_file() {
        let dir = tempfile::tempdir().unwrap();
        // A directory cannot be replaced by a file, so the rename, the last step, fails.
        let path = dir.path().join("config.yaml");
        std::fs::create_dir(&path).unwrap();
        let outcome = write_atomic(&path, b"contents");
        let names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(
            (outcome.is_err(), names),
            (true, vec!["config.yaml".into()])
        );
    }

    /// Two writers to one path, as two app instances with different homes are to one service
    /// config: every file a reader sees, and the last one, is one writer's whole contents.
    #[test]
    fn concurrent_writers_to_one_path_publish_one_whole_contents() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};

        const LEN: usize = 1 << 20;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.yaml");
        let torn = AtomicUsize::new(0);
        let failed = AtomicUsize::new(0);
        let done = AtomicBool::new(false);
        let barrier = std::sync::Barrier::new(2);
        let observe = |bytes: Vec<u8>| {
            let intact = bytes.len() == LEN && bytes.iter().all(|byte| *byte == bytes[0]);
            torn.fetch_add(usize::from(!intact), SeqCst);
        };
        std::thread::scope(|scope| {
            let writers: Vec<_> = (*b"ab")
                .into_iter()
                .map(|byte| {
                    let (path, barrier, failed) = (&path, &barrier, &failed);
                    scope.spawn(move || {
                        (0..200).for_each(|_| {
                            barrier.wait();
                            let outcome = write_atomic(path, &vec![byte; LEN]);
                            failed.fetch_add(usize::from(outcome.is_err()), SeqCst);
                        });
                    })
                })
                .collect();
            scope.spawn(|| {
                while !done.load(SeqCst) {
                    std::fs::read(&path).into_iter().for_each(&observe);
                }
            });
            writers
                .into_iter()
                .for_each(|writer| writer.join().unwrap());
            done.store(true, SeqCst);
        });
        observe(std::fs::read(&path).unwrap());
        assert_eq!((torn.load(SeqCst), failed.load(SeqCst)), (0, 0));
    }
}
