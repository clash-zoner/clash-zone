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

/// What to start at login: the running executable with no arguments, or its wrapper when it is a
/// wrapped build and the wrapper is there.
fn launch() -> Result<Launch, String> {
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let executable = wrapper_of(&exe)
        .filter(|wrapper| wrapper.exists())
        .unwrap_or(exe);
    Ok(Launch {
        executable,
        args: Vec::new(),
    })
}

/// This build's own entry: a debug build's is named after the `.dev` app id, so it never
/// replaces or removes the installed app's.
fn entry(paths: &AppPaths) -> Result<Autostart, String> {
    Autostart::for_home(paths, AutostartRoot::User, BuildFlavor::current())
        .map_err(|error| error.to_string())
}

/// The window's view of the login entry: on when the entry exists, `None` when it cannot be read.
pub(super) fn event(paths: &AppPaths) -> Event {
    let state = entry(paths)
        .and_then(|entry| entry.query().map_err(|error| error.to_string()))
        .map(|launch| match launch {
            Some(_) => Switch::On,
            None => Switch::Off,
        });
    Event::Autostart(state.ok())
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
}
