//! clash-zone: a native desktop client for the mihomo proxy core.

mod cli;
mod headless;

use std::{net::Ipv4Addr, path::PathBuf, process::ExitCode};

use cli::Invocation;
use zone_core::{AppPaths, BuildFlavor, CoreSettings, Instance, Settings};

/// The app's paths in `home`, or in the user's data directory without one.
///
/// A relative `home` is taken from the working directory here, once: mihomo resolves the paths
/// it is given against its own `-d` home, so a relative controller socket would be one path to
/// the core and another to the app, and its config reload takes absolute paths only.
fn paths(home: Option<PathBuf>) -> Result<AppPaths, String> {
    match home {
        Some(home) => std::path::absolute(&home)
            .map(AppPaths::at)
            .map_err(|error| format!("cannot resolve --home {}: {error}", home.display())),
        None => AppPaths::for_user(BuildFlavor::current())
            .ok_or_else(|| "no data directory; pass --home".to_owned()),
    }
}

/// Give a debug build's first run in a home free ports for the core's two listeners instead of
/// 7890 and 7889, the mixed port other clients default to and the unlock checks' port: a
/// development run then neither fails to bind beside the user's own proxy or an installed
/// clash-zone, nor answers in their place. The ports are saved with the settings, so later runs
/// keep them; a home that has settings already keeps its own.
fn claim_free_ports(paths: &AppPaths, flavor: BuildFlavor) -> Result<(), String> {
    match (flavor, paths.settings_file().exists()) {
        (BuildFlavor::Release, _) | (BuildFlavor::Debug, true) => Ok(()),
        (BuildFlavor::Debug, false) => {
            let free = || {
                std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
                    .and_then(|listener| Ok((listener.local_addr()?.port(), listener)))
                    .map_err(|error| format!("no free port for the core: {error}"))
            };
            // The first listener is still held while the second binds, so the ports differ.
            let ((mixed_port, _mixed), (unlock_port, _unlock)) = (free()?, free()?);
            Settings {
                core: CoreSettings {
                    mixed_port,
                    unlock_port,
                    ..CoreSettings::default()
                },
                ..Settings::default()
            }
            .save(&paths.settings_file())
            .map_err(|error| error.to_string())
        }
    }
}

async fn launch(invocation: Invocation) -> Result<(), String> {
    match invocation {
        Invocation::Help => {
            println!("{}", cli::USAGE);
            Ok(())
        }
        Invocation::Headless { home, desktop } => {
            let paths = paths(home)?;
            claim_free_ports(&paths, BuildFlavor::current())?;
            match Instance::acquire(&paths)
                .await
                .map_err(|error| error.to_string())?
            {
                Instance::Primary(instance) => headless::run(paths, desktop, instance).await,
                Instance::Secondary => Err("clash-zone is already running".into()),
            }
        }
        // `main` runs the window on the main thread before any runtime exists.
        Invocation::Gui { .. } => Err("the window cannot start inside a runtime".into()),
    }
}

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .init();
    let invocation = match cli::parse(std::env::args().skip(1), BuildFlavor::current()) {
        Ok(invocation) => invocation,
        Err(message) => {
            eprintln!("{message}\n{}", cli::USAGE);
            return ExitCode::from(2);
        }
    };
    // The window owns the main thread, so it starts outside any tokio runtime; the worker it
    // starts brings its own. It hands the request to an app already running in the home, and
    // otherwise starts with it, so a link or `--show` also opens a closed app.
    let outcome = match invocation {
        Invocation::Gui {
            home,
            desktop,
            request,
        } => paths(home).and_then(|paths| {
            claim_free_ports(&paths, BuildFlavor::current())?;
            zone_gui::run(paths, desktop, request)
        }),
        other => tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .map_err(|error| error.to_string())
            .and_then(|runtime| runtime.block_on(launch(other))),
    };
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("clash-zone: {message}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_relative_home_is_taken_from_the_working_directory() {
        let here = std::env::current_dir().unwrap();
        assert_eq!(
            [
                paths(Some("./zone".into())),
                paths(Some("zone/../other".into())),
                paths(Some("/tmp/zone".into())),
            ],
            [
                Ok(AppPaths::at(here.join("zone"))),
                Ok(AppPaths::at(here.join("zone/../other"))),
                Ok(AppPaths::at("/tmp/zone")),
            ]
        );
    }

    #[test]
    fn a_debug_builds_first_run_in_a_home_takes_free_ports_and_keeps_them() {
        let [fresh, release, configured] = [(); 3].map(|()| tempfile::tempdir().unwrap());
        let [fresh, release, configured] =
            [&fresh, &release, &configured].map(|dir| AppPaths::at(dir.path()));
        Settings::default()
            .save(&configured.settings_file())
            .unwrap();
        claim_free_ports(&fresh, BuildFlavor::Debug).unwrap();
        claim_free_ports(&release, BuildFlavor::Release).unwrap();
        claim_free_ports(&configured, BuildFlavor::Debug).unwrap();
        let claimed = Settings::load(&fresh.settings_file()).unwrap();
        let ports = (claimed.core.mixed_port, claimed.core.unlock_port);
        claim_free_ports(&fresh, BuildFlavor::Debug).unwrap();
        let defaults = CoreSettings::default();
        let later = Settings::load(&fresh.settings_file()).unwrap();
        assert_eq!(
            (
                claimed,
                [ports.0, ports.1]
                    .map(|port| [defaults.mixed_port, defaults.unlock_port, 0].contains(&port)),
                ports.0 == ports.1,
                (later.core.mixed_port, later.core.unlock_port),
                release.settings_file().exists(),
                Settings::load(&configured.settings_file()).unwrap(),
            ),
            (
                Settings {
                    core: CoreSettings {
                        mixed_port: ports.0,
                        unlock_port: ports.1,
                        ..CoreSettings::default()
                    },
                    ..Settings::default()
                },
                [false, false],
                false,
                ports,
                false,
                Settings::default(),
            )
        );
    }
}
