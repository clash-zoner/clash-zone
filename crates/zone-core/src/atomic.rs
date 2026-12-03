use std::{
    fs::{self, File, Permissions},
    io::{self, Write as _},
    os::unix::fs::PermissionsExt as _,
    path::Path,
};

/// Replace `path` with `contents` so readers see either the old or the new file, never a torn one.
///
/// Writes a sibling temporary file, syncs it, then renames it over `path`; parent directories
/// are created as needed. The file is readable by its owner only: settings, profiles and the
/// runtime config carry subscription tokens, proxy credentials and the controller secret.
pub(crate) fn write_atomic(path: &Path, contents: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no parent"))?;
    fs::create_dir_all(parent)?;
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no file name"))?;
    let staging = parent.join(format!(".{}.tmp", name.to_string_lossy()));
    let mut file = File::create(&staging)?;
    file.set_permissions(Permissions::from_mode(0o600))?;
    file.write_all(contents)?;
    file.sync_all()?;
    fs::rename(&staging, path)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::write_atomic;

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
}
