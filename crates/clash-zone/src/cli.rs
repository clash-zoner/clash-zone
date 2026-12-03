//! Command-line arguments.

use std::path::PathBuf;

use zone_core::{DesktopIntegration, InstanceMessage};

pub const USAGE: &str = "\
usage: clash-zone [--home DIR]                 open the app
       clash-zone --headless [--home DIR] [--no-desktop]
                                               run the core without a window
       clash-zone [--home DIR] --show | --toggle-window
                                               act on the running app
       clash-zone [--home DIR] --open-url URL  hand a clash:// link to the running app";

/// What this launch should do.
#[derive(Debug, PartialEq, Eq)]
pub enum Invocation {
    Gui {
        home: Option<PathBuf>,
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

/// Parse `args` (without the program name); `Err` carries the message for a bad invocation.
pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Invocation, String> {
    let mut args = args.into_iter();
    let mut home = None;
    let mut action = Action::Gui;
    let mut desktop = DesktopIntegration::Detect;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--headless" => action = Action::Headless,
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
        Action::Gui => Invocation::Gui { home },
        Action::Headless => Invocation::Headless { home, desktop },
        Action::Forward(message) => Invocation::Forward { home, message },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(args: &[&str]) -> Result<Invocation, String> {
        parse(args.iter().map(|arg| (*arg).to_owned()))
    }

    #[test]
    fn invocations() {
        assert_eq!(
            [
                parsed(&[]),
                parsed(&["--home", "/tmp/z"]),
                parsed(&["--headless", "--no-desktop", "--home", "/tmp/z"]),
                parsed(&["--home", "/tmp/z", "--toggle-window"]),
                parsed(&["clash://install-config?url=https://a"]),
                parsed(&["--home"]),
                parsed(&["--bogus"]),
            ],
            [
                Ok(Invocation::Gui { home: None }),
                Ok(Invocation::Gui {
                    home: Some("/tmp/z".into())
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
}
