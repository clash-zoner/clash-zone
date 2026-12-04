//! clash-zone: a native desktop client for the mihomo proxy core.

mod cli;
mod headless;

use std::{net::Ipv4Addr, path::PathBuf, process::ExitCode};

use cli::Invocation;
use zone_core::{AppPaths, BuildFlavor, CoreSettings, Instance, Settings};

fn paths(home: Option<PathBuf>) -> Result<AppPaths, String> {
    home.map(AppPaths::at)
        .or_else(|| AppPaths::for_user(BuildFlavor::current()))
        .ok_or_else(|| "no data directory; pass --home".to_owned())
}

/// Give a debug build's first run in a home a free mixed port instead of 7890, the port other
/// clients default to: a development run then neither fails to bind beside the user's own proxy
/// nor answers in its place. The port is saved with the settings, so later runs keep it; a home
/// that has settings already keeps its own.
fn claim_free_port(paths: &AppPaths, flavor: BuildFlavor) -> Result<(), String> {
    match (flavor, paths.settings_file().exists()) {
        (BuildFlavor::Release, _) | (BuildFlavor::Debug, true) => Ok(()),
        (BuildFlavor::Debug, false) => {
            let port = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
                .and_then(|listener| listener.local_addr())
                .map_err(|error| format!("no free port for the core: {error}"))?
                .port();
            Settings {
                core: CoreSettings {
                    mixed_port: port,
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
        Invocation::Forward { home, message } => Instance::send(&paths(home)?, message)
            .await
            .map_err(|error| format!("no running clash-zone to hand this to: {error}")),
        Invocation::Headless { home, desktop } => {
            let paths = paths(home)?;
            claim_free_port(&paths, BuildFlavor::current())?;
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
    // starts brings its own.
    let outcome = match invocation {
        Invocation::Gui { home, desktop } => paths(home).and_then(|paths| {
            claim_free_port(&paths, BuildFlavor::current())?;
            zone_gui::run(paths, desktop)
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
    fn a_debug_builds_first_run_in_a_home_takes_a_free_port_and_keeps_it() {
        let [fresh, release, configured] = [(); 3].map(|()| tempfile::tempdir().unwrap());
        let [fresh, release, configured] =
            [&fresh, &release, &configured].map(|dir| AppPaths::at(dir.path()));
        Settings::default()
            .save(&configured.settings_file())
            .unwrap();
        claim_free_port(&fresh, BuildFlavor::Debug).unwrap();
        claim_free_port(&release, BuildFlavor::Release).unwrap();
        claim_free_port(&configured, BuildFlavor::Debug).unwrap();
        let claimed = Settings::load(&fresh.settings_file()).unwrap();
        let first = claimed.core.mixed_port;
        claim_free_port(&fresh, BuildFlavor::Debug).unwrap();
        assert_eq!(
            (
                claimed,
                first == CoreSettings::default().mixed_port,
                Settings::load(&fresh.settings_file())
                    .unwrap()
                    .core
                    .mixed_port,
                release.settings_file().exists(),
                Settings::load(&configured.settings_file()).unwrap(),
            ),
            (
                Settings {
                    core: CoreSettings {
                        mixed_port: first,
                        ..CoreSettings::default()
                    },
                    ..Settings::default()
                },
                false,
                first,
                false,
                Settings::default(),
            )
        );
    }
}
