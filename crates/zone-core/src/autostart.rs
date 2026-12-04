//! Start-at-login entries (XDG autostart on Linux, a LaunchAgent on macOS).
//!
//! An [`Autostart`] manages one entry file: an XDG autostart `.desktop` file at
//! `<config dir>/autostart/<app id>.desktop`, or a LaunchAgent plist at
//! `~/Library/LaunchAgents/<app id>.plist`, where the app id is the build flavor's
//! ([`BuildFlavor::app_id`]), so a debug build never replaces or removes the installed app's
//! entry. Both renderers compile everywhere, so both formats are tested on any host;
//! [`Autostart::native`] picks the one for the platform. A LaunchAgent is not loaded by this
//! module: it takes effect at the next login.

mod launchd;
mod xdg;

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use crate::{
    atomic::write_atomic,
    paths::{AppPaths, BuildFlavor},
};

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
    /// The flavor's app id, which also labels a LaunchAgent.
    app_id: &'static str,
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
    /// The app runs on a home other than its own data directory; an entry would start it on its
    /// own one instead.
    #[error("start at login is not available while the app runs on {}", .0.display())]
    CustomHome(PathBuf),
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
    /// [`Autostart::native`] for a `flavor` build that runs on `paths`, which must be that
    /// flavor's own data directory ([`AppPaths::for_user`]). An entry starts the app without
    /// arguments, so it comes up on that directory; for any other home, such as one `--home`
    /// names, this is [`AutostartError::CustomHome`].
    pub fn for_home(
        paths: &AppPaths,
        root: AutostartRoot,
        flavor: BuildFlavor,
    ) -> Result<Self, AutostartError> {
        match AppPaths::for_user(flavor).as_ref() == Some(paths) {
            true => Self::native(root, flavor),
            false => Err(AutostartError::CustomHome(paths.home().to_owned())),
        }
    }

    /// The entry for the platform the app runs on: a LaunchAgent on macOS, XDG autostart elsewhere.
    pub fn native(root: AutostartRoot, flavor: BuildFlavor) -> Result<Self, AutostartError> {
        match cfg!(target_os = "macos") {
            true => Self::launch_agent(root, flavor),
            false => Self::xdg(root, flavor),
        }
    }

    /// An XDG autostart `.desktop` entry, `<config dir>/autostart/<app id>.desktop`.
    pub fn xdg(root: AutostartRoot, flavor: BuildFlavor) -> Result<Self, AutostartError> {
        let config_dir = match root {
            AutostartRoot::User => {
                dirs::config_dir().ok_or(AutostartError::NoUserDirectory("config"))?
            }
            AutostartRoot::At(dir) => dir,
        };
        let app_id = flavor.app_id();
        Ok(Self {
            entry: config_dir
                .join("autostart")
                .join(format!("{app_id}.desktop")),
            format: Format::Xdg,
            app_id,
        })
    }

    /// A LaunchAgent plist, `<home>/Library/LaunchAgents/<app id>.plist`, labelled with the app id.
    pub fn launch_agent(root: AutostartRoot, flavor: BuildFlavor) -> Result<Self, AutostartError> {
        let home = match root {
            AutostartRoot::User => {
                dirs::home_dir().ok_or(AutostartError::NoUserDirectory("home"))?
            }
            AutostartRoot::At(dir) => dir,
        };
        let app_id = flavor.app_id();
        Ok(Self {
            entry: home
                .join("Library/LaunchAgents")
                .join(format!("{app_id}.plist")),
            format: Format::LaunchAgent,
            app_id,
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
            Format::LaunchAgent => launchd::render(launch, self.app_id)?,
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
        format: fn(AutostartRoot, BuildFlavor) -> Result<Autostart, AutostartError>,
    ) -> (tempfile::TempDir, Autostart) {
        let dir = tempfile::tempdir().unwrap();
        let autostart = format(
            AutostartRoot::At(dir.path().to_owned()),
            BuildFlavor::Release,
        )
        .unwrap();
        (dir, autostart)
    }

    #[test]
    fn each_flavor_has_its_entry_where_each_platform_looks_for_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = || AutostartRoot::At(dir.path().to_owned());
        assert_eq!(
            [BuildFlavor::Release, BuildFlavor::Debug].map(|flavor| {
                [Autostart::xdg, Autostart::launch_agent]
                    .map(|format| format(root(), flavor).unwrap().entry_path().to_owned())
            }),
            [
                [
                    dir.path()
                        .join("autostart/io.github.clash_zoner.ClashZone.desktop"),
                    dir.path()
                        .join("Library/LaunchAgents/io.github.clash_zoner.ClashZone.plist"),
                ],
                [
                    dir.path()
                        .join("autostart/io.github.clash_zoner.ClashZone.dev.desktop"),
                    dir.path()
                        .join("Library/LaunchAgents/io.github.clash_zoner.ClashZone.dev.plist"),
                ],
            ]
        );
    }

    #[test]
    fn only_the_flavors_own_data_directory_gets_an_entry() {
        let dir = tempfile::tempdir().unwrap();
        let root = || AutostartRoot::At(dir.path().to_owned());
        let own = |flavor| AppPaths::for_user(flavor).unwrap();
        let custom = AppPaths::at(dir.path().join("home"));
        let entry = |paths: &AppPaths, flavor| {
            Autostart::for_home(paths, root(), flavor)
                .map(|autostart| autostart.entry_path().to_owned())
                .map_err(|error| error.to_string())
        };
        let refused = |paths: &AppPaths| {
            Err(format!(
                "start at login is not available while the app runs on {}",
                paths.home().display()
            ))
        };
        // Every flavor on every kind of home: its own data directory, the other flavor's, and one
        // `--home` names.
        let flavors = [BuildFlavor::Release, BuildFlavor::Debug];
        let homes = [own(BuildFlavor::Release), own(BuildFlavor::Debug), custom];
        let (found, expected): (Vec<_>, Vec<_>) = flavors
            .into_iter()
            .flat_map(|flavor| homes.iter().map(move |home| (flavor, home)))
            .map(|(flavor, home)| {
                (
                    (flavor, entry(home, flavor)),
                    (
                        flavor,
                        match Some(home) == AppPaths::for_user(flavor).as_ref() {
                            true => Ok(Autostart::native(root(), flavor)
                                .unwrap()
                                .entry_path()
                                .to_owned()),
                            false => refused(home),
                        },
                    ),
                )
            })
            .unzip();
        assert_eq!(found, expected);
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
