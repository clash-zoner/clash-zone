use std::{
    hash::{DefaultHasher, Hash, Hasher},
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

    const fn app_id(self) -> &'static str {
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

    /// `dir/name`, or a per-user runtime dir when that path is too long for a unix socket.
    fn socket(&self, dir: &Path, name: &str) -> PathBuf {
        let preferred = dir.join(name);
        match preferred.as_os_str().len() < MAX_SOCKET_PATH {
            true => preferred,
            false => {
                let mut hasher = DefaultHasher::new();
                self.home.hash(&mut hasher);
                let short = format!("clash-zone-{:x}-{name}", hasher.finish());
                dirs::runtime_dir()
                    .unwrap_or_else(std::env::temp_dir)
                    .join(short)
            }
        }
    }
}
