//! An attached core's restart: mihomo replaces its own process in place, and the new process
//! comes back on the config it was started with.

use std::{future::Future, time::Duration};

use futures_util::StreamExt as _;
use mihomo_client::Client;

use super::SupervisorError;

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
    Ok(())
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
