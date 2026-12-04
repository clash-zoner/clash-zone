//! How the worker stops: what asks it to, and the steps a stop lets finish first.

use std::sync::Arc;

use tokio::sync::{Mutex, OwnedMutexGuard};

/// Whether the window still wants the worker; [`super::BridgeThread::stop`] moves it on, once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Lifecycle {
    Running,
    Stopping,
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
