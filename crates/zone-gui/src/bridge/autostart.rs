//! Start at login: the entry the app writes, and the executable it points at.

use std::path::{Path, PathBuf};

use zone_core::{AppPaths, Autostart, AutostartRoot, BuildFlavor, Launch, Switch};

use super::protocol::Event;

/// The wrapper that starts a Nix `wrapProgram` build, given the real executable beside it.
///
/// Such a build installs the program as `.<name>-wrapped` and a script called `<name>` that sets
/// up its environment and starts it. A login entry must run the script, because the real file
/// fails without that environment, and `std::env::current_exe` reports the real file. `None` when
/// `exe` is not named like that.
fn wrapper_of(exe: &Path) -> Option<PathBuf> {
    let name = exe.file_name()?.to_str()?;
    let wrapper = name.strip_prefix('.')?.strip_suffix("-wrapped")?;
    Some(exe.with_file_name(wrapper))
}

/// What to start at login for the executable `exe`, given the directories of `PATH`: `exe` with
/// no arguments, or its wrapper when it is a wrapped build and the wrapper is there.
///
/// A Nix build runs from the store, where its path names that one build: a later generation is
/// another path, and a garbage collection deletes the old one. So the first program on `PATH` of
/// that name which is a link to it, such as a profile's `bin/clash-zone`, is started instead:
/// it follows the profile to the generation current at login. Without one (`nix run`, a
/// `result` link, `cargo run`) the build's own path is all there is.
fn launch_from(exe: PathBuf, search: impl IntoIterator<Item = PathBuf>) -> Launch {
    let build = wrapper_of(&exe)
        .filter(|wrapper| wrapper.exists())
        .unwrap_or(exe);
    let executable = build
        .file_name()
        .zip(build.canonicalize().ok())
        .and_then(|(name, real)| {
            search
                .into_iter()
                .map(|dir| dir.join(name))
                .find(|linked| *linked != real && linked.canonicalize().is_ok_and(|to| to == real))
        })
        .unwrap_or(build);
    Launch {
        executable,
        args: Vec::new(),
    }
}

/// [`launch_from`] for the running executable and this process's `PATH`.
fn launch() -> Result<Launch, String> {
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let search = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
        .unwrap_or_default();
    Ok(launch_from(exe, search))
}

/// This build's own entry: a debug build's is named after the `.dev` app id, so it never
/// replaces or removes the installed app's.
fn entry(paths: &AppPaths) -> Result<Autostart, String> {
    Autostart::for_home(paths, AutostartRoot::User, BuildFlavor::current())
        .map_err(|error| error.to_string())
}

/// Whether `entry` starts the app at login, with `current` what it would be written with.
///
/// An entry whose executable was deleted, such as a Nix build a garbage collection removed, would
/// start nothing: it is pointed at `current`, and shows as off when that fails.
fn state(
    entry: &Autostart,
    current: impl FnOnce() -> Result<Launch, String>,
) -> Result<Switch, String> {
    match entry.query().map_err(|error| error.to_string())? {
        None => Ok(Switch::Off),
        Some(launch) if launch.executable.is_absolute() && !launch.executable.exists() => {
            let rewritten = current()
                .and_then(|current| entry.enable(&current).map_err(|error| error.to_string()));
            match rewritten {
                Ok(()) => Ok(Switch::On),
                Err(error) => {
                    tracing::warn!(%error, "the login entry starts a deleted build; it could not be rewritten");
                    Ok(Switch::Off)
                }
            }
        }
        Some(_) => Ok(Switch::On),
    }
}

/// The window's view of the login entry: on when the entry exists, `None` when it cannot be read.
pub(super) fn event(paths: &AppPaths) -> Event {
    Event::Autostart(entry(paths).and_then(|entry| state(&entry, launch)).ok())
}

