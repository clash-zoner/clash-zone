//! Command-line arguments.

use std::path::PathBuf;

use zone_core::{BuildFlavor, DesktopIntegration, InstanceMessage};

pub const USAGE: &str = "\
usage: clash-zone [--home DIR] [--desktop | --no-desktop]
                                               open the app
       clash-zone --headless [--home DIR] [--desktop | --no-desktop]
                                               run the core without a window
       clash-zone [--home DIR] --show | --toggle-window
                                               act on the running app
       clash-zone [--home DIR] --open-url URL  hand a clash:// link to the running app

  --desktop      let the app set the desktop's system proxy (the default in release builds)
  --no-desktop   never touch the desktop's proxy settings (the default in debug builds)";

/// What this launch should do.
#[derive(Debug, PartialEq, Eq)]
pub enum Invocation {
    Gui {
        home: Option<PathBuf>,
        desktop: DesktopIntegration,
    },
    Headless {
        home: Option<PathBuf>,
        desktop: DesktopIntegration,
    },
    /// Deliver a message to the instance running in `home` and exit.
    Forward {
        home: Option<PathBuf>,
        message: InstanceMessage,
    },
    Help,
}

/// The kind of launch the flags ask for, before the home directory is known.
enum Action {
    Gui,
    Headless,
    Forward(InstanceMessage),
}

/// Parse `args` (without the program name) for a `flavor` build; `Err` carries the message for a
/// bad invocation. A debug build leaves the desktop's proxy alone unless given `--desktop`, so a
/// development run cannot change the proxy of the session it runs in.
pub fn parse(
    args: impl IntoIterator<Item = String>,
    flavor: BuildFlavor,
) -> Result<Invocation, String> {
    let mut args = args.into_iter();
    let mut home = None;
    let mut action = Action::Gui;
    let mut desktop = match flavor {
        BuildFlavor::Release => DesktopIntegration::Detect,
        BuildFlavor::Debug => DesktopIntegration::Disabled,
    };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--headless" => action = Action::Headless,
            "--desktop" => desktop = DesktopIntegration::Detect,
            "--no-desktop" => desktop = DesktopIntegration::Disabled,
            "--home" => {
                home = Some(PathBuf::from(
                    args.next().ok_or("--home needs a directory")?,
                ));
            }
            "--show" => action = Action::Forward(InstanceMessage::Show),
            "--toggle-window" => action = Action::Forward(InstanceMessage::ToggleWindow),
            "--open-url" => {
                action = Action::Forward(InstanceMessage::OpenUrl(
                    args.next().ok_or("--open-url needs a link")?,
                ));
            }
            "-h" | "--help" => return Ok(Invocation::Help),
            // Desktop launchers pass a scheme link as a bare argument (`Exec=clash-zone %u`).
            link if link.contains("://") => {
                action = Action::Forward(InstanceMessage::OpenUrl(link.to_owned()));
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(match action {
        Action::Gui => Invocation::Gui { home, desktop },
        Action::Headless => Invocation::Headless { home, desktop },
        Action::Forward(message) => Invocation::Forward { home, message },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(args: &[&str], flavor: BuildFlavor) -> Result<Invocation, String> {
        parse(args.iter().map(|arg| (*arg).to_owned()), flavor)
    }

    #[test]
    fn invocations() {
        assert_eq!(
            [
                parsed(&["--home", "/tmp/z"], BuildFlavor::Release),
                parsed(
                    &["--headless", "--no-desktop", "--home", "/tmp/z"],
                    BuildFlavor::Release
                ),
                parsed(
                    &["--home", "/tmp/z", "--toggle-window"],
                    BuildFlavor::Release
                ),
                parsed(
                    &["clash://install-config?url=https://a"],
                    BuildFlavor::Release
                ),
                parsed(&["--home"], BuildFlavor::Release),
                parsed(&["--bogus"], BuildFlavor::Release),
            ],
            [
                Ok(Invocation::Gui {
                    home: Some("/tmp/z".into()),
                    desktop: DesktopIntegration::Detect,
                }),
                Ok(Invocation::Headless {
                    home: Some("/tmp/z".into()),
                    desktop: DesktopIntegration::Disabled,
                }),
                Ok(Invocation::Forward {
                    home: Some("/tmp/z".into()),
                    message: InstanceMessage::ToggleWindow,
                }),
                Ok(Invocation::Forward {
                    home: None,
                    message: InstanceMessage::OpenUrl(
                        "clash://install-config?url=https://a".into()
                    ),
                }),
                Err("--home needs a directory".into()),
                Err("unknown argument: --bogus".into()),
            ]
        );
    }

    #[test]
    fn a_debug_build_touches_the_desktop_only_when_asked() {
        let gui = |desktop| {
            Ok(Invocation::Gui {
                home: None,
                desktop,
            })
        };
        let headless = |desktop| {
            Ok(Invocation::Headless {
                home: None,
                desktop,
            })
        };
        assert_eq!(
            [
                parsed(&[], BuildFlavor::Release),
                parsed(&[], BuildFlavor::Debug),
                parsed(&["--desktop"], BuildFlavor::Debug),
                parsed(&["--headless"], BuildFlavor::Release),
                parsed(&["--headless"], BuildFlavor::Debug),
                parsed(&["--headless", "--desktop"], BuildFlavor::Debug),
            ],
            [
                gui(DesktopIntegration::Detect),
                gui(DesktopIntegration::Disabled),
                gui(DesktopIntegration::Detect),
                headless(DesktopIntegration::Detect),
                headless(DesktopIntegration::Disabled),
                headless(DesktopIntegration::Detect),
            ]
        );
    }
}
