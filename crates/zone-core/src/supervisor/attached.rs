//! An attached core's restart: mihomo replaces its own process in place, and the new process
//! comes back on the config it was started with. The app asks for one with Restart Core, and
//! notices one it did not ask for, such as systemd's, by following the core ([`follow`]).

use std::{
    future::Future,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use futures_util::StreamExt as _;
use mihomo_client::Client;
use tokio::sync::watch;

use super::SupervisorError;
use crate::events::CoreState;

/// How long the core gets for each step of its restart: going away, then answering again.
const WITHIN: Duration = Duration::from_secs(15);
/// How long a restarted core that answers gets to report a mixed port, before its config counts
/// as one that opens none.
const SETTLE: Duration = Duration::from_secs(2);
/// How often the core is asked again while it does not answer.
const POLL: Duration = Duration::from_millis(50);

/// Ask the core behind `client` to restart, and return once the new process answers, with its
/// config applied as far as `/configs` shows.
///
/// mihomo answers the request, then closes its listeners and replaces its process. A connection
/// stream to the old process, opened before the request, ends with it, so nothing sent after
/// that reaches the old process and is lost with it. The new process answers its controller
/// before it applies its config, and reports no mixed port until it opens its listeners, late in
/// that; it gets [`SETTLE`] to report one. A config handed to it meanwhile waits for its own to be
/// applied, since mihomo applies one config at a time.
pub(super) async fn restart(client: &Client) -> Result<(), SupervisorError> {
    // An interval no restart lasts: after the first snapshot, the next item is the stream's end.
    let mut old = Box::pin(client.connection_updates(Duration::from_secs(3600)));
    match within("answer", old.next()).await? {
        Some(Ok(_)) => {}
        Some(Err(error)) => return Err(error.into()),
        None => return Err(SupervisorError::Start("the core closed its stream".into())),
    }
    client.restart().await?;
    within("go away", async {
        while let Some(Ok(_)) = old.next().await {}
    })
    .await?;
    within("answer again", async {
        loop {
            match client.version().await {
                Ok(_) => break,
                Err(error) => {
                    tracing::debug!(%error, "waiting for the restarted core");
                    tokio::time::sleep(POLL).await;
                }
            }
        }
    })
    .await?;
    settle(client).await;
    Ok(())
}

/// Give a core that just came back [`SETTLE`] to report a mixed port: it answers its controller
/// before it applied its config, and opens its listeners late in that.
async fn settle(client: &Client) {
    let settled = tokio::time::timeout(SETTLE, async {
        loop {
            match client.configs().await {
                Ok(configs) if configs.mixed_port != 0 => break,
                Ok(_) | Err(_) => tokio::time::sleep(POLL).await,
            }
        }
    })
    .await;
    match settled {
        Ok(()) => {}
        Err(_) => tracing::debug!("the restarted core reports no mixed port"),
    }
}

/// `step` of a restart, or [`SupervisorError::Restart`] when it takes longer than [`WITHIN`].
async fn within<T>(
    step: &'static str,
    future: impl Future<Output = T>,
) -> Result<T, SupervisorError> {
    tokio::time::timeout(WITHIN, future)
        .await
        .map_err(|_| SupervisorError::Restart {
            step,
            within: WITHIN.as_secs(),
        })
}

/// Whether an attached core came back from a restart the app did not ask for, and has not been
/// handed its config again since.
#[derive(Debug, Default)]
pub(super) struct Returns {
    /// Set by a restart the app asks for, which follows the core back itself.
    expected: AtomicBool,
    /// Set when the core came back otherwise.
    pending: AtomicBool,
}

impl Returns {
    /// The app is about to restart the core: the return that follows is its own.
    pub(super) fn expect(&self) {
        self.expected.store(true, Ordering::SeqCst);
    }

    /// The restart the app asked for did not happen.
    pub(super) fn not_expected(&self) {
        self.expected.store(false, Ordering::SeqCst);
    }

    /// Whether a return is still to be followed; it is not, once this said so.
    pub(super) fn take(&self) -> bool {
        self.pending.swap(false, Ordering::SeqCst)
    }

    fn came_back(&self) {
        match self.expected.swap(false, Ordering::SeqCst) {
            true => {}
            false => self.pending.store(true, Ordering::SeqCst),
        }
    }
}

/// The connection stream [`follow`] keeps to the core.
#[derive(Debug, Clone, Copy)]
enum Link {
    /// Not connected yet. A controller that never takes the stream, such as one behind a proxy
    /// without WebSockets, stays here: its REST calls work, and it is not taken for gone.
    Connecting,
    Up,
    /// Connected once and lost since: the core's process may be gone.
    Lost,
}

/// Follow the core behind `client` while it is attached, through a connection stream, which ends
/// with the core's process and connects again to the next: `Failed` while it does not answer,
/// `Attached` again once it does and its config is in place, as far as its mixed port shows.
///
/// A payload the app handed the core is lost with the process, and a new one may come back on
/// another mixed port. A return the app did not ask for is marked in `returns` before the state
/// says `Attached`, so whoever follows the state hands the core its config again. A stream that
/// broke without a restart counts as one too: handing the same config again changes nothing.
pub(super) async fn follow(
    client: Client,
    state: watch::Sender<CoreState>,
    returns: std::sync::Arc<Returns>,
) {
    // An interval no core outlasts: after a snapshot at each connect, the next item is the end.
    let mut stream = Box::pin(client.connection_updates(Duration::from_secs(3600)));
    let mut link = Link::Connecting;
    while let Some(item) = stream.next().await {
        match (item, link) {
            (Ok(_), Link::Connecting) => link = Link::Up,
            (Ok(_), Link::Up) | (Err(_), Link::Connecting | Link::Lost) => {}
            (Err(error), Link::Up) => {
                link = Link::Lost;
                state.send_replace(CoreState::Failed {
                    reason: format!("the attached core does not answer: {error}"),
                });
            }
            (Ok(_), Link::Lost) => {
                link = Link::Up;
                settle(&client).await;
                let version = client
                    .version()
                    .await
                    .map(|version| version.version)
                    .unwrap_or_default();
                returns.came_back();
                state.send_replace(CoreState::Attached { version });
            }
        }
    }
}
