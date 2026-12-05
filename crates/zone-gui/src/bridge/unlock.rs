//! Unlock checks, run through the current core and counted while they run: a check on a chosen
//! node goes through the unlock group, so the worker keeps that group's node until every check
//! has ended, and the window shows the choice as unavailable meanwhile.

use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::mpsc::UnboundedSender;
use zone_core::{UnlockCache, UnlockError, UnlockProbe, UnlockRoute, UnlockRunner, UnlockService};

use super::{
    protocol::{Event, Severity},
    worker::Worker,
};

/// How many unlock checks run. The window hears every change of the count.
#[derive(Clone)]
pub(super) struct UnlockChecks {
    running: Arc<Mutex<usize>>,
    events: UnboundedSender<Event>,
}

/// One check, counted until it is dropped.
struct Running(UnlockChecks);

impl UnlockChecks {
    pub(super) fn new(events: UnboundedSender<Event>) -> Self {
        Self {
            running: Arc::default(),
            events,
        }
    }

    /// Whether a check runs now.
    pub(super) fn any(&self) -> bool {
        *self.running.lock().unwrap_or_else(PoisonError::into_inner) > 0
    }

    /// Count a check until the [`Running`] returned is dropped.
    fn start(&self) -> Running {
        self.change(|running| running + 1);
        Running(self.clone())
    }

    /// Changed and reported under the lock, so the window hears the counts in the order they had.
    fn change(&self, change: impl FnOnce(usize) -> usize) {
        let mut running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
        *running = change(*running);
        let _ = self.events.send(Event::UnlockChecks(*running));
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.0.change(|running| running.saturating_sub(1));
    }
}

impl Worker {
    /// Check `services` through a port of the current core, and report the results only while it
    /// is still the worker's: the answer of a core replaced meanwhile describes another way out.
    /// The check counts as running until its task ends, however it ends.
    pub(super) async fn check_unlock(&self, services: Vec<UnlockService>, route: UnlockRoute) {
        let Some(session) = &self.session else {
            return;
        };
        let running = self.unlock_checks.start();
        let address = session.probe_address(route).await;
        let cache = self.paths.unlock_cache();
        let replies = self.core.replies();
        tokio::spawn(async move {
            let _running = running;
            let checked = match address.map(|address| UnlockProbe::through(&address)) {
                Ok(Ok(probe)) => Ok(UnlockRunner::new(probe).run(&services).await),
                Ok(Err(error)) => Err(error.to_string()),
                Err(error) => Err(error.to_string()),
            };
            // Saved with the earlier results as `UnlockRunner::refresh` would, but only for the
            // current core, so the next visit does not show a replaced one's.
            let _ = replies.record(|| match checked {
                Ok(results) => {
                    let saved = match UnlockCache::load(&cache) {
                        Ok(kept) => Ok(kept),
                        Err(UnlockError::Cache(error)) => {
                            tracing::warn!(%error, "discarding the unreadable unlock cache");
                            Ok(UnlockCache::default())
                        }
                        Err(error) => Err(error),
                    }
                    .and_then(|mut kept| {
                        results
                            .iter()
                            .cloned()
                            .for_each(|result| kept.record(result));
                        kept.save(&cache)
                    });
                    results
                        .into_iter()
                        .map(Event::Unlock)
                        .chain(
                            saved
                                .err()
                                .map(|error| Event::Notice(Severity::Error, error.to_string())),
                        )
                        .collect()
                }
                Err(error) => vec![Event::Notice(Severity::Error, error)],
            });
        });
    }
}
