use std::{
    fs::{self, DirBuilder, Permissions},
    hash::{DefaultHasher, Hash, Hasher},
    io,
    os::unix::fs::{DirBuilderExt as _, MetadataExt as _, PermissionsExt as _},
    path::{Path, PathBuf},
};

/// Reverse-DNS application id; also the name of the data directory.
pub const APP_ID: &str = "io.github.clash_zoner.ClashZone";

/// Longest unix socket path the platform accepts, including the terminating NUL.
#[cfg(target_os = "macos")]
const MAX_SOCKET_PATH: usize = 104;
#[cfg(not(target_os = "macos"))]
const MAX_SOCKET_PATH: usize = 108;

/// Which data directory a build uses: debug builds never share state with a release install.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildFlavor {
    Release,
    Debug,
}

impl BuildFlavor {
    pub const fn current() -> Self {
        match cfg!(debug_assertions) {
            true => Self::Debug,
            false => Self::Release,
        }
    }

    /// The app id a build of this flavor goes by: its data directory's name, and the name of its
    /// start-at-login entry.
    pub const fn app_id(self) -> &'static str {
        match self {
            Self::Release => APP_ID,
            Self::Debug => "io.github.clash_zoner.ClashZone.dev",
        }
    }
}

/// Every file and directory the app owns, derived from one home directory.
///
/// Tests point this at a temporary directory with [`AppPaths::at`]; the app uses
/// [`AppPaths::for_user`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    home: PathBuf,
}

impl AppPaths {
    pub fn at(home: impl Into<PathBuf>) -> Self {
        Self { home: home.into() }
    }

    /// `<data dir>/<app id>`, such as `~/.local/share/io.github.clash_zoner.ClashZone` on Linux.
    pub fn for_user(flavor: BuildFlavor) -> Option<Self> {
        dirs::data_dir().map(|data| Self::at(data.join(flavor.app_id())))
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    pub fn settings_file(&self) -> PathBuf {
        self.home.join("settings.toml")
    }

    pub fn profiles_index(&self) -> PathBuf {
        self.home.join("profiles.toml")
    }

    pub fn profiles_dir(&self) -> PathBuf {
        self.home.join("profiles")
    }

    pub fn overlays_dir(&self) -> PathBuf {
        self.home.join("overlays")
    }

    pub fn backups_dir(&self) -> PathBuf {
        self.home.join("backups")
    }

    pub fn sysproxy_restore_file(&self) -> PathBuf {
        self.home.join("sysproxy-restore.json")
    }

    pub fn unlock_cache(&self) -> PathBuf {
        self.home.join("unlock.json")
    }

    pub fn lock_file(&self) -> PathBuf {
        self.home.join("clash-zone.lock")
    }

    /// mihomo's `-d` home in managed mode: geo databases, provider caches, `runtime.yaml`.
    pub fn core_home(&self) -> PathBuf {
        self.home.join("core")
    }

    pub fn runtime_config(&self) -> PathBuf {
        self.core_home().join("runtime.yaml")
    }

    /// The managed core's controller socket.
    pub fn controller_socket(&self) -> PathBuf {
        self.socket(&self.core_home(), "mihomo.sock")
    }

    /// The socket a second launch uses to hand its arguments to the running instance.
    pub fn instance_socket(&self) -> PathBuf {
        self.socket(&self.home, "instance.sock")
    }

    /// Create the home, the core home and the directory of sockets that moved out of the home,
    /// readable by this user only, and make them so if they already exist.
    ///
    /// mihomo makes its controller socket world-writable, so the directory around it is the only
    /// thing that keeps other users from controlling the core; the home also holds subscription
    /// tokens and credentials. Missing parents are created owner-only too, as the XDG base
    /// directory spec asks. Existing directories are fixed because earlier versions created them
    /// with the umask's mode.
    pub fn create_private_dirs(&self) -> io::Result<()> {
        [self.home.clone(), self.core_home()]
            .iter()
            .try_for_each(|dir| private_dir(dir))?;
        let short = self.short_socket_dir();
        match [self.controller_socket(), self.instance_socket()]
            .iter()
            .any(|socket| socket.starts_with(&short))
        {
            true => {
                DirBuilder::new()
                    .recursive(true)
                    .mode(0o700)
                    .create(&short)?;
                // A shared temp directory lets anyone create this name first, as a symlink or as
                // their own directory; use it, and change its mode, only if it is this user's
                // own directory.
                let metadata = fs::symlink_metadata(&short)?;
                match (
                    metadata.file_type().is_dir(),
                    metadata.uid() == nix::unistd::geteuid().as_raw(),
                ) {
                    (true, true) => fs::set_permissions(&short, Permissions::from_mode(0o700)),
                    (true, false) | (false, _) => Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        format!(
                            "{} is not a directory of this user; remove it and start again",
                            short.display()
                        ),
                    )),
                }
            }
            false => Ok(()),
        }
    }

    /// `dir/name`, or the same name in [`AppPaths::short_socket_dir`] when that path is too long
    /// for a unix socket.
    fn socket(&self, dir: &Path, name: &str) -> PathBuf {
        let preferred = dir.join(name);
        match preferred.as_os_str().len() < MAX_SOCKET_PATH {
            true => preferred,
            false => self.short_socket_dir().join(name),
        }
    }

    /// A directory for this home's sockets in the per-user runtime dir, or in the temp dir when
    /// there is none; [`AppPaths::create_private_dirs`] creates it.
    fn short_socket_dir(&self) -> PathBuf {
        let mut hasher = DefaultHasher::new();
        self.home.hash(&mut hasher);
        dirs::runtime_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join(format!("clash-zone-{:x}", hasher.finish()))
    }
}

