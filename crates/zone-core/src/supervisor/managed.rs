//! The actor that owns a managed mihomo process: start, readiness, crash restarts, stop.

use std::{
    path::PathBuf,
    process::Stdio,
    time::{Duration, Instant},
};

use mihomo_client::Client;
use nix::{sys::signal, unistd::Pid};
use tokio::{
    process::{Child, Command as Process},
    sync::{mpsc, oneshot, watch},
};

use super::output::OutputRing;
use crate::events::CoreState;

/// Give up restarting after this many failures in a row.
const MAX_ATTEMPTS: u32 = 5;
/// A core that stayed up this long resets the failure count.
const STABLE_AFTER: Duration = Duration::from_secs(30);
/// How long a new core may take to load its config and answer on its controller.
const READY_WITHIN: Duration = Duration::from_secs(10);
/// How long a core may take to exit after SIGTERM before it is killed.
const STOP_GRACE: Duration = Duration::from_secs(3);

/// Requests to the actor.
pub(crate) enum Command {
    Restart,
    Stop(oneshot::Sender<()>),
}

/// Everything needed to (re)start the core.
pub(crate) struct Launch {
    pub binary: PathBuf,
    pub home: PathBuf,
    pub config: PathBuf,
    pub socket: PathBuf,
    pub mixed_port: u16,
    pub client: Client,
}

/// What ended a running core.
enum Ending {
    Exited(String),
    Command(Option<Command>),
}

pub(crate) async fn run(
    launch: Launch,
    mut commands: mpsc::Receiver<Command>,
    state: watch::Sender<CoreState>,
    output: OutputRing,
) {
    let mut attempt = 0;
    loop {
        state.send_replace(CoreState::Starting);
        let reason = match start(&launch, &output).await {
            Ok((mut child, version)) => {
                state.send_replace(CoreState::Running { version });
                let since = Instant::now();
                let ending = tokio::select! {
                    exit = child.wait() => Ending::Exited(match exit {
                        Ok(status) => format!("mihomo exited ({status})\n{}", output.tail(5)),
                        Err(error) => format!("mihomo could not be awaited: {error}"),
                    }),
                    command = commands.recv() => Ending::Command(command),
                };
                match ending {
                    Ending::Exited(reason) => {
                        attempt = match since.elapsed() >= STABLE_AFTER {
                            true => 0,
                            false => attempt,
                        };
                        reason
                    }
                    Ending::Command(Some(Command::Restart)) => {
                        terminate(&mut child).await;
                        attempt = 0;
                        continue;
                    }
                    Ending::Command(Some(Command::Stop(done))) => {
                        terminate(&mut child).await;
                        state.send_replace(CoreState::Stopped);
                        let _ = done.send(());
                        return;
                    }
                    Ending::Command(None) => {
                        terminate(&mut child).await;
                        state.send_replace(CoreState::Stopped);
                        return;
                    }
                }
            }
            Err(reason) => reason,
        };
        attempt += 1;
        tracing::warn!(attempt, %reason, "managed core stopped unexpectedly");
        let next = match attempt > MAX_ATTEMPTS {
            true => {
                state.send_replace(CoreState::Failed { reason });
                commands.recv().await
            }
            false => {
                let after = Duration::from_secs(1 << (attempt - 1).min(4));
                state.send_replace(CoreState::Restarting {
                    attempt,
                    after,
                    reason,
                });
                tokio::select! {
                    () = tokio::time::sleep(after) => Some(Command::Restart),
                    command = commands.recv() => command,
                }
            }
        };
        match next {
            Some(Command::Restart) => {
                attempt = match attempt > MAX_ATTEMPTS {
                    true => 0,
                    false => attempt,
                };
            }
            Some(Command::Stop(done)) => {
                state.send_replace(CoreState::Stopped);
                let _ = done.send(());
                return;
            }
            None => {
                state.send_replace(CoreState::Stopped);
                return;
            }
        }
    }
}

/// Spawn the core and wait until its controller answers; on failure the reason names the cause.
#[tracing::instrument(level = "debug", skip_all, fields(binary = %launch.binary.display()))]
async fn start(launch: &Launch, output: &OutputRing) -> Result<(Child, String), String> {
    std::net::TcpListener::bind(("127.0.0.1", launch.mixed_port))
        .map_err(|error| format!("port {} is not available: {error}", launch.mixed_port))?;
    match std::fs::remove_file(&launch.socket) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("stale controller socket: {error}")),
    }
    let mut child = Process::new(&launch.binary)
        .arg("-d")
        .arg(&launch.home)
        .arg("-f")
        .arg(&launch.config)
        .arg("-ext-ctl-unix")
        .arg(&launch.socket)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| format!("could not run {}: {error}", launch.binary.display()))?;
    if let Some(pipe) = child.stdout.take() {
        output.drain(pipe);
    }
    if let Some(pipe) = child.stderr.take() {
        output.drain(pipe);
    }
    let deadline = Instant::now() + READY_WITHIN;
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            return Err(format!("mihomo exited ({status})\n{}", output.tail(5)));
        }
        // mihomo answers on its controller before it has applied its config, and it applies
        // rules and proxies before opening its listeners: the configured mixed port showing up
        // in `/configs` is the first sign the config is in place.
        let loaded = match launch.client.version().await {
            Ok(version) => match launch.client.configs().await {
                Ok(configs) if configs.mixed_port == launch.mixed_port => Ok(version.version),
                Ok(configs) => Err(format!(
                    "the config was not applied (mixed port {} instead of {})",
                    configs.mixed_port, launch.mixed_port
                )),
                Err(error) => Err(error.to_string()),
            },
            Err(error) => Err(error.to_string()),
        };
        match loaded {
            Ok(version) => return Ok((child, version)),
            Err(error) if Instant::now() >= deadline => {
                terminate(&mut child).await;
                return Err(format!(
                    "mihomo was not ready within {READY_WITHIN:?}: {error}"
                ));
            }
            Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
        }
    }
}

/// Ask the core to exit, then kill it if it is still running after the grace period.
async fn terminate(child: &mut Child) {
    let pid = child
        .id()
        .and_then(|id| i32::try_from(id).ok())
        .map(Pid::from_raw);
    if let Some(Ok(())) = pid.map(|pid| signal::kill(pid, signal::Signal::SIGTERM)) {
        match tokio::time::timeout(STOP_GRACE, child.wait()).await {
            Ok(_) => return,
            Err(_) => tracing::warn!("mihomo ignored SIGTERM; killing it"),
        }
    }
    let _ = child.kill().await;
}
