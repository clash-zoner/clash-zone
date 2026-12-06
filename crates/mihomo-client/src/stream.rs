//! Realtime WebSocket streams (`/traffic`, `/memory`, `/logs`, `/connections`).
//!
//! Each stream reconnects on its own with backoff and ends only when dropped. A disconnect is
//! reported as one `Err` item, so a UI can show that data is stale while the stream retries.

use std::time::Duration;

use futures_util::{Stream, StreamExt, stream::BoxStream};
use serde::de::DeserializeOwned;
use tokio_tungstenite::{
    client_async, connect_async_tls_with_config,
    tungstenite::{
        Message, client::IntoClientRequest, http::HeaderValue, http::header::AUTHORIZATION,
    },
};

use crate::{
    Connections, Endpoint, Error, LogLevel, LogLine, Memory, Result, Traffic, client::Client,
};

const FIRST_RETRY: Duration = Duration::from_millis(500);
const MAX_RETRY: Duration = Duration::from_secs(5);

type Socket = BoxStream<'static, Result<Message, tokio_tungstenite::tungstenite::Error>>;

struct Subscription {
    client: Client,
    path: &'static str,
    query: Vec<(&'static str, String)>,
    socket: Option<Socket>,
    retry: Duration,
}

impl Client {
    /// Upload and download rates, once a second.
    pub fn traffic(&self) -> impl Stream<Item = Result<Traffic>> + Send + 'static {
        self.subscribe("traffic", Vec::new())
    }

    /// The core's memory use, once a second.
    pub fn memory(&self) -> impl Stream<Item = Result<Memory>> + Send + 'static {
        self.subscribe("memory", Vec::new())
    }

    /// Core log lines at `level` and above.
    pub fn logs(&self, level: LogLevel) -> impl Stream<Item = Result<LogLine>> + Send + 'static {
        self.subscribe("logs", vec![("level", level.as_str().to_owned())])
    }

    /// Full connection snapshots every `interval`.
    pub fn connection_updates(
        &self,
        interval: Duration,
    ) -> impl Stream<Item = Result<Connections>> + Send + 'static {
        self.subscribe(
            "connections",
            vec![("interval", interval.as_millis().to_string())],
        )
    }

    fn subscribe<T>(
        &self,
        path: &'static str,
        query: Vec<(&'static str, String)>,
    ) -> impl Stream<Item = Result<T>> + Send + 'static
    where
        T: DeserializeOwned + Send + 'static,
    {
        let start = Subscription {
            client: self.clone(),
            path,
            query,
            socket: None,
            retry: Duration::ZERO,
        };
        futures_util::stream::unfold(start, |mut state| async move {
            loop {
                match state.socket.as_mut() {
                    None => {
                        tokio::time::sleep(state.retry).await;
                        match state.client.connect(state.path, &state.query).await {
                            Ok(socket) => state.socket = Some(socket),
                            Err(error) => {
                                state.retry = backoff(state.retry);
                                return Some((Err(error), state));
                            }
                        }
                    }
                    Some(socket) => {
                        let decoded = match socket.next().await {
                            Some(Ok(Message::Text(text))) => serde_json::from_str(&text),
                            Some(Ok(Message::Binary(bytes))) => serde_json::from_slice(&bytes),
                            Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_))) => {
                                continue;
                            }
                            Some(Ok(Message::Close(_))) | None => {
                                state.socket = None;
                                state.retry = backoff(state.retry);
                                return Some((Err(Error::StreamClosed), state));
                            }
                            Some(Err(error)) => {
                                state.socket = None;
                                state.retry = backoff(state.retry);
                                return Some((Err(error.into()), state));
                            }
                        };
                        state.retry = Duration::ZERO;
                        return Some((decoded.map_err(Error::from), state));
                    }
                }
            }
        })
    }

    #[tracing::instrument(level = "debug", skip(self, query), err(level = "debug"))]
    async fn connect(&self, path: &str, query: &[(&str, String)]) -> Result<Socket> {
        let mut url = self.url(&[path]);
        url.query_pairs_mut().extend_pairs(query);
        let scheme = match url.scheme() {
            "https" => "wss",
            _ => "ws",
        };
        // Both schemes are "special", so switching between them cannot fail.
        let _ = url.set_scheme(scheme);
        let mut request = url.as_str().into_client_request()?;
        if let Some(bearer) = self.bearer() {
            request
                .headers_mut()
                .insert(AUTHORIZATION, HeaderValue::from_str(&bearer)?);
        }
        let limit = self.handshake_limit();
        // One deadline covers the TCP or unix connect, TLS and the upgrade: a controller or proxy
        // that accepts and then stalls in any of them must still reach the retry path.
        tokio::time::timeout(limit, async {
            match self.endpoint() {
                Endpoint::Unix(socket) => {
                    let stream = tokio::net::UnixStream::connect(socket).await?;
                    let (websocket, _) = client_async(request, stream).await?;
                    Ok(websocket.boxed())
                }
                Endpoint::Http { .. } => {
                    let (websocket, _) =
                        connect_async_tls_with_config(request, None, false, self.tls()).await?;
                    Ok(websocket.boxed())
                }
            }
        })
        .await
        .unwrap_or(Err(Error::HandshakeTimeout(limit)))
    }
}

/// The wait before the next reconnect: 500 ms, doubling up to 5 s.
fn backoff(previous: Duration) -> Duration {
    (previous * 2).clamp(FIRST_RETRY, MAX_RETRY)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: Duration = Duration::from_millis(200);

    /// Two items from a traffic feed, each bounded well above the handshake limit and backoff, so
    /// a feed that never answers fails the test instead of hanging it.
    async fn first_two(client: &Client) -> Vec<Result<Traffic>> {
        let mut feed = Box::pin(client.traffic());
        let mut items = Vec::new();
        for _ in 0..2 {
            let item = tokio::time::timeout(Duration::from_secs(10), feed.next())
                .await
                .expect("the stream yields within 10 s")
                .expect("the stream never ends");
            items.push(item);
        }
        items
    }

    fn timed_out(item: &Result<Traffic>) -> bool {
        matches!(item, Err(Error::HandshakeTimeout(limit)) if *limit == LIMIT)
    }

    #[tokio::test]
    async fn a_stalled_http_upgrade_times_out_and_is_retried() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let acceptor = tokio::spawn(async move {
            let mut held = Vec::new();
            loop {
                held.push(listener.accept().await.unwrap());
            }
        });
        let client = Client::with_handshake_limit(
            Endpoint::Http {
                base: base.parse().unwrap(),
                secret: None,
            },
            LIMIT,
        )
        .unwrap();
        let items = first_two(&client).await;
        acceptor.abort();
        assert!(items.iter().all(timed_out), "{items:?}");
    }

    #[tokio::test]
    async fn a_stalled_unix_upgrade_times_out_and_is_retried() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("controller.sock");
        let listener = tokio::net::UnixListener::bind(&path).unwrap();
        let acceptor = tokio::spawn(async move {
            let mut held = Vec::new();
            loop {
                held.push(listener.accept().await.unwrap());
            }
        });
        let client = Client::with_handshake_limit(Endpoint::Unix(path), LIMIT).unwrap();
        let items = first_two(&client).await;
        acceptor.abort();
        assert!(items.iter().all(timed_out), "{items:?}");
    }
}