/// Create `dir` and its missing parents with mode 0700, and set an existing `dir` to 0700.
fn private_dir(dir: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    fs::set_permissions(dir, Permissions::from_mode(0o700))
}

#[cfg(test)]
mod tests {
    use std::{fs, io, os::unix::fs::PermissionsExt as _, path::Path};

    use nix::sys::stat::{Mode, umask};

    use super::AppPaths;

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn makes_new_and_existing_homes_private_under_the_usual_umask() {
        // The umask is per process; 022 is the usual default, so other tests see no change.
        umask(Mode::from_bits_truncate(0o022));
        let dir = tempfile::tempdir().unwrap();
        let fresh = AppPaths::at(dir.path().join("nested/home"));
        let existing = AppPaths::at(dir.path().join("existing"));
        fs::create_dir_all(existing.core_home()).unwrap();
        fresh.create_private_dirs().unwrap();
        existing.create_private_dirs().unwrap();
        assert_eq!(
            [
                dir.path().join("nested"),
                fresh.home().to_owned(),
                fresh.core_home(),
                existing.home().to_owned(),
                existing.core_home(),
            ]
            .map(|dir| mode(&dir)),
            [0o700; 5]
        );
    }

    #[test]
    fn puts_the_sockets_of_a_long_home_in_a_private_directory() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::at(dir.path().join("x".repeat(120)));
        paths.create_private_dirs().unwrap();
        let short = paths.controller_socket().parent().unwrap().to_owned();
        let found = (
            paths.instance_socket().parent() == Some(short.as_path()),
            short.starts_with(paths.home()),
            mode(&short),
        );
        fs::remove_dir(&short).unwrap();
        assert_eq!(found, (true, false, 0o700));
    }

    #[test]
    fn refuses_a_socket_directory_planted_as_a_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::at(dir.path().join("y".repeat(120)));
        let short = paths.controller_socket().parent().unwrap().to_owned();
        std::os::unix::fs::symlink(dir.path(), &short).unwrap();
        let outcome = paths.create_private_dirs().map_err(|error| error.kind());
        fs::remove_file(&short).unwrap();
        assert_eq!(outcome, Err(io::ErrorKind::PermissionDenied));
    }
}
