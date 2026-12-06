//! Steps a stop must let finish.

use std::sync::Arc;

use tokio::sync::{Mutex, OwnedMutexGuard};

/// Steps that must not be abandoned half-way: starting a session, stopping one, and anything that
/// may relaunch the core, hand it a config or change the desktop's proxy. Dropped in the middle,
/// they could leave a core that nothing stops, a desktop proxy that nothing restores, or a profile
/// active that the core refused.
///
/// Whoever runs a session drops what it is doing at its next await when it stops, and first waits
/// for the critical step in progress, holding the guard so no other starts. The steps that also
/// wait on the network for long, such as fetching a subscription, hold it only for their part that
/// changes the core ([`crate::Session::update_profile`]).
#[derive(Debug, Clone, Default)]
pub struct Critical(Arc<Mutex<()>>);

impl Critical {
    /// Resolves once no critical step runs; until the guard is dropped, no other can start.
    pub fn enter(&self) -> impl Future<Output = OwnedMutexGuard<()>> + Send + use<> {
        Arc::clone(&self.0).lock_owned()
    }
}
