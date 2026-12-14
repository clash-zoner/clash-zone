//! The bridge between the window and the core: a worker thread with its own tokio runtime that
//! owns the session, and the channels the two sides talk over.

mod autostart;
mod backup;
mod change;
mod core_download;
mod core_events;
mod delay;
mod feeds;
mod handle;
mod hotkeys;
#[cfg(target_os = "macos")]
pub(crate) use hotkeys::Action as Shortcut;
#[cfg(target_os = "linux")]
mod portal;
mod protocol;
mod replies;
mod schedule;
mod shortcuts;
#[cfg(target_os = "macos")]
pub(crate) use shortcuts::Registered;
pub(crate) use shortcuts::Unbound;
mod stats;
mod stop;
mod tap;
#[cfg(test)]
mod tests;
mod tray;
mod unlock;
mod worker;

use std::{
    sync::mpsc::{self as std_mpsc, RecvTimeoutError},
    thread::JoinHandle,
    time::{Duration, Instant},
};

use tokio::sync::{
    mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
    watch,
};
use zone_core::{AppPaths, DesktopIntegration, Instance, InstanceMessage};

pub use change::SettingsChange;
pub use protocol::{
    Afterwards, Command, Data, DelayTarget, DownloadState, EditTarget, Event, Feed, Remedy,
    Severity, WindowRequest,
};

use stop::{Lifecycle, StopRequests};
use tray::Tray;
use worker::Inbox;

/// How long an abandoned worker's runtime gets to end its tasks; see [`Lifecycle::Abandoned`].
const ABANDON_GRACE: Duration = Duration::from_secs(1);

/// Sends commands to the worker, and asks it to stop. Cheap to clone; never blocks.
#[derive(Debug, Clone)]
pub struct Commands {
    commands: UnboundedSender<Command>,
    lifecycle: watch::Sender<Lifecycle>,
}

impl Commands {
    pub fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }

    /// Ask the worker to stop: it lets a critical step finish, restores the system proxy, stops
    /// a managed core and then reports [`Event::Stopped`]. Asking again changes nothing.
    pub fn stop(&self) {
        self.lifecycle.send_if_modified(|now| match now {
            Lifecycle::Running => {
                *now = Lifecycle::Stopping;
                true
            }
            Lifecycle::Stopping | Lifecycle::Abandoned => false,
        });
    }

    /// A sender whose commands a test reads back instead of a worker.
    #[cfg(test)]
    pub fn detached() -> (Self, UnboundedReceiver<Command>) {
        let (commands, receiver) = unbounded_channel();
        let (lifecycle, _) = watch::channel(Lifecycle::Running);
        (
            Self {
                commands,
                lifecycle,
            },
            receiver,
        )
    }

    /// Whether the worker was asked to stop.
    #[cfg(test)]
    pub fn stopping(&self) -> bool {
        *self.lifecycle.borrow() != Lifecycle::Running
    }
}

/// The running worker thread.
pub struct BridgeThread {
    commands: Commands,
    /// Disconnected once the thread has ended, and its runtime with every task in it.
    ended: std_mpsc::Receiver<()>,
    thread: Option<JoinHandle<()>>,
}

/// What starting the bridge found.
pub enum Started {
    Running(BridgeThread, UnboundedReceiver<Event>),
    /// Another clash-zone already runs in this home; it was handed this launch's request.
    AlreadyRunning,
}

/// Which instance in the home the worker's thread turned out to be.
enum Claim {
    Primary,
    Secondary,
}

