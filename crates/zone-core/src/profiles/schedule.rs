//! When remote profiles are due for an automatic update. Pure: callers pass the time in.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::{Profile, ProfileId, ProfileIndex, ProfileSource, UpdatePolicy};

impl Profile {
    /// How long until this profile's next automatic update, zero when it is already due, or
    /// `None` when it is never updated automatically.
    fn until_due(&self, now: SystemTime) -> Option<Duration> {
        match &self.source {
            ProfileSource::Remote {
                update: UpdatePolicy::Every { minutes },
                ..
            } if *minutes > 0 => {
                let period = Duration::from_secs(u64::from(*minutes) * 60);
                let due = Duration::from_secs(self.updated_at).saturating_add(period);
                let now = now.duration_since(UNIX_EPOCH).unwrap_or_default();
                Some(due.saturating_sub(now))
            }
            ProfileSource::Remote {
                update: UpdatePolicy::Every { .. } | UpdatePolicy::Manual,
                ..
            }
            | ProfileSource::Local => None,
        }
    }
}

impl ProfileIndex {
    /// The profiles whose automatic update is due at `now`, in index order.
    ///
    /// A profile is due once `updated_at` plus its interval has passed. Only `updated_at` moves it
    /// out of this list, so a failing update stays due: the loop that calls
    /// [`ProfileStore::update`](super::ProfileStore::update) must back off between attempts.
    pub fn due(&self, now: SystemTime) -> Vec<ProfileId> {
        self.profiles
            .iter()
            .filter(|profile| profile.until_due(now).is_some_and(|wait| wait.is_zero()))
            .map(|profile| profile.id.clone())
            .collect()
    }

    /// How long until the soonest automatic update: zero when one is already due, `None` when no
    /// profile is scheduled at all.
    pub fn next_wakeup(&self, now: SystemTime) -> Option<Duration> {
        self.profiles
            .iter()
            .filter_map(|profile| profile.until_due(now))
            .min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(seconds: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(seconds)
    }

    fn profile(id: &str, updated_at: u64, source: ProfileSource) -> Profile {
        Profile {
            id: id.parse().unwrap(),
            name: id.to_owned(),
            updated_at,
            web_page: None,
            source,
            usage: None,
        }
    }

    fn every(minutes: u32) -> ProfileSource {
        ProfileSource::Remote {
            url: "https://example.com/sub".into(),
            update: UpdatePolicy::Every { minutes },
        }
    }

    fn ids(ids: &[&str]) -> Vec<ProfileId> {
        ids.iter().map(|id| id.parse().unwrap()).collect()
    }

    fn index() -> ProfileIndex {
        ProfileIndex {
            active: None,
            profiles: vec![
                profile("hourly", 10_000, every(60)),
                profile("daily", 10_000, every(24 * 60)),
                profile(
                    "manual",
                    0,
                    ProfileSource::Remote {
                        url: "https://example.com/m".into(),
                        update: UpdatePolicy::Manual,
                    },
                ),
                profile("local", 0, ProfileSource::Local),
                profile("never", 0, every(0)),
            ],
        }
    }

    #[test]
    fn nothing_is_due_before_the_interval_passes() {
        assert_eq!(
            (index().due(at(10_000)), index().due(at(13_599))),
            (vec![], vec![])
        );
    }

    #[test]
    fn a_profile_is_due_exactly_when_its_interval_has_passed() {
        let index = index();
        assert_eq!(
            (
                index.due(at(13_600)),
                index.due(at(10_000 + 24 * 3600 - 1)),
                index.due(at(10_000 + 24 * 3600)),
            ),
            (
                ids(&["hourly"]),
                ids(&["hourly"]),
                ids(&["hourly", "daily"])
            )
        );
    }

    #[test]
    fn manual_local_and_zero_minute_profiles_are_never_due() {
        let index = ProfileIndex {
            active: None,
            profiles: index().profiles.split_off(2),
        };
        assert_eq!(
            (index.due(at(u64::MAX / 2)), index.next_wakeup(at(0))),
            (vec![], None)
        );
    }

    #[test]
    fn next_wakeup_is_the_soonest_remaining_time() {
        let index = index();
        assert_eq!(
            (
                index.next_wakeup(at(10_000)),
                index.next_wakeup(at(12_000)),
                index.next_wakeup(at(13_600)),
                index.next_wakeup(at(1_000_000)),
            ),
            (
                Some(Duration::from_secs(3600)),
                Some(Duration::from_secs(1600)),
                Some(Duration::ZERO),
                Some(Duration::ZERO),
            )
        );
    }

    #[test]
    fn a_clock_before_the_epoch_or_an_update_in_the_future_does_not_panic() {
        let future = ProfileIndex {
            active: None,
            profiles: vec![profile("future", u64::MAX, every(60))],
        };
        assert_eq!(
            (
                future.due(at(1_000)),
                future.next_wakeup(UNIX_EPOCH - Duration::from_secs(5)),
            ),
            (vec![], Some(Duration::MAX))
        );
    }
}
