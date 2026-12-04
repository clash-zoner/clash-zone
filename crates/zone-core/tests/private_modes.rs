//! The modes of the app's home and the files it writes there, under every umask a user can work
//! with. The umask belongs to the whole process, so this sweep is the only test in its binary.
#![allow(clippy::unwrap_used)]

use std::{fs, os::unix::fs::PermissionsExt as _, path::Path};

use nix::sys::stat::{Mode, umask};
use zone_core::{AppPaths, Settings, write_runtime_config};

fn mode(path: &Path) -> String {
    format!(
        "{:o}",
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    )
}

#[test]
fn the_home_and_the_files_written_in_it_are_private_under_every_umask() {
    let dir = tempfile::tempdir().unwrap();
    // Every umask that leaves the owner's own bits, 0o000 to 0o077: the domain is complete, since
    // under one that takes them the user could not use their own files at all.
    let umasks = 0..=0o077_u32;
    let original = umask(Mode::from_bits_truncate(0o022));
    let modes = umasks
        .clone()
        .map(|bits| {
            umask(Mode::from_bits_truncate(bits));
            // A home that an earlier version made with the umask's modes, and a new one whose
            // parent does not exist yet.
            let existing = AppPaths::at(dir.path().join(format!("existing-{bits:o}")));
            fs::create_dir_all(existing.core_home()).unwrap();
            fs::write(existing.runtime_config(), "mixed-port: 1\n").unwrap();
            fs::write(existing.settings_file(), "").unwrap();
            let parent = dir.path().join(format!("parent-{bits:o}"));
            let fresh = AppPaths::at(parent.join("home"));
            let written = [&existing, &fresh].map(|paths| {
                paths.create_private_dirs().unwrap();
                write_runtime_config(paths, "mixed-port: 2\n").unwrap();
                Settings::default().save(&paths.settings_file()).unwrap();
                [
                    paths.home().to_owned(),
                    paths.core_home(),
                    paths.runtime_config(),
                    paths.settings_file(),
                ]
                .map(|path| mode(&path))
            });
            (format!("umask {bits:03o}"), written, mode(&parent))
        })
        .collect::<Vec<_>>();
    umask(original);
    // Home and core home, runtime config and settings: of the existing home, then of the new one.
    let private = ["700", "700", "600", "600"].map(String::from);
    assert_eq!(
        modes,
        umasks
            .map(|bits| (
                format!("umask {bits:03o}"),
                [private.clone(), private.clone()],
                "700".to_owned()
            ))
            .collect::<Vec<_>>()
    );
}
