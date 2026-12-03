//! Start-at-login entries (XDG autostart on Linux, a LaunchAgent on macOS).
//!
//! An [`Autostart`] manages one entry file: an XDG autostart `.desktop` file at
//! `<config dir>/autostart/<APP_ID>.desktop`, or a LaunchAgent plist at
//! `~/Library/LaunchAgents/<APP_ID>.plist`. Both renderers compile everywhere, so both formats are
//! tested on any host; [`Autostart::native`] picks the one for the platform. A LaunchAgent is not
//! loaded by this module: it takes effect at the next login.

mod launchd;
mod xdg;

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use crate::{atomic::write_atomic, paths::APP_ID};

/// The name desktops show for the entry.
const APP_NAME: &str = "Clash Zone";

/// What to run at login: the executable and the arguments it is started with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    pub executable: PathBuf,
    pub args: Vec<String>,
}

impl Launch {
    /// The executable followed by its arguments, as text.
    fn argv(&self) -> Result<Vec<&str>, AutostartError> {
        std::iter::once(self.executable.to_str())
            .chain(self.args.iter().map(|arg| Some(arg.as_str())))
            .map(|part| {
                part.ok_or_else(|| {
                    AutostartError::Unrepresentable(self.executable.display().to_string())
                })
            })
            .collect()
    }
}

/// The directory an entry is placed under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutostartRoot {
    /// The user's real directory: the config directory for XDG autostart (`~/.config`), the home
    /// directory for a LaunchAgent. The app uses this; tests never do.
    User,
    /// A directory standing in for the one above, with the same layout beneath it.
    At(PathBuf),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    Xdg,
    LaunchAgent,
}

/// One start-at-login entry file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Autostart {
    entry: PathBuf,
    format: Format,
}

/// What can go wrong managing a start-at-login entry.
#[derive(Debug, thiserror::Error)]
pub enum AutostartError {
    #[error("cannot find the user's {0} directory")]
    NoUserDirectory(&'static str),
    #[error("cannot {action} {path}: {source}")]
    Io {
        action: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{path} is not an autostart entry this app can read")]
    Malformed { path: PathBuf },
    #[error("cannot write {0:?} into an autostart entry")]
    Unrepresentable(String),
}

/// Maps an I/O error to [`AutostartError::Io`] for `action` on `path`.
fn io_error<'a>(
    action: &'static str,
    path: &'a Path,
) -> impl FnOnce(io::Error) -> AutostartError + 'a {
    move |source| AutostartError::Io {
        action,
        path: path.to_owned(),
        source,
    }
}

impl Autostart {
    /// The entry for the platform the app runs on: a LaunchAgent on macOS, XDG autostart elsewhere.
    pub fn native(root: AutostartRoot) -> Result<Self, AutostartError> {
        match cfg!(target_os = "macos") {
            true => Self::launch_agent(root),
            false => Self::xdg(root),
        }
    }

    /// An XDG autostart `.desktop` entry, `<config dir>/autostart/<APP_ID>.desktop`.
    pub fn xdg(root: AutostartRoot) -> Result<Self, AutostartError> {
        let config_dir = match root {
            AutostartRoot::User => {
                dirs::config_dir().ok_or(AutostartError::NoUserDirectory("config"))?
            }
            AutostartRoot::At(dir) => dir,
        };
        Ok(Self {
            entry: config_dir
                .join("autostart")
                .join(format!("{APP_ID}.desktop")),
            format: Format::Xdg,
        })
    }

    /// A LaunchAgent plist, `<home>/Library/LaunchAgents/<APP_ID>.plist`.
    pub fn launch_agent(root: AutostartRoot) -> Result<Self, AutostartError> {
        let home = match root {
            AutostartRoot::User => {
                dirs::home_dir().ok_or(AutostartError::NoUserDirectory("home"))?
            }
            AutostartRoot::At(dir) => dir,
        };
        Ok(Self {
            entry: home
                .join("Library/LaunchAgents")
                .join(format!("{APP_ID}.plist")),
            format: Format::LaunchAgent,
        })
    }

    /// Where the entry file is, whether or not it exists.
    pub fn entry_path(&self) -> &Path {
        &self.entry
    }

