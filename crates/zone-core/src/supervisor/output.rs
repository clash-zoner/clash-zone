use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, PoisonError},
};

use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};

/// How many lines of core output are kept for error messages and the log view.
const CAPACITY: usize = 500;

/// The most recent lines a managed core wrote to stdout and stderr.
#[derive(Debug, Clone, Default)]
pub(crate) struct OutputRing(Arc<Mutex<VecDeque<String>>>);

impl OutputRing {
    pub(crate) fn snapshot(&self) -> Vec<String> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .cloned()
            .collect()
    }

    /// The last `count` lines joined for an error message.
    pub(crate) fn tail(&self, count: usize) -> String {
        let lines = self.snapshot();
        lines[lines.len().saturating_sub(count)..].join("\n")
    }

    /// Copy every line of `pipe` into the ring until it closes. A core whose pipes are not
    /// drained blocks once the pipe buffer fills.
    pub(crate) fn drain(&self, pipe: impl AsyncRead + Unpin + Send + 'static) {
        let ring = self.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(pipe).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                tracing::debug!(target: "mihomo", "{line}");
                let mut kept = ring.0.lock().unwrap_or_else(PoisonError::into_inner);
                if kept.len() == CAPACITY {
                    kept.pop_front();
                }
                kept.push_back(line);
            }
        });
    }
}
