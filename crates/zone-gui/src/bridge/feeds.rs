//! Realtime streams the window subscribed to, forwarded as events. Connections and the statistics
//! come from the tap, which also runs while the window watches neither (see `bridge::tap`).

use std::{collections::HashMap, time::Duration};

use zone_core::{AppPaths, CoreSource, Switch};

use futures_util::{Stream, StreamExt};
use mihomo_client::Client;
use tokio::task::JoinHandle;

use super::{
    protocol::{Event, Feed},
    replies::CoreReplies,
    tap::Tap,
};

/// How often log lines are handed to the window, in one batch each time.
const LOG_BATCH: Duration = Duration::from_millis(100);

/// The feeds the window asked for, each running or waiting for a core.
///
/// The window counts a feed as asked for once it sent the request, and does not ask again when a
/// core starts later, so the worker keeps the feeds it got with no core running.
#[derive(Debug)]
pub(super) struct Feeds {
    subscriptions: HashMap<Feed, Subscription>,
    pub(super) tap: Tap,
}

#[derive(Debug)]
enum Subscription {
    /// A task that forwards the feed until it is aborted.
    Running(JoinHandle<()>),
    /// Asked for while no core ran; started by [`Feeds::restart_all`] once one does.
    Waiting,
}

impl Feeds {
    pub(super) fn new(paths: &AppPaths) -> Self {
        Self {
            subscriptions: HashMap::new(),
            tap: Tap::new(paths),
        }
    }

    pub(super) fn start(&mut self, feed: Feed, client: &Client, replies: &CoreReplies) {
        match self.subscriptions.get(&feed) {
            Some(Subscription::Running(_)) => return,
            Some(Subscription::Waiting) | None => {}
        }
        let replies = replies.clone();
        let task = match feed {
            Feed::Traffic => tokio::spawn(forward(feed, client.traffic(), replies, Event::Traffic)),
            Feed::Memory => tokio::spawn(forward(feed, client.memory(), replies, Event::Memory)),
            // The tap runs whenever a core does, and serves these at once.
            Feed::Connections | Feed::Stats => {
                self.tap.watch(feed, Switch::On);
                return;
            }
            Feed::Logs(level) => tokio::spawn(batch_logs(feed, client.logs(level), replies)),
        };
        self.subscriptions.insert(feed, Subscription::Running(task));
    }

    /// Keep `feed` for when a core runs, as there is none to start it against now.
    pub(super) fn wait(&mut self, feed: Feed) {
        match feed {
            Feed::Connections | Feed::Stats => self.tap.watch(feed, Switch::On),
            Feed::Traffic | Feed::Memory | Feed::Logs(_) => {
                self.subscriptions
                    .entry(feed)
                    .or_insert(Subscription::Waiting);
            }
        }
    }

    pub(super) fn stop(&mut self, feed: Feed) {
        match (feed, self.subscriptions.remove(&feed)) {
            (Feed::Connections | Feed::Stats, _) => self.tap.watch(feed, Switch::Off),
            (_, Some(Subscription::Running(task))) => task.abort(),
            (_, Some(Subscription::Waiting) | None) => {}
        }
    }

    /// Point every feed asked for, and the tap, at a new client, after the core was relaunched,
    /// first started or handed another config. `source` names the core.
    pub(super) fn restart_all(
        &mut self,
        client: &Client,
        replies: &CoreReplies,
        source: &CoreSource,
    ) {
        let asked_for: Vec<Feed> = self.subscriptions.keys().copied().collect();
        asked_for.into_iter().for_each(|feed| {
            self.stop(feed);
            self.start(feed, client, replies);
        });
        self.tap.start(client, replies, source);
    }

    /// Stop every feed and the tap, writing the traffic totals; nothing here waits.
    pub(super) fn stop_all(&mut self) {
        self.subscriptions
            .drain()
            .for_each(|(_, subscription)| match subscription {
                Subscription::Running(task) => task.abort(),
                Subscription::Waiting => {}
            });
        self.tap.finish();
    }
}

async fn forward<T>(
    feed: Feed,
    stream: impl Stream<Item = mihomo_client::Result<T>> + Send + 'static,
    replies: CoreReplies,
    into: impl Fn(T) -> Event,
) {
    let mut stream = Box::pin(stream);
    while let Some(item) = stream.next().await {
        let event = match item {
            Ok(item) => into(item),
            Err(_) => Event::FeedLost(feed),
        };
        if replies.send(event).is_err() {
            return;
        }
    }
}

/// Logs can arrive hundreds a second; they reach the window in batches.
async fn batch_logs(
    feed: Feed,
    stream: impl Stream<Item = mihomo_client::Result<mihomo_client::LogLine>> + Send + 'static,
    replies: CoreReplies,
) {
    let mut stream = Box::pin(stream);
    let mut tick = tokio::time::interval(LOG_BATCH);
    let mut batch = Vec::new();
    loop {
        tokio::select! {
            item = stream.next() => match item {
                Some(Ok(line)) => batch.push(line),
                Some(Err(_)) => {
                    if replies.send(Event::FeedLost(feed)).is_err() {
                        return;
                    }
                }
                None => return,
            },
            _ = tick.tick() => {
                if !batch.is_empty() && replies.send(Event::Logs(std::mem::take(&mut batch))).is_err() {
                    return;
                }
            }
        }
    }
}