    /// Writes the entry, replacing any existing one, so the app starts at login with `launch`.
    /// Enabling again after an update rewrites a path that went stale.
    pub fn enable(&self, launch: &Launch) -> Result<(), AutostartError> {
        let contents = match self.format {
            Format::Xdg => xdg::render(launch)?,
            Format::LaunchAgent => launchd::render(launch)?,
        };
        write_atomic(&self.entry, contents.as_bytes()).map_err(io_error("write", &self.entry))
    }

    /// Deletes the entry; it is not an error for there to be none.
    pub fn disable(&self) -> Result<(), AutostartError> {
        match fs::remove_file(&self.entry) {
            Ok(()) => Ok(()),
            Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(source) => Err(io_error("remove", &self.entry)(source)),
        }
    }

    /// What the entry starts at login, or `None` when there is no entry or the desktop has it
    /// switched off. A path that no longer matches the running executable shows up here.
    pub fn query(&self) -> Result<Option<Launch>, AutostartError> {
        let contents = match fs::read_to_string(&self.entry) {
            Ok(contents) => contents,
            Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(source) => return Err(io_error("read", &self.entry)(source)),
        };
        match self.format {
            Format::Xdg => xdg::parse(&self.entry, &contents),
            Format::LaunchAgent => launchd::parse(&self.entry, &contents).map(Some),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn launch() -> Launch {
        Launch {
            executable: PathBuf::from("/opt/clash zone/bin/clash-zone"),
            args: vec!["--minimized".to_owned(), "--profile=a b".to_owned()],
        }
    }

    fn autostart(
        format: fn(AutostartRoot) -> Result<Autostart, AutostartError>,
    ) -> (tempfile::TempDir, Autostart) {
        let dir = tempfile::tempdir().unwrap();
        let autostart = format(AutostartRoot::At(dir.path().to_owned())).unwrap();
        (dir, autostart)
    }

    #[test]
    fn entries_live_where_each_platform_looks_for_them() {
        let dir = tempfile::tempdir().unwrap();
        let root = || AutostartRoot::At(dir.path().to_owned());
        assert_eq!(
            (
                Autostart::xdg(root()).unwrap().entry_path().to_owned(),
                Autostart::launch_agent(root())
                    .unwrap()
                    .entry_path()
                    .to_owned(),
            ),
            (
                dir.path()
                    .join("autostart/io.github.clash_zoner.ClashZone.desktop"),
                dir.path()
                    .join("Library/LaunchAgents/io.github.clash_zoner.ClashZone.plist"),
            )
        );
    }

    #[test]
    fn both_formats_enable_query_and_disable() {
        for format in [Autostart::xdg, Autostart::launch_agent] {
            let (_dir, autostart) = autostart(format);
            let before = autostart.query().unwrap();
            autostart.enable(&launch()).unwrap();
            let enabled = autostart.query().unwrap();
            autostart.disable().unwrap();
            autostart.disable().unwrap();
            let after = autostart.query().unwrap();
            assert_eq!(
                (before, enabled, after, autostart.entry_path().exists()),
                (None, Some(launch()), None, false)
            );
        }
    }

    #[test]
    fn enabling_again_replaces_a_stale_executable_path() {
        for format in [Autostart::xdg, Autostart::launch_agent] {
            let (_dir, autostart) = autostart(format);
            let updated = Launch {
                executable: PathBuf::from("/nix/store/new/bin/clash-zone"),
                args: vec![],
            };
            autostart.enable(&launch()).unwrap();
            autostart.enable(&updated).unwrap();
            assert_eq!(autostart.query().unwrap(), Some(updated));
        }
    }

    #[test]
    fn a_non_utf8_executable_is_rejected() {
        use std::{ffi::OsString, os::unix::ffi::OsStringExt as _};
        let (_dir, autostart) = autostart(Autostart::xdg);
        let launch = Launch {
            executable: PathBuf::from(OsString::from_vec(vec![b'/', 0xff])),
            args: vec![],
        };
        let error = autostart.enable(&launch).unwrap_err();
        assert!(matches!(error, AutostartError::Unrepresentable(_)));
    }
}
