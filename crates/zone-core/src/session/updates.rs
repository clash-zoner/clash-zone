//! Scheduled profile updates, and the backoff for those that fail.

use std::{
    collections::HashMap,
    time::{Duration, SystemTime},
};

use super::Session;
use crate::{
    Critical,
    events::CoreEvent,
    profiles::{ProfileId, ProfileIndex},
};

const FIRST_RETRY: Duration = Duration::from_secs(5 * 60);
const MAX_RETRY: Duration = Duration::from_secs(6 * 60 * 60);

impl Session {
    /// The subscriptions [`Session::update_due_profiles`] fetches at `now`: those that are due and
    /// not backing off from a recent failure.
    pub fn due_profiles(&self, now: SystemTime) -> Vec<ProfileId> {
        self.retries.ready(&self.profiles.index(), now)
    }

    /// Fetch every subscription that is due and not backing off from a recent failure; the
    /// reload that a new content of the active profile brings is `critical`
    /// ([`Session::update_profile`]).
    pub async fn update_due_profiles(
        &mut self,
        now: SystemTime,
        critical: &Critical,
    ) -> Vec<CoreEvent> {
        let mut happened = Vec::new();
        for id in self.due_profiles(now) {
            let event = match self.update_profile(&id, critical).await {
                Ok(_) => {
                    self.retries.succeeded(&id);
                    CoreEvent::ProfileUpdated { id }
                }
                Err(error) => {
                    self.retries.failed(&id, now);
                    CoreEvent::ProfileUpdateFailed {
                        id,
                        reason: error.to_string(),
                    }
                }
            };
            let _ = self.events.send(event.clone());
            happened.push(event);
        }
        happened
    }

    /// How long until [`Session::update_due_profiles`] has something to do.
    pub fn next_profile_update(&self, now: SystemTime) -> Option<Duration> {
        self.retries.next_wakeup(&self.profiles.index(), now)
    }
}

/// Failed updates per profile, so a broken subscription is not refetched in a tight loop.
#[derive(Debug, Default)]
pub(super) struct Retries(HashMap<ProfileId, Failure>);

#[derive(Debug, Clone, Copy)]
struct Failure {
    count: u32,
    at: SystemTime,
}

impl Failure {
    /// 5 minutes after the first failure, doubling up to 6 hours.
    fn retry_at(self) -> SystemTime {
        let wait = FIRST_RETRY
            .saturating_mul(1 << self.count.saturating_sub(1).min(16))
            .min(MAX_RETRY);
        self.at + wait
    }
}

impl Retries {
    pub(super) fn failed(&mut self, id: &ProfileId, now: SystemTime) {
        let count = self.0.get(id).map_or(0, |failure| failure.count) + 1;
        self.0.insert(id.clone(), Failure { count, at: now });
    }

    pub(super) fn succeeded(&mut self, id: &ProfileId) {
        self.0.remove(id);
    }

    /// Due profiles whose last failure, if any, has waited out its backoff.
    pub(super) fn ready(&self, index: &ProfileIndex, now: SystemTime) -> Vec<ProfileId> {
        index
            .due(now)
            .into_iter()
            .filter(|id| {
                self.0
                    .get(id)
                    .is_none_or(|failure| failure.retry_at() <= now)
            })
            .collect()
    }

    /// How long until the next profile should be fetched: a due profile still in backoff waits
    /// for its retry, the others for their schedule.
    pub(super) fn next_wakeup(&self, index: &ProfileIndex, now: SystemTime) -> Option<Duration> {
        let due = index.due(now);
        let backing_off = due
            .iter()
            .filter_map(|id| self.0.get(id))
            .map(|failure| failure.retry_at().duration_since(now).unwrap_or_default());
        let free_to_run = due.iter().any(|id| !self.0.contains_key(id));
        let scheduled = ProfileIndex {
            active: index.active.clone(),
            profiles: index
                .profiles
                .iter()
                .filter(|profile| !due.contains(&profile.id))
                .cloned()
                .collect(),
        }
        .next_wakeup(now);
        match free_to_run {
            true => Some(Duration::ZERO),
            false => backing_off.chain(scheduled).min(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profiles::{Profile, ProfileSource, UpdatePolicy};

    fn remote(updated_at: u64, minutes: u32) -> Profile {
        Profile {
            id: ProfileId::generate().unwrap(),
            name: "sub".into(),
            updated_at,
            web_page: None,
            source: ProfileSource::Remote {
                url: "https://example.com/sub".into(),
                update: UpdatePolicy::Every { minutes },
            },
            usage: None,
        }
    }

    #[test]
    fn failures_back_off_and_success_clears_them() {
        let start = SystemTime::UNIX_EPOCH + Duration::from_secs(10_000);
        let failing = remote(0, 60);
        let later = remote(9_000, 60);
        let index = ProfileIndex {
            active: None,
            profiles: vec![failing.clone(), later.clone()],
        };
        let mut retries = Retries::default();
        let first = (
            retries.ready(&index, start),
            retries.next_wakeup(&index, start),
        );
        retries.failed(&failing.id, start);
        let after_one = (
            retries.ready(&index, start),
            retries.next_wakeup(&index, start),
        );
        retries.failed(&failing.id, start);
        let after_two = retries.next_wakeup(&index, start);
        let past_backoff = start + Duration::from_secs(10 * 60);
        let retried = retries.ready(&index, past_backoff);
        retries.succeeded(&failing.id);
        assert_eq!(
            (
                first,
                after_one,
                after_two,
                retried,
                retries.ready(&index, start)
            ),
            (
                (vec![failing.id.clone()], Some(Duration::ZERO)),
                (Vec::new(), Some(Duration::from_secs(5 * 60))),
                Some(Duration::from_secs(10 * 60)),
                vec![failing.id.clone()],
                vec![failing.id],
            )
        );
    }
}
