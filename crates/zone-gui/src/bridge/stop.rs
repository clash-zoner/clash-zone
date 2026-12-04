//! How the worker stops: what asks it to, and the steps a stop lets finish first.

use std::sync::Arc;

use tokio::{
    signal::unix::{Signal, SignalKind, signal},
    sync::{Mutex, OwnedMutexGuard, mpsc::UnboundedSender, watch},
};

use super::protocol::{Event, WindowRequest};

/// Whether the window still wants the worker. [`super::Commands::stop`] moves it on to
/// `Stopping`; [`super::BridgeThread::stop_within`], the last resort of a quit, to `Abandoned`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Lifecycle {
    Running,
    /// Stop: let a critical step finish, restore the system proxy, stop a managed core and
    /// report [`Event::Stopped`].
    Stopping,
    /// Stop at once, whatever runs: the worker's runtime ends with every task in it, and a task
    /// that owns a managed core kills it as it ends (the core is spawned `kill_on_drop`). The
    /// system proxy stays as it is; the next start restores it from its snapshot.
    Abandoned,
}

/// Steps that must not be abandoned half-way: starting a session, stopping one, and anything that
/// may relaunch the core or change the desktop's proxy. Dropped in the middle, they could leave a
/// core that nothing stops, or a desktop proxy that nothing restores.
///
/// A stop waits for the critical step in progress and, holding this, keeps another from starting.
/// Whatever else the worker was doing is dropped at its next await.
#[derive(Debug, Clone, Default)]
pub(super) struct Critical(Arc<Mutex<()>>);

impl Critical {
    /// Resolves once no critical step runs; until the guard is dropped, no other can start.
    pub(super) fn enter(&self) -> impl Future<Output = OwnedMutexGuard<()>> + Send + use<> {
        Arc::clone(&self.0).lock_owned()
    }
}

/// What asks the worker to stop: the window, or a signal, which quits like the tray's Quit so
/// the core stops and the proxy is restored.
pub(super) struct StopRequests {
    lifecycle: watch::Receiver<Lifecycle>,
    terminate: Option<Signal>,
    interrupt: Option<Signal>,
    /// Asked to quit when a signal stops the worker, as the app ends with it.
    window: UnboundedSender<Event>,
}

impl StopRequests {
    /// Takes over SIGTERM and SIGINT. Made before the core starts: until then a signal's default
    /// action would end the process at once and leave a just-started core running.
    pub(super) fn new(
        lifecycle: watch::Receiver<Lifecycle>,
        window: UnboundedSender<Event>,
    ) -> Self {
        Self {
            lifecycle,
            terminate: signal(SignalKind::terminate()).ok(),
            interrupt: signal(SignalKind::interrupt()).ok(),
            window,
        }
    }

    /// Resolves once a stop was asked for and no critical step runs; until the guard is dropped,
    /// no other can start.
    pub(super) async fn arrived(&mut self, critical: &Critical) -> OwnedMutexGuard<()> {
        let Self {
            lifecycle,
            terminate,
            interrupt,
            window,
        } = self;
        tokio::select! {
            _ = lifecycle.wait_for(|now| *now != Lifecycle::Running) => {}
            Some(()) = async { terminate.as_mut()?.recv().await } => {
                let _ = window.send(Event::Window(WindowRequest::Quit));
            }
            Some(()) = async { interrupt.as_mut()?.recv().await } => {
                let _ = window.send(Event::Window(WindowRequest::Quit));
            }
        }
        critical.enter().await
    }
}
