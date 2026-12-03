//! clash-zone: a native desktop client for the mihomo proxy core.

mod cli;
mod headless;

use std::{path::PathBuf, process::ExitCode};

use cli::Invocation;
use zone_core::{AppPaths, BuildFlavor, Instance};

fn paths(home: Option<PathBuf>) -> Result<AppPaths, String> {
    home.map(AppPaths::at)
        .or_else(|| AppPaths::for_user(BuildFlavor::current()))
        .ok_or_else(|| "no data directory; pass --home".to_owned())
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
            match Instance::acquire(&paths)
                .await
                .map_err(|error| error.to_string())?
            {
                Instance::Primary(instance) => headless::run(paths, desktop, instance).await,
                Instance::Secondary => Err("clash-zone is already running".into()),
            }
        }
        Invocation::Gui { .. } => {
            Err("the window is not available in this build; use --headless".into())
        }
    }
}

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .init();
    let invocation = match cli::parse(std::env::args().skip(1)) {
        Ok(invocation) => invocation,
        Err(message) => {
            eprintln!("{message}\n{}", cli::USAGE);
            return ExitCode::from(2);
        }
    };
    let outcome = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| error.to_string())
        .and_then(|runtime| runtime.block_on(launch(invocation)));
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("clash-zone: {message}");
            ExitCode::FAILURE
        }
    }
}
