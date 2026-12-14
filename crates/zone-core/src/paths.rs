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

/// The managed core's controller socket, in the core home.
const CONTROLLER_SOCKET: &str = "mihomo.sock";
/// The socket a second launch hands its arguments over, in the home.
const INSTANCE_SOCKET: &str = "instance.sock";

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

    /// The daily traffic totals, one file a day.
    pub fn stats_dir(&self) -> PathBuf {
        self.home.join("stats")
    }

    /// mihomo's `-d` home in managed mode: geo databases, provider caches, `runtime.yaml`.
    pub fn core_home(&self) -> PathBuf {
        self.home.join("core")
    }

    pub fn runtime_config(&self) -> PathBuf {
        self.core_home().join("runtime.yaml")
    }

    /// The mihomo the app downloaded when the user asked it to, which runs only once chosen as
    /// `core.source`'s binary.
    pub fn downloaded_core(&self) -> PathBuf {
        self.home.join("bin").join("mihomo")
    }

    /// The managed core's controller socket.
    pub fn controller_socket(&self) -> PathBuf {
        self.socket_among(&socket_bases(), &self.core_home(), CONTROLLER_SOCKET)
    }

    /// The socket a second launch uses to hand its arguments to the running instance.
    pub fn instance_socket(&self) -> PathBuf {
        self.socket_among(&socket_bases(), &self.home, INSTANCE_SOCKET)
    }

    /// Create the home, the core home and the directory of sockets that moved out of the home,
    /// readable by this user only, and make them so if they already exist.
    ///
    /// mihomo makes its controller socket world-writable, so the directory around it is the only
    /// thing that keeps other users from controlling the core; the home also holds subscription
    /// tokens and credentials. Missing parents are created owner-only too, as the XDG base
    /// directory spec asks. Existing directories are fixed because earlier versions created them
    /// with the umask's mode.
    ///
    /// Every caller that binds or reaches a socket runs this first, so it is where a home whose
    /// sockets fit nowhere fails, with the reason ([`AppPaths::short_socket_dir`]).
    pub fn create_private_dirs(&self) -> io::Result<()> {
        self.create_private_dirs_among(&socket_bases())
    }

    /// [`AppPaths::create_private_dirs`], with the sockets moving to `bases` when too long.
    fn create_private_dirs_among(&self, bases: &[PathBuf]) -> io::Result<()> {
        [self.home.clone(), self.core_home()]
            .iter()
            .try_for_each(|dir| private_dir(dir))?;
        match [
            self.core_home().join(CONTROLLER_SOCKET),
            self.home.join(INSTANCE_SOCKET),
        ]
        .iter()
        .all(|socket| fits(socket))
        {
            true => Ok(()),
            false => {
                let short = self.short_socket_dir(bases)?;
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
        }
    }

    /// `dir/name`, or the same name in [`AppPaths::short_socket_dir`] among `bases` when that
    /// path is too long for a unix socket.
    ///
    /// When no base gives the sockets a short enough path either, this stays `dir/name`, which
    /// [`AppPaths::create_private_dirs`] refuses with the reason before anything binds it.
    fn socket_among(&self, bases: &[PathBuf], dir: &Path, name: &str) -> PathBuf {
        let preferred = dir.join(name);
        match (fits(&preferred), self.short_socket_dir(bases)) {
            (true, _) | (false, Err(_)) => preferred,
            (false, Ok(short)) => short.join(name),
        }
    }

    /// This home's directory for sockets whose path in the home is too long:
    /// `clash-zone-<hash of the home>` in the first of `bases` where every socket's path fits.
    /// [`AppPaths::create_private_dirs`] creates it.
    fn short_socket_dir(&self, bases: &[PathBuf]) -> io::Result<PathBuf> {
        let mut hasher = DefaultHasher::new();
        self.home.hash(&mut hasher);
        let own = format!("clash-zone-{:x}", hasher.finish());
        bases
            .iter()
            .map(|base| base.join(&own))
            .find(|dir| {
                [CONTROLLER_SOCKET, INSTANCE_SOCKET]
                    .iter()
                    .all(|name| fits(&dir.join(name)))
            })
            .ok_or_else(|| {
                let tried = bases
                    .iter()
                    .map(|base| base.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ");
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "the app's sockets need a path shorter than {MAX_SOCKET_PATH} bytes, the \
                         most a unix socket takes, and neither {} nor any of {tried} gives one",
                        self.home.display()
                    ),
                )
            })
    }
}

/// The directories, in order, a socket moves to when its path in the home is too long: the
/// per-user runtime dir, the temp dir, and `/tmp`, which stays short wherever `TMPDIR` points.
fn socket_bases() -> Vec<PathBuf> {
    dirs::runtime_dir()
        .into_iter()
        .chain([std::env::temp_dir(), PathBuf::from("/tmp")])
        .collect()
}

/// Whether `socket` is short enough for a unix socket's path.
fn fits(socket: &Path) -> bool {
    socket.as_os_str().len() < MAX_SOCKET_PATH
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

    use super::{AppPaths, CONTROLLER_SOCKET, INSTANCE_SOCKET};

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
    fn puts_the_sockets_of_a_long_home_in_a_private_directory_of_the_first_base_they_fit_in() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::at(dir.path().join("x".repeat(120)));
        // A long runtime dir and a long temp dir, then a short one.
        let bases =
            ["r".repeat(100), "t".repeat(100), "s".to_owned()].map(|base| dir.path().join(base));
        paths.create_private_dirs_among(&bases).unwrap();
        let sockets = [
            paths.socket_among(&bases, &paths.core_home(), CONTROLLER_SOCKET),
            paths.socket_among(&bases, paths.home(), INSTANCE_SOCKET),
        ];
        let short = sockets[0].parent().unwrap().to_owned();
        assert_eq!(
            (short.parent(), sockets.clone(), mode(&short)),
            (
                Some(bases[2].as_path()),
                [short.join("mihomo.sock"), short.join("instance.sock")],
                0o700
            )
        );
    }

    #[test]
    fn a_long_home_fails_with_the_reason_when_no_base_gives_its_sockets_a_short_path() {
        let dir = tempfile::tempdir().unwrap();
        let bases = ["r".repeat(100), "t".repeat(100)].map(|base| dir.path().join(base));
        let (short_home, long_home) = (
            AppPaths::at(dir.path().join("home")),
            AppPaths::at(dir.path().join("x".repeat(120))),
        );
        let outcomes = [short_home, long_home].map(|paths| {
            paths
                .create_private_dirs_among(&bases)
                .map_err(|error| error.kind())
        });
        assert_eq!(outcomes, [Ok(()), Err(io::ErrorKind::InvalidInput)]);
    }

    #[test]
    fn refuses_a_socket_directory_planted_as_a_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::at(dir.path().join("y".repeat(120)));
        let bases = [dir.path().join("s")];
        fs::create_dir(&bases[0]).unwrap();
        let short = paths
            .socket_among(&bases, &paths.core_home(), CONTROLLER_SOCKET)
            .parent()
            .unwrap()
            .to_owned();
        std::os::unix::fs::symlink(dir.path(), &short).unwrap();
        let outcome = paths
            .create_private_dirs_among(&bases)
            .map_err(|error| error.kind());
        assert_eq!(outcome, Err(io::ErrorKind::PermissionDenied));
    }
}
