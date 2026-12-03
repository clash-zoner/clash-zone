//! Typed state the core publishes to the UI.

use std::time::Duration;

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
