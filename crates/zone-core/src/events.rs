//! Typed state the core publishes to the UI.

use std::time::Duration;

use crate::profiles::ProfileId;

/// What the core process is doing, as published by the supervisor's `watch` channel.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum CoreState {
    #[default]
    Stopped,
    Starting,
    /// A managed core answers on its controller.
    Running {
        version: String,
    },
    /// An external core answers; the app does not own its process.
    Attached {
        version: String,
    },
    /// The managed core stopped unexpectedly (`reason`) and starts again after `after`.
    Restarting {
        attempt: u32,
        after: Duration,
        reason: String,
    },
    /// The core could not be started or reached; `reason` is shown to the user.
    Failed {
        reason: String,
    },
}

/// Things that happen in the background, broadcast by the session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoreEvent {
    /// A scheduled update fetched a profile again.
    ProfileUpdated { id: ProfileId },
    /// A scheduled update failed; it is retried with backoff.
    ProfileUpdateFailed { id: ProfileId, reason: String },
    /// Something the user should see that did not come from their own action, such as a
    /// leftover system proxy restored after a crash.
    Notice { message: String },
}
