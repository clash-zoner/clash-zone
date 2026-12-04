//! The bridge between the window and the core: a worker thread with its own tokio runtime that
//! owns the session, and the channels the two sides talk over.

mod autostart;
mod delay;
mod feeds;
mod handle;
mod hotkeys;
#[cfg(target_os = "macos")]
pub(crate) use hotkeys::Action as Shortcut;
mod protocol;
mod replies;
mod schedule;
mod stop;
#[cfg(test)]
mod tests;
mod tray;
mod worker;

use std::{
    thread::JoinHandle,
    time::{Duration, Instant},
};

use tokio::sync::{
    mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
    watch,
};
use zone_core::{AppPaths, DesktopIntegration, Instance, InstanceMessage};

pub use protocol::{Command, Data, DelayTarget, EditTarget, Event, Feed, Severity, WindowRequest};

use stop::Lifecycle;
use tray::Tray;
use worker::Inbox;

/// How long quitting waits for the worker to restore the system proxy and stop the core. The
/// worker drops slow work to stop, so this is only reached when stopping the core itself hangs.
const STOP_DEADLINE: Duration = Duration::from_secs(8);

/// Sends commands to the worker. Cheap to clone; sending never blocks.
#[derive(Debug, Clone)]
pub struct Commands(UnboundedSender<Command>);

impl Commands {
    pub fn send(&self, command: Command) {
        let _ = self.0.send(command);
    }

    /// A sender whose commands a test reads back instead of a worker.
    #[cfg(test)]
    pub fn detached() -> (Self, UnboundedReceiver<Command>) {
        let (sender, receiver) = unbounded_channel();
        (Self(sender), receiver)
    }
}

/// The running worker thread.
pub struct BridgeThread {
    commands: Commands,
    lifecycle: watch::Sender<Lifecycle>,
    thread: Option<JoinHandle<()>>,
}

/// What starting the bridge found.
pub enum Started {
    Running(BridgeThread, UnboundedReceiver<Event>),
    /// Another clash-zone already runs in this home; it was asked to show its window.
    AlreadyRunning,
}

/// Start the worker. It takes the single-instance lock first, inside its own runtime, because the
/// instance socket belongs to the runtime that opens it.
pub fn start(paths: AppPaths, desktop: DesktopIntegration) -> Result<Started, String> {
    let (command_sender, commands) = unbounded_channel();
    let (lifecycle, stop_requests) = watch::channel(Lifecycle::Running);
    let (event_sender, events) = unbounded_channel();
    let (ready_sender, ready) = std::sync::mpsc::channel::<Result<bool, String>>();
    let tray_commands = command_sender.clone();
    let thread = std::thread::Builder::new()
        .name("zone-worker".into())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(error) => {
                    let _ = ready_sender.send(Err(error.to_string()));
                    return;
                }
            };
            runtime.block_on(async move {
                match Instance::acquire(&paths).await {
                    Ok(Instance::Primary(instance)) => {
                        let _ = ready_sender.send(Ok(true));
                        let inbox = Inbox {
                            commands,
                            requeue: tray_commands.clone(),
                            lifecycle: stop_requests,
                        };
                        let tray = Tray::start(tray_commands, event_sender.clone()).await;
                        worker::run(paths, desktop, instance, tray, inbox, event_sender).await;
                    }
                    Ok(Instance::Secondary) => {
                        let _ = Instance::send(&paths, InstanceMessage::Show).await;
                        let _ = ready_sender.send(Ok(false));
                    }
                    Err(error) => {
                        let _ = ready_sender.send(Err(error.to_string()));
                    }
                }
            });
        })
        .map_err(|error| error.to_string())?;
    match ready.recv() {
        Ok(Ok(true)) => Ok(Started::Running(
            BridgeThread {
                commands: Commands(command_sender),
                lifecycle,
                thread: Some(thread),
            },
            events,
        )),
        Ok(Ok(false)) => {
            let _ = thread.join();
            Ok(Started::AlreadyRunning)
        }
        Ok(Err(error)) => Err(error),
        Err(_) => Err("the worker thread stopped before starting".into()),
    }
}

impl BridgeThread {
    pub fn commands(&self) -> Commands {
        self.commands.clone()
    }

    /// Ask the worker to stop (it restores the system proxy and stops a managed core) and wait
    /// for it, up to a deadline so a stuck core cannot keep the app from quitting.
    pub fn stop(&mut self) {
        let _ = self.lifecycle.send(Lifecycle::Stopping);
        if let Some(thread) = self.thread.take() {
            let deadline = Instant::now() + STOP_DEADLINE;
            while !thread.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
            match thread.is_finished() {
                true => {
                    let _ = thread.join();
                }
                false => tracing::warn!("the worker did not stop in time"),
            }
        }
    }
}
