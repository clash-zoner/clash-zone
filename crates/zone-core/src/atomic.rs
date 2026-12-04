use std::{
    fs::{self, File, Permissions},
    io::{self, Write as _},
    os::unix::fs::{MetadataExt as _, PermissionsExt as _},
    path::Path,
};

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
/// Writes a sibling temporary file, syncs it, then renames it over `path`; parent directories
/// are created as needed. `readers` decides who may read the result.
pub(crate) fn write_atomic_for(path: &Path, contents: &[u8], readers: Readers) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no parent"))?;
    fs::create_dir_all(parent)?;
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no file name"))?;
    let staging = parent.join(format!(".{}.tmp", name.to_string_lossy()));
    // One an interrupted write left behind. In a shared directory it may be another user's, which
    // this one may not open but, with the directory writable, may remove.
    match fs::remove_file(&staging) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let mut file = File::create(&staging)?;
    match readers {
        Readers::Owner => file.set_permissions(Permissions::from_mode(0o600))?,
        Readers::DirectoryGroup => {
            // A setgid directory hands its group down already; any other would leave the user's
            // own group on the file, which is not the one sharing the directory.
            std::os::unix::fs::fchown(&file, None, Some(fs::metadata(parent)?.gid()))?;
            file.set_permissions(Permissions::from_mode(0o640))?;
        }
    }
    file.write_all(contents)?;
    file.sync_all()?;
    fs::rename(&staging, path)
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
        // A staging file another member's interrupted write left, which this user may not open.
        let leftover = dir.path().join(".config.yaml.tmp");
        std::fs::write(&leftover, "torn").unwrap();
        std::fs::set_permissions(&leftover, std::fs::Permissions::from_mode(0o440)).unwrap();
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
                leftover.exists(),
            ),
            (
                [("shared".into(), 0o640), ("private".into(), 0o600)],
                group.as_raw(),
                false,
            )
        );
    }
}
