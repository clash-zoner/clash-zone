//! How the worker stops: what asks it to, and the steps a stop lets finish first.

use std::{sync::Arc, time::Duration};

use futures_util::{
    StreamExt as _,
    stream::{self, BoxStream},
};
use tokio::{
    signal::unix::{SignalKind, signal},
    sync::{Mutex, OwnedMutexGuard, mpsc::UnboundedSender, watch},
    time::Instant,
};

use super::protocol::{Event, WindowRequest};

/// How long the window has to act on the quit a signal asks of it, before the worker stops
/// without it. The window saves its drafts and stops the worker at once, unless its main thread
/// is stuck or its event loop is gone.
pub(super) const SIGNAL_GRACE: Duration = Duration::from_secs(2);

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
///
/// A signal asks the window to quit, and the window saves the drafts it holds before it stops
/// the worker ([`crate::shell::Shell::quit`]); stopped at once, the worker would have drained its
/// queue before that save arrived. The window gets [`SIGNAL_GRACE`] to do so; a second signal,
/// or no window left to ask, stops the worker at once.
pub(super) struct StopRequests {
    lifecycle: watch::Receiver<Lifecycle>,
    /// SIGTERM and SIGINT, one item per signal (tokio merges a burst into one).
    signals: BoxStream<'static, ()>,
    /// Asked to quit when a signal arrives.
    window: UnboundedSender<Event>,
    /// When the worker stops without the window, once a signal came. Kept here, not in the
    /// future of [`StopRequests::arrived`], which a turn that ends first drops.
    stop_at: Option<Instant>,
}

impl StopRequests {
    /// Takes over SIGTERM and SIGINT. Made before the core starts: until then a signal's default
    /// action would end the process at once and leave a just-started core running.
    pub(super) fn new(
        lifecycle: watch::Receiver<Lifecycle>,
        window: UnboundedSender<Event>,
    ) -> Self {
        // Each is taken over here, not when the stream is first polled.
        let signals =
            [SignalKind::terminate(), SignalKind::interrupt()].map(|kind| match signal(kind) {
                Ok(signal) => stream::unfold(signal, |mut signal| async move {
                    signal.recv().await.map(|()| ((), signal))
                })
                .boxed(),
                Err(_) => stream::empty().boxed(),
            });
        Self::with_signals(lifecycle, window, stream::select_all(signals).boxed())
    }

    /// Stop requests with `signals` in place of the process's own.
    pub(super) fn with_signals(
        lifecycle: watch::Receiver<Lifecycle>,
        window: UnboundedSender<Event>,
        signals: BoxStream<'static, ()>,
    ) -> Self {
        Self {
            lifecycle,
            signals,
            window,
            stop_at: None,
        }
    }

    /// Resolves once a stop was asked for and no critical step runs; until the guard is dropped,
    /// no other can start.
    pub(super) async fn arrived(&mut self, critical: &Critical) -> OwnedMutexGuard<()> {
        let Self {
            lifecycle,
            signals,
            window,
            stop_at,
        } = self;
        loop {
            let until = *stop_at;
            tokio::select! {
                _ = lifecycle.wait_for(|now| *now != Lifecycle::Running) => break,
                () = async {
                    match until {
                        Some(until) => tokio::time::sleep_until(until).await,
                        None => std::future::pending().await,
                    }
                } => break,
                Some(()) = signals.next() => {
                    *stop_at = Some(match until {
                        // A second signal: stop now.
                        Some(_) => Instant::now(),
                        None => match window.send(Event::Window(WindowRequest::Quit)) {
                            Ok(()) => Instant::now() + SIGNAL_GRACE,
                            // No window is left to ask.
                            Err(_) => Instant::now(),
                        },
                    });
                }
            }
        }
        critical.enter().await
    }
}
