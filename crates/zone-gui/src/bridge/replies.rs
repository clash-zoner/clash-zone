//! Events from background tasks, delivered only while the core they talk to is the worker's.
//!
//! A task that captured a core's client or port (a delay test, a realtime feed, an unlock check,
//! an exit-IP lookup) can still report after the worker moved on to another core: a new session,
//! or settings that relaunched it. What it reports describes the old core, so it must not replace
//! what the window learned from the new one.
//!
//! A core handed another config counts as another core here: a profile activated, removed,
//! updated or reloaded. Delay results are kept by node name, and the new config can have a node
//! of the same name that is another node.
//!
//! A task with more to do than one answer, such as a batch of delay tests waiting for slots, can
//! also stop as soon as its core is replaced rather than finish work no one will hear of.

use tokio::sync::{mpsc::UnboundedSender, watch};

use super::protocol::Event;

/// The worker's count of the cores it followed.
#[derive(Debug)]
pub(super) struct CoreGeneration {
    current: watch::Sender<u64>,
    events: UnboundedSender<Event>,
}

/// A background task's way to the window, open while the core it talks to is the current one.
#[derive(Debug, Clone)]
pub(super) struct CoreReplies {
    generation: u64,
    current: watch::Receiver<u64>,
    events: UnboundedSender<Event>,
}

/// Nothing reached the window: the worker moved to another core, or the window is gone. Either
/// way the task has no one left to tell, and may end.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Unheard;

impl CoreGeneration {
    pub(super) fn new(events: UnboundedSender<Event>) -> Self {
        Self {
            current: watch::Sender::new(0),
            events,
        }
    }

    /// The way to the window for a task that talks to the current core.
    pub(super) fn replies(&self) -> CoreReplies {
        CoreReplies {
            generation: *self.current.borrow(),
            current: self.current.subscribe(),
            events: self.events.clone(),
        }
    }

    /// Move on to another core: tasks that talk to an earlier one fall silent, and the window is
    /// told [`Event::CoreReplaced`], so it stops waiting for their answers.
    ///
    /// Called before the worker leaves a core, that is before the core stops, the session
    /// switches away from it or the core is handed another config, so nothing measured through a
    /// core it is leaving reaches the window.
    pub(super) fn advance(&self) {
        self.current.send_modify(|current| {
            *current = current.wrapping_add(1);
            // Sent under the lock, so an event that passed its check before reaches the window
            // first.
            let _ = self.events.send(Event::CoreReplaced);
        });
    }
}

impl CoreReplies {
    pub(super) fn send(&self, event: Event) -> Result<(), Unheard> {
        self.record(|| vec![event])
    }

    /// Run `record` and send the events it returns, only while the core is the current one. A
    /// switch cannot come between the check and the two, so what `record` keeps elsewhere, such
    /// as a cache on disk, does not take in what an earlier core reported either.
    pub(super) fn record(&self, record: impl FnOnce() -> Vec<Event>) -> Result<(), Unheard> {
        // The read lock on the count, which `advance` takes to write, is held until the end.
        let current = self.current.borrow();
        match *current == self.generation {
            true => record()
                .into_iter()
                .try_for_each(|event| self.events.send(event).map_err(|_| Unheard)),
            false => Err(Unheard),
        }
    }

    /// Done once the worker has moved on from this task's core, or is gone: nothing the task
    /// finds from then on reaches the window, so it may stop.
    pub(super) fn replaced(&self) -> impl Future<Output = ()> + Send + 'static {
        let (generation, mut current) = (self.generation, self.current.clone());
        async move {
            // An error means the worker is gone, which ends the task as well.
            let _ = current.wait_for(|current| *current != generation).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use tokio::sync::mpsc::unbounded_channel;

    use super::*;
    use crate::bridge::Severity;

    #[test]
    fn a_task_of_an_earlier_core_falls_silent_after_the_window_is_told() {
        let (events, mut received) = unbounded_channel();
        let generation = CoreGeneration::new(events);
        let old = generation.replies();
        let notice = |text: &str| Event::Notice(Severity::Info, text.into());
        let before = old.send(notice("before"));
        generation.advance();
        let after = old.send(notice("after"));
        let current = generation.replies().send(notice("current"));
        assert_eq!(
            (
                [before, after, current],
                std::iter::from_fn(|| received.try_recv().ok()).collect::<Vec<_>>(),
            ),
            (
                [Ok(()), Err(Unheard), Ok(())],
                vec![notice("before"), Event::CoreReplaced, notice("current")],
            )
        );
    }
}