/// Start the worker. It takes the single-instance lock first, inside its own runtime, because the
/// instance socket belongs to the runtime that opens it.
///
/// `request` is what this launch asks of the app. An app already running in the home is handed
/// it. Otherwise the window opens as the app starts whatever was asked, and a link is also queued
/// for the worker, which imports it once the core has started.
pub fn start(
    paths: AppPaths,
    desktop: DesktopIntegration,
    request: InstanceMessage,
) -> Result<Started, String> {
    let (command_sender, commands) = unbounded_channel();
    let (lifecycle, stop_requests) = watch::channel(Lifecycle::Running);
    let abandon = lifecycle.subscribe();
    let (event_sender, events) = unbounded_channel();
    let (ready_sender, ready) = std_mpsc::channel::<Result<Claim, String>>();
    let (ending, ended) = std_mpsc::channel::<()>();
    let tray_commands = command_sender.clone();
    let handed = request.clone();
    let thread = std::thread::Builder::new()
        .name("zone-worker".into())
        .spawn(move || {
            // Dropped last, once the runtime has ended.
            let _ending = ending;
            let not_started = ready_sender.clone();
            let work = async move {
                match Instance::acquire(&paths).await {
                    Ok(Instance::Primary(instance)) => {
                        let _ = ready_sender.send(Ok(Claim::Primary));
                        let inbox = Inbox {
                            commands,
                            requeue: tray_commands.clone(),
                            stops: StopRequests::new(stop_requests, event_sender.clone()),
                        };
                        let tray = Tray::start(tray_commands, event_sender.clone()).await;
                        worker::run(paths, desktop, instance, tray, inbox, event_sender).await;
                    }
                    Ok(Instance::Secondary) => {
                        let sent = Instance::send(&paths, handed)
                            .await
                            .map(|()| Claim::Secondary)
                            .map_err(|error| {
                                format!("could not hand this to the running clash-zone: {error}")
                            });
                        let _ = ready_sender.send(sent);
                    }
                    Err(error) => {
                        let _ = ready_sender.send(Err(error.to_string()));
                    }
                }
            };
            if let Err(error) = run_until_abandoned(work, abandon) {
                let _ = not_started.send(Err(error.to_string()));
            }
        })
        .map_err(|error| error.to_string())?;
    match ready.recv() {
        Ok(Ok(Claim::Primary)) => {
            let commands = Commands {
                commands: command_sender,
                lifecycle,
            };
            match request {
                InstanceMessage::OpenUrl(link) => commands.send(Command::OpenLink(link)),
                InstanceMessage::Show | InstanceMessage::ToggleWindow => {}
            }
            Ok(Started::Running(
                BridgeThread {
                    commands,
                    ended,
                    thread: Some(thread),
                },
                events,
            ))
        }
        Ok(Ok(Claim::Secondary)) => {
            let _ = thread.join();
            Ok(Started::AlreadyRunning)
        }
        Ok(Err(error)) => Err(error),
        Err(_) => Err("the worker thread stopped before starting".into()),
    }
}

/// Run `work` on a runtime of its own on this thread, until it ends or the window abandons it;
/// then end every task left, within [`ABANDON_GRACE`]. A task that owns a managed core kills it
/// as it ends, so an abandoned worker leaves no core running.
fn run_until_abandoned(
    work: impl Future<Output = ()>,
    mut abandon: watch::Receiver<Lifecycle>,
) -> std::io::Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    runtime.block_on(async {
        tokio::select! {
            () = work => {}
            Ok(_) = abandon.wait_for(|now| *now == Lifecycle::Abandoned) => {
                tracing::warn!("abandoned the worker; ending its tasks and a managed core");
            }
        }
    });
    // Bounded: a blocking call that never returns must not keep the app from quitting.
    runtime.shutdown_timeout(ABANDON_GRACE);
    Ok(())
}

impl BridgeThread {
    pub fn commands(&self) -> Commands {
        self.commands.clone()
    }

    /// The last resort of a quit the app did not start itself, which ends the process once the
    /// quit handlers return: ask the worker to stop and wait for it, blocking, for most of
    /// `deadline`. A worker still busy then is abandoned ([`Lifecycle::Abandoned`]), so that no
    /// managed core outlives the app, and the rest of `deadline` (twice [`ABANDON_GRACE`], or
    /// half of it if that is less) is for its runtime to end. The whole wait keeps to `deadline`.
    ///
    /// A quit the app started waits for [`Event::Stopped`] before it quits (see
    /// `Shell::quit`), so this finds the worker ended and returns at once.
    pub fn stop_within(&mut self, deadline: Duration) {
        let until = Instant::now() + deadline;
        let abandoning = (ABANDON_GRACE * 2).min(deadline / 2);
        self.commands.stop();
        let ended = |by: Instant| match self
            .ended
            .recv_timeout(by.saturating_duration_since(Instant::now()))
        {
            Ok(()) | Err(RecvTimeoutError::Disconnected) => true,
            Err(RecvTimeoutError::Timeout) => false,
        };
        let ended = match ended(until - abandoning) {
            true => true,
            false => {
                tracing::warn!(?deadline, "the worker did not stop in time; abandoning it");
                self.commands.lifecycle.send_replace(Lifecycle::Abandoned);
                ended(until)
            }
        };
        match (ended, self.thread.take()) {
            (true, Some(thread)) => {
                let _ = thread.join();
            }
            (false, Some(_)) => tracing::warn!("the abandoned worker did not end"),
            (true | false, None) => {}
        }
    }
}
