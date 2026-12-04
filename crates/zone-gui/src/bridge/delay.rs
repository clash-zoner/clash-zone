//! Delay tests: every proxy is tested on its own request, and at most [`DELAY_TESTS_AT_ONCE`]
//! run together, however many proxies and groups the window asked for.
//!
//! mihomo's group test (`/group/{name}/delay`) is not used: it tests all of a group's members at
//! once inside mihomo, past any limit set here. Testing the members one by one keeps what that
//! test did for the group's own pick, but not all of it (checked against mihomo 1.19.34):
//!
//! - It tests with the group's own URL, whatever URL it is given; a url-test group picks its node
//!   by the delays measured against that URL. So the members are tested against the group's URL
//!   too, and their results count for the group's pick.
//! - It makes a url-test group pick again at once, while these results count once mihomo's cached
//!   pick expires, about ten seconds later.
//! - It also clears the member a url-test group was fixed to. A test here leaves it fixed: the
//!   window unfixes a group with its own command.

use std::{sync::Arc, time::Duration};

use futures_util::future::join_all;
use mihomo_client::DelayTest;

use super::{
    protocol::{Command, Data, DelayTarget, Event},
    worker::Worker,
};

/// The page a delay test fetches through a proxy, unless the group tested has its own.
const DELAY_URL: &str = "https://www.gstatic.com/generate_204";
const DELAY_TIMEOUT: Duration = Duration::from_secs(5);
/// How many proxies may be tested at once.
pub(super) const DELAY_TESTS_AT_ONCE: usize = 10;

impl Worker {
    /// Test the target's proxies in the background and report a result for every name it
    /// covers, a failure included, so nothing stays shown as being tested.
    ///
    /// The results go out only while the core tested is still the worker's. mihomo also adds
    /// them to each proxy's history, which the worker fetches once all of them are in, so this
    /// snapshot cannot overtake one the worker took after a switch.
    pub(super) fn test_delay(&self, target: DelayTarget) {
        let client = self
            .session
            .as_ref()
            .map(|session| session.client().clone());
        let replies = self.core.replies();
        let requeue = self.requeue.clone();
        let permits = Arc::clone(&self.delay_tests);
        tokio::spawn(async move {
            let (group, names) = match target {
                DelayTarget::Proxy(name) => (None, vec![name]),
                DelayTarget::Group { group, members } => (Some(group), members),
            };
            let Some(client) = client else {
                let at = jiff::Timestamp::now();
                names.into_iter().for_each(|name| {
                    let _ = replies.send(Event::Delay {
                        name,
                        delay: None,
                        at,
                    });
                });
                return;
            };
            let url = match &group {
                Some(group) => client
                    .proxy(group)
                    .await
                    .ok()
                    .and_then(|group| group.test_url),
                None => None,
            };
            let test = DelayTest::new(url.as_deref().unwrap_or(DELAY_URL), DELAY_TIMEOUT);
            join_all(names.into_iter().map(|name| {
                let (client, test, replies, permits) = (&client, &test, &replies, &permits);
                async move {
                    let _permit = permits.acquire().await;
                    let delay = client
                        .proxy_delay(&name, test)
                        .await
                        .ok()
                        .map(|delay| delay.delay);
                    let at = jiff::Timestamp::now();
                    let _ = replies.send(Event::Delay { name, delay, at });
                }
            }))
            .await;
            let _ = requeue.send(Command::Refresh(Data::Proxies));
        });
    }
}
