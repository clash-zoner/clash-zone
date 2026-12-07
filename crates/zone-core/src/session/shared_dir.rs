//! The lock the members of a shared config directory take around changing its `config.yaml`.
//!
//! Several app homes, of one user or of several in the directory's group, may hand one service
//! its config there, each behind its own instance lock. A delivery reads the file before it,
//! writes its own, waits for the service to reload and, if that fails, puts the file before it
//! back: two of them overlapping, one could reload the other's config and take it for its own, or
//! put the file before them both back over the config the other handed the service. So each
//! holds this lock from the first read to the last write, and a mode change from before it
//! switches the core to after it wrote the mode into the file.

use std::{
    fs::{File, OpenOptions, Permissions},
    io,
    os::unix::fs::{MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _},
    path::Path,
};

use nix::fcntl::{Flock, FlockArg};

/// Next to `config.yaml`; it holds nothing, only the lock.
const LOCK_FILE: &str = ".clash-zone.lock";

/// Wait until no other member of `dir` changes its config, and keep the others out until the
/// guard is dropped.
///
/// The lock file is created once, readable by the directory's group like `config.yaml`, and never
/// replaced: a lock taken on a file that was replaced would not keep anyone out. Read access is
/// all a lock needs, so a member opens the file another one created.
pub(super) async fn lock(dir: &Path) -> io::Result<Flock<File>> {
    let file = dir.join(LOCK_FILE);
    let group = std::fs::metadata(dir)?.gid();
    // `flock` blocks the thread until the other member is done, as long as a reload takes.
    tokio::task::spawn_blocking(move || {
        let opened = match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&file)
        {
            Ok(created) => {
                std::os::unix::fs::fchown(&created, None, Some(group))?;
                created.set_permissions(Permissions::from_mode(0o640))?;
                created
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => File::open(&file)?,
            Err(error) => return Err(error),
        };
        Flock::lock(opened, FlockArg::LockExclusive).map_err(|(_, errno)| io::Error::from(errno))
    })
    .await
    .map_err(io::Error::other)?
}
