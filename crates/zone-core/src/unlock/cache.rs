use std::{
    io,
    path::Path,
    sync::{Mutex, PoisonError},
};

use serde::{Deserialize, Serialize};

use super::{CheckResult, Service, UnlockError};
use crate::atomic::write_atomic;

/// Held from loading the cache to saving it in [`UnlockCache::merge`]: checks of different services
/// that finish at once would each save what they loaded with only their own results, and the
/// last to save would drop the others'. One process runs per home, so a lock in it is enough.
static MERGING: Mutex<()> = Mutex::new(());

/// The latest result of each service, persisted as `unlock.json` so the page can show them
/// before the next run.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct UnlockCache {
    /// At most one result per service, in [`Service::ALL`] order.
    pub results: Vec<CheckResult>,
}

impl UnlockCache {
    /// Read `path`, or an empty cache when it does not exist yet.
    pub fn load(path: &Path) -> Result<Self, UnlockError> {
        match std::fs::read(path) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.into()),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), UnlockError> {
        Ok(write_atomic(path, &serde_json::to_vec_pretty(self)?)?)
    }

    /// Merge `results` into the cache file at `path` and return the merged cache; the results of
    /// other services stay as they were. An unreadable cache file is replaced rather than failing.
    pub fn merge(path: &Path, results: &[CheckResult]) -> Result<Self, UnlockError> {
        let _merging = MERGING.lock().unwrap_or_else(PoisonError::into_inner);
        let mut cache = match Self::load(path) {
            Ok(cache) => cache,
            Err(UnlockError::Cache(error)) => {
                tracing::warn!(%error, "discarding the unreadable unlock cache");
                Self::default()
            }
            Err(error) => return Err(error),
        };
        results
            .iter()
            .cloned()
            .for_each(|result| cache.record(result));
        cache.save(path)?;
        Ok(cache)
    }

    /// Store `result`, replacing the older result of the same service.
    pub fn record(&mut self, result: CheckResult) {
        self.results.retain(|kept| kept.service != result.service);
        self.results.push(result);
        self.results.sort_by_key(|kept| kept.service);
    }

    pub fn result(&self, service: Service) -> Option<&CheckResult> {
        self.results.iter().find(|result| result.service == service)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::unlock::Status;

    fn result(service: Service, status: Status, checked_at: u64) -> CheckResult {
        CheckResult {
            service,
            status,
            checked_at,
        }
    }

    #[test]
    fn records_replace_and_stay_ordered() {
        let mut cache = UnlockCache::default();
        cache.record(result(Service::Spotify, Status::Blocked, 1));
        cache.record(result(Service::Netflix, Status::Blocked, 2));
        cache.record(result(
            Service::Spotify,
            Status::Unlocked {
                region: Some("JP".into()),
            },
            3,
        ));
        assert_eq!(
            cache,
            UnlockCache {
                results: vec![
                    result(Service::Netflix, Status::Blocked, 2),
                    result(
                        Service::Spotify,
                        Status::Unlocked {
                            region: Some("JP".into())
                        },
                        3
                    ),
                ]
            }
        );
    }

    #[test]
    fn round_trips_through_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("unlock.json");
        let missing = UnlockCache::load(&path).unwrap();
        let mut cache = UnlockCache::default();
        [
            result(
                Service::Netflix,
                Status::Partial {
                    region: Some("HK".into()),
                },
                1_700_000_000,
            ),
            result(Service::ChatGpt, Status::Blocked, 1_700_000_001),
            result(
                Service::TikTok,
                Status::Unavailable("timed out".into()),
                1_700_000_002,
            ),
            result(
                Service::BilibiliTw,
                Status::Unlocked { region: None },
                1_700_000_003,
            ),
        ]
        .into_iter()
        .for_each(|result| cache.record(result));
        cache.save(&path).unwrap();
        assert_eq!(
            (missing, UnlockCache::load(&path).unwrap()),
            (UnlockCache::default(), cache)
        );
    }

    #[test]
    fn a_corrupt_file_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("unlock.json");
        std::fs::write(&path, "{not json").unwrap();
        assert!(matches!(
            UnlockCache::load(&path),
            Err(UnlockError::Cache(_))
        ));
    }
}

#[cfg(test)]
mod merging {
    use std::sync::{Arc, Barrier};

    use super::*;
    use crate::unlock::Status;

    /// Checks of different services that finish at once, each merging its result into the file:
    /// none is lost.
    #[test]
    fn results_merged_at_once_are_all_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("unlock.json");
        let rounds: Vec<Vec<u64>> = (0..50_u64)
            .map(|round| {
                let barrier = Arc::new(Barrier::new(Service::ALL.len()));
                Service::ALL
                    .map(|service| {
                        let (path, barrier) = (path.clone(), Arc::clone(&barrier));
                        std::thread::spawn(move || {
                            barrier.wait();
                            let result = CheckResult {
                                service,
                                status: Status::Blocked,
                                checked_at: round,
                            };
                            UnlockCache::merge(&path, &[result]).unwrap();
                        })
                    })
                    .into_iter()
                    .for_each(|thread| thread.join().unwrap());
                UnlockCache::load(&path)
                    .unwrap()
                    .results
                    .iter()
                    .map(|result| result.checked_at)
                    .collect()
            })
            .collect();
        let expected: Vec<Vec<u64>> = (0..50_u64)
            .map(|round| vec![round; Service::ALL.len()])
            .collect();
        assert_eq!(rounds, expected);
    }
}