/// Write or remove the login entry. Turning it on again rewrites a path that went stale.
pub(super) fn set(paths: &AppPaths, switch: Switch) -> Result<(), String> {
    let entry = entry(paths)?;
    match switch {
        Switch::On => entry.enable(&launch()?),
        Switch::Off => entry.disable(),
    }
    .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    #[test]
    fn a_wrapped_executable_maps_to_its_wrapper() {
        assert_eq!(
            [
                "/nix/store/abc-clash-zone/bin/.clash-zone-wrapped",
                "/nix/store/abc-clash-zone/bin/clash-zone",
                "/opt/clash-zone/.hidden",
            ]
            .map(|exe| wrapper_of(Path::new(exe))),
            [
                Some(PathBuf::from("/nix/store/abc-clash-zone/bin/clash-zone")),
                None,
                None,
            ]
        );
    }

    /// A Nix build, as the store holds it, and the directories a `PATH` may list.
    struct Installed {
        _dir: tempfile::TempDir,
        /// `store/bin/.clash-zone-wrapped`, the running executable, beside its wrapper.
        exe: PathBuf,
        /// `store/bin/clash-zone`.
        wrapper: PathBuf,
        /// `profile/bin`, whose `clash-zone` links to the wrapper, as a Nix profile's does.
        profile: PathBuf,
        /// `other/bin`, whose `clash-zone` is another program of that name.
        other: PathBuf,
        /// `empty/bin`, with no `clash-zone`.
        empty: PathBuf,
    }

    fn installed() -> Installed {
        let dir = tempfile::tempdir().unwrap();
        let [store, profile, other, empty] =
            ["store", "profile", "other", "empty"].map(|name| dir.path().join(name).join("bin"));
        [&store, &profile, &other, &empty]
            .iter()
            .for_each(|bin| std::fs::create_dir_all(bin).unwrap());
        let (exe, wrapper) = (store.join(".clash-zone-wrapped"), store.join("clash-zone"));
        [&exe, &wrapper, &other.join("clash-zone")]
            .iter()
            .for_each(|file| std::fs::write(file, "").unwrap());
        // A profile links to the build of its current generation, through more links.
        symlink(&wrapper, dir.path().join("generation")).unwrap();
        symlink(dir.path().join("generation"), profile.join("clash-zone")).unwrap();
        Installed {
            _dir: dir,
            exe,
            wrapper,
            profile,
            other,
            empty,
        }
    }

    /// A build reached through a profile on `PATH` starts at login through the profile, which
    /// follows the next generation; a store path is one build, which a garbage collection deletes.
    #[test]
    fn the_login_entry_starts_the_build_through_a_profile_on_path() {
        let installed = installed();
        let executable = |search: Vec<&PathBuf>| {
            launch_from(installed.exe.clone(), search.into_iter().cloned()).executable
        };
        let store = installed.wrapper.parent().unwrap().to_owned();
        assert_eq!(
            [
                executable(vec![&installed.empty, &installed.other, &installed.profile]),
                executable(vec![&store, &installed.profile]),
                executable(vec![&installed.empty, &installed.other]),
                executable(vec![]),
            ],
            [
                installed.profile.join("clash-zone"),
                installed.profile.join("clash-zone"),
                installed.wrapper.clone(),
                installed.wrapper.clone(),
            ]
        );
    }

    /// An entry whose build was deleted would start nothing: it is pointed at this one, and shows
    /// as on. One whose build is there is left as it is.
    #[test]
    fn a_login_entry_whose_build_is_gone_is_pointed_at_this_one() {
        let installed = installed();
        let dir = tempfile::tempdir().unwrap();
        let entry = Autostart::native(AutostartRoot::At(dir.path().into()), BuildFlavor::current())
            .unwrap();
        let current = Launch {
            executable: installed.wrapper.clone(),
            args: Vec::new(),
        };
        let pointed_at = |executable: &Path| {
            entry
                .enable(&Launch {
                    executable: executable.to_owned(),
                    args: Vec::new(),
                })
                .unwrap();
            let state = state(&entry, || Ok(current.clone()));
            (
                state,
                entry.query().unwrap().map(|launch| launch.executable),
            )
        };
        assert_eq!(
            [
                pointed_at(&dir.path().join("gone/bin/clash-zone")),
                pointed_at(&installed.profile.join("clash-zone")),
            ],
            [
                (Ok(Switch::On), Some(installed.wrapper.clone())),
                (Ok(Switch::On), Some(installed.profile.join("clash-zone"))),
            ]
        );
    }
}
