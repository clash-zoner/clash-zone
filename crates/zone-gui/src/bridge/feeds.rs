//! Realtime streams the window subscribed to, forwarded as events.

use std::{collections::HashMap, time::Duration};

use futures_util::{Stream, StreamExt};
use mihomo_client::Client;
use tokio::{sync::mpsc::UnboundedSender, task::JoinHandle};

use super::protocol::{Event, Feed};

/// How often log lines are handed to the window, in one batch each time.
const LOG_BATCH: Duration = Duration::from_millis(100);
/// How often mihomo pushes a connection snapshot.
const CONNECTIONS_EVERY: Duration = Duration::from_secs(1);

/// The running feeds, each a task that ends when aborted.
#[derive(Debug, Default)]
pub(super) struct Feeds(HashMap<Feed, JoinHandle<()>>);

impl Feeds {
    pub(super) fn start(&mut self, feed: Feed, client: &Client, events: &UnboundedSender<Event>) {
        if self.0.contains_key(&feed) {
            return;
        }
        let events = events.clone();
        let task = match feed {
            Feed::Traffic => tokio::spawn(forward(feed, client.traffic(), events, Event::Traffic)),
            Feed::Memory => tokio::spawn(forward(feed, client.memory(), events, Event::Memory)),
            Feed::Connections => tokio::spawn(forward(
                feed,
                client.connection_updates(CONNECTIONS_EVERY),
                events,
                |snapshot| Event::Connections(Box::new(snapshot)),
            )),
            Feed::Logs(level) => tokio::spawn(batch_logs(feed, client.logs(level), events)),
        };
        self.0.insert(feed, task);
    }

    pub(super) fn stop(&mut self, feed: Feed) {
        if let Some(task) = self.0.remove(&feed) {
            task.abort();
        }
    }

    /// Point every running feed at a new client, after the core was relaunched.
    pub(super) fn restart_all(&mut self, client: &Client, events: &UnboundedSender<Event>) {
        let running: Vec<Feed> = self.0.keys().copied().collect();
        running.into_iter().for_each(|feed| {
            self.stop(feed);
            self.start(feed, client, events);
        });
    }

    pub(super) fn stop_all(&mut self) {
        self.0.drain().for_each(|(_, task)| task.abort());
    }
}

async fn forward<T>(
    feed: Feed,
    stream: impl Stream<Item = mihomo_client::Result<T>> + Send + 'static,
    events: UnboundedSender<Event>,
    into: impl Fn(T) -> Event,
) {
    let mut stream = Box::pin(stream);
    while let Some(item) = stream.next().await {
        let event = match item {
            Ok(item) => into(item),
            Err(_) => Event::FeedLost(feed),
        };
        if events.send(event).is_err() {
            return;
        }
    }
}

/// Logs can arrive hundreds a second; they reach the window in batches.
async fn batch_logs(
    feed: Feed,
    stream: impl Stream<Item = mihomo_client::Result<mihomo_client::LogLine>> + Send + 'static,
    events: UnboundedSender<Event>,
) {
    let mut stream = Box::pin(stream);
    let mut tick = tokio::time::interval(LOG_BATCH);
    let mut batch = Vec::new();
    loop {
        tokio::select! {
            item = stream.next() => match item {
                Some(Ok(line)) => batch.push(line),
                Some(Err(_)) => {
                    if events.send(Event::FeedLost(feed)).is_err() {
                        return;
                    }
                }
                None => return,
            },
            _ = tick.tick() => {
                if !batch.is_empty() && events.send(Event::Logs(std::mem::take(&mut batch))).is_err() {
                    return;
                }
            }
        }
    }
}
