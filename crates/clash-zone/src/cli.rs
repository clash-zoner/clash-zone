//! Command-line arguments.

use std::path::PathBuf;

use zone_core::{BuildFlavor, DesktopIntegration, InstanceMessage};

pub const USAGE: &str = "\
usage: clash-zone [--home DIR] [--desktop | --no-desktop]
                                               open the app
       clash-zone --headless [--home DIR] [--desktop | --no-desktop]
                                               run the core without a window
       clash-zone [--home DIR] --show | --toggle-window
                                               show or toggle the window, starting the app
                                               if it is not running
       clash-zone [--home DIR] --open-url URL  import a clash:// link, starting the app if it
                                               is not running

  A bare clash:// link works like --open-url.
  --desktop      let the app set the desktop's system proxy (the default in release builds)
  --no-desktop   never touch the desktop's proxy settings (the default in debug builds)";

/// What this launch should do.
#[derive(Debug, PartialEq, Eq)]
pub enum Invocation {
    /// Hand `request` to the app running in `home`, or start the app with it when none runs.
    Gui {
        home: Option<PathBuf>,
        desktop: DesktopIntegration,
        request: InstanceMessage,
    },
    Headless {
        home: Option<PathBuf>,
        desktop: DesktopIntegration,
    },
    Help,
}

/// The kind of launch the flags ask for, before the home directory is known.
enum Action {
    Gui(InstanceMessage),
    Headless,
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
    // A plain launch of a running app brings its window forward.
    let mut action = Action::Gui(InstanceMessage::Show);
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
            "--show" => action = Action::Gui(InstanceMessage::Show),
            "--toggle-window" => action = Action::Gui(InstanceMessage::ToggleWindow),
            "--open-url" => {
                action = Action::Gui(InstanceMessage::OpenUrl(
                    args.next().ok_or("--open-url needs a link")?,
                ));
            }
            "-h" | "--help" => return Ok(Invocation::Help),
            // Desktop launchers pass a scheme link as a bare argument (`Exec=clash-zone %u`),
            // also when the app is not running.
            link if link.contains("://") => {
                action = Action::Gui(InstanceMessage::OpenUrl(link.to_owned()));
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(match action {
        Action::Gui(request) => Invocation::Gui {
            home,
            desktop,
            request,
        },
        Action::Headless => Invocation::Headless { home, desktop },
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
        let link = "clash://install-config?url=https://a";
        let gui = |home: Option<&str>, request| {
            Ok(Invocation::Gui {
                home: home.map(PathBuf::from),
                desktop: DesktopIntegration::Detect,
                request,
            })
        };
        assert_eq!(
            [
                parsed(&["--home", "/tmp/z"], BuildFlavor::Release),
                parsed(
                    &["--headless", "--no-desktop", "--home", "/tmp/z"],
                    BuildFlavor::Release
                ),
                parsed(&["--show"], BuildFlavor::Release),
                parsed(
                    &["--home", "/tmp/z", "--toggle-window"],
                    BuildFlavor::Release
                ),
                parsed(&[link], BuildFlavor::Release),
                parsed(&["--open-url", link], BuildFlavor::Release),
                parsed(&["--home"], BuildFlavor::Release),
                parsed(&["--bogus"], BuildFlavor::Release),
            ],
            [
                gui(Some("/tmp/z"), InstanceMessage::Show),
                Ok(Invocation::Headless {
                    home: Some("/tmp/z".into()),
                    desktop: DesktopIntegration::Disabled,
                }),
                gui(None, InstanceMessage::Show),
                gui(Some("/tmp/z"), InstanceMessage::ToggleWindow),
                // A link starts the app with it when none runs, as a desktop launcher expects.
                gui(None, InstanceMessage::OpenUrl(link.into())),
                gui(None, InstanceMessage::OpenUrl(link.into())),
                Err("--home needs a directory".into()),
                Err("unknown argument: --bogus".into()),
            ]
        );
    }

    /// Every argument list of up to four flags, for both flavors, against a model in which the last
    /// flag of each kind wins. Each kind depends only on its own last flag, so four flags already
    /// put every pair of kinds, and every pair within a kind, in both orders.
    #[test]
    fn the_last_flag_of_each_kind_decides_for_every_short_command_line() {
        let link = "clash://install-config?url=https://a";
        let flags: [&[&str]; 8] = [
            &["--desktop"],
            &["--no-desktop"],
            &["--headless"],
            &["--show"],
            &["--toggle-window"],
            &[link],
            &["--open-url", "clash://other"],
            &["--home", "/tmp/z"],
        ];
        let mut lines: Vec<Vec<usize>> = vec![vec![]];
        let mut frontier = lines.clone();
        for _ in 0..4 {
            frontier = frontier
                .iter()
                .flat_map(|line| {
                    (0..flags.len()).map(move |flag| [line.as_slice(), &[flag]].concat())
                })
                .collect();
            lines.extend(frontier.clone());
        }
        let (parsed, modelled): (Vec<_>, Vec<_>) = [BuildFlavor::Release, BuildFlavor::Debug]
            .into_iter()
            .flat_map(|flavor| lines.iter().map(move |line| (flavor, line)))
            .map(|(flavor, line)| {
                let args = line
                    .iter()
                    .flat_map(|flag| flags[*flag].iter().map(|arg| (*arg).to_owned()))
                    .collect::<Vec<_>>();
                // A debug build leaves the desktop alone unless told otherwise (172982f).
                let desktop = line
                    .iter()
                    .rev()
                    .find_map(|flag| match *flag {
                        0 => Some(DesktopIntegration::Detect),
                        1 => Some(DesktopIntegration::Disabled),
                        _ => None,
                    })
                    .unwrap_or(match flavor {
                        BuildFlavor::Release => DesktopIntegration::Detect,
                        BuildFlavor::Debug => DesktopIntegration::Disabled,
                    });
                let home = line.contains(&7).then(|| PathBuf::from("/tmp/z"));
                // A link or a window flag always goes to the window, which starts the app when
                // none runs (4f8b7f5).
                let request = line.iter().rev().find_map(|flag| match *flag {
                    2 => Some(None),
                    3 => Some(Some(InstanceMessage::Show)),
                    4 => Some(Some(InstanceMessage::ToggleWindow)),
                    5 => Some(Some(InstanceMessage::OpenUrl(link.to_owned()))),
                    6 => Some(Some(InstanceMessage::OpenUrl("clash://other".to_owned()))),
                    _ => None,
                });
                let model = match request.unwrap_or(Some(InstanceMessage::Show)) {
                    Some(request) => Invocation::Gui {
                        home,
                        desktop,
                        request,
                    },
                    None => Invocation::Headless { home, desktop },
                };
                (
                    (flavor, args.clone(), parse(args.clone(), flavor)),
                    (flavor, args, Ok(model)),
                )
            })
            .unzip();
        assert_eq!((parsed.len(), parsed), (2 * 4681, modelled));
    }

    #[test]
    fn a_debug_build_touches_the_desktop_only_when_asked() {
        let gui = |desktop| {
            Ok(Invocation::Gui {
                home: None,
                desktop,
                request: InstanceMessage::Show,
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
