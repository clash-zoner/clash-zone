//! Running the core without a window: for servers, debugging, and end-to-end tests.

use std::time::{Duration, SystemTime};

use tokio::signal::unix::{SignalKind, signal};
use zone_core::{
    AppPaths, Critical, DeepLink, DesktopIntegration, InstanceMessage, PrimaryInstance, Session,
};

/// How long to sleep when no profile update is scheduled.
const IDLE: Duration = Duration::from_secs(60 * 60);

/// Run a session until interrupted, printing core state changes and background events.
pub async fn run(
    paths: AppPaths,
    desktop: DesktopIntegration,
    mut instance: PrimaryInstance,
) -> Result<(), String> {
    // Taken before the core starts, so a signal during startup still stops the core it started.
    let mut terminate = signal(SignalKind::terminate()).map_err(|error| error.to_string())?;
    let mut interrupt = signal(SignalKind::interrupt()).map_err(|error| error.to_string())?;
    let mut session = Session::start(paths, desktop)
        .await
        .map_err(|error| error.to_string())?;
    let mut state = session.core_state();
    let mut events = session.subscribe();
    let critical = Critical::default();
    println!("core: {:?}", *state.borrow());
    loop {
        let wake = session
            .next_profile_update(SystemTime::now())
            .unwrap_or(IDLE);
        // Wait for the next thing to do, and do it.
        let turn = async {
            tokio::select! {
                Ok(()) = state.changed() => {
                    println!("core: {:?}", *state.borrow());
                    // An attached core back from a restart nobody here asked for (a crash,
                    // systemd) runs the config it was started with: hand it the profile again
                    // and point the system proxy at its port, as the window's worker does.
                    if session.take_core_restart() {
                        let _critical = critical.enter().await;
                        match session.follow_core_restart().await {
                            Ok(()) => println!("handed the restarted core its profile again"),
                            Err(error) => println!("could not follow the restarted core: {error}"),
                        }
                    }
                }
                Ok(event) = events.recv() => println!("event: {event:?}"),
                Some(message) = instance.recv() => match message {
                    InstanceMessage::OpenUrl(link) => match DeepLink::parse(&link) {
                        Some(DeepLink::InstallConfig { url, name }) => {
                            match session.import_profile(&url, name).await {
                                Ok(profile) => println!("imported profile {}", profile.name),
                                Err(error) => println!("import failed: {error}"),
                            }
                        }
                        None => println!("ignored link {link}"),
                    },
                    InstanceMessage::Show | InstanceMessage::ToggleWindow => {
                        println!("no window to show in headless mode");
                    }
                },
                () = tokio::time::sleep(wake) => {
                    session.update_due_profiles(SystemTime::now(), &critical).await;
                }
            }
        };
        // A signal does not wait for the turn, which may be a subscription fetch with a minute of
        // timeouts per profile: the turn is dropped at its next await, as the window's worker
        // drops its own. Files are written atomically and a dropped request changes nothing. The
        // reload an update of the active profile brings is critical and finishes first; starting
        // the session and shutting it down are not part of a turn.
        let signalled = async {
            tokio::select! {
                _ = interrupt.recv() => {}
                _ = terminate.recv() => {}
            }
            critical.enter().await
        };
        tokio::select! {
            biased;
            _held = signalled => break,
            () = turn => {}
        }
    }
    println!("shutting down");
    session.shutdown().await;
    Ok(())
}
