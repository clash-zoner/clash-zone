use std::{
    fs::{self, File},
    io::{self, Write as _},
    path::Path,
};

/// Replace `path` with `contents` so readers see either the old or the new file, never a torn one.
///
/// Writes a sibling temporary file, syncs it, then renames it over `path`; parent directories
/// are created as needed.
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
    file.write_all(contents)?;
    file.sync_all()?;
    fs::rename(&staging, path)
}

#[cfg(test)]
mod tests {
    use super::write_atomic;

    #[test]
    fn creates_parents_and_replaces_contents() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested/settings.toml");
        write_atomic(&path, b"old").unwrap();
        write_atomic(&path, b"new").unwrap();
        let names: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(
            (std::fs::read(&path).unwrap(), names),
            (b"new".to_vec(), vec!["settings.toml".into()])
        );
    }
}
