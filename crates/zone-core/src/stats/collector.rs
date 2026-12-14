use std::collections::HashMap;

use mihomo_client::{Connection, Connections};

use super::{Closed, Folded, Keys, Moved, Tally};

/// Turns successive snapshots of one core into what moved between them.
///
/// The first snapshot is only a baseline: what a core moved before the app saw it is not counted,
/// as when the app attaches to a core that has run for days. After it, a connection not seen
/// before counts all its bytes. A total that went backwards, upload or download, means the core
/// started again and counts both from zero; they are taken from zero here too.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Collector {
    /// The connections of the last snapshot, by id.
    seen: HashMap<String, Connection>,
    /// The core's upload and download totals at the last snapshot; `None` before the first.
    totals: Option<(u64, u64)>,
}

impl Collector {
    /// What `snapshot` adds to the last one; `at` is when it arrived, in seconds since the epoch.
    pub fn fold(&mut self, snapshot: &Connections, at: i64) -> Folded {
        let since = |before: u64, now: u64| now.checked_sub(before).unwrap_or(now);
        let folded = match self.totals {
            None => Folded::default(),
            Some((upload, download)) => {
                let moved: Vec<Moved> = snapshot
                    .connections
                    .iter()
                    .filter_map(|connection| {
                        let bytes = match self.seen.get(&connection.id) {
                            Some(before) => Tally {
                                upload: since(before.upload, connection.upload),
                                download: since(before.download, connection.download),
                                connections: 0,
                            },
                            None => Tally {
                                upload: connection.upload,
                                download: connection.download,
                                connections: 1,
                            },
                        };
                        (bytes != Tally::default()).then(|| Moved {
                            keys: Keys::of(connection),
                            bytes,
                        })
                    })
                    .collect();
                let mut closed: Vec<Closed> = self
                    .seen
                    .values()
                    .filter(|before| {
                        !snapshot
                            .connections
                            .iter()
                            .any(|connection| connection.id == before.id)
                    })
                    .map(|before| Closed {
                        connection: before.clone(),
                        closed_at: at,
                    })
                    .collect();
                closed.sort_by(|a, b| a.connection.id.cmp(&b.connection.id));
                // Either total going backwards is a core that started again: both count from zero.
                let (upload, download) =
                    match snapshot.upload_total < upload || snapshot.download_total < download {
                        true => (0, 0),
                        false => (upload, download),
                    };
                Folded {
                    total: Tally {
                        upload: snapshot.upload_total - upload,
                        download: snapshot.download_total - download,
                        connections: moved.iter().map(|moved| moved.bytes.connections).sum(),
                    },
                    moved,
                    closed,
                }
            }
        };
        self.seen = snapshot
            .connections
            .iter()
            .map(|connection| (connection.id.clone(), connection.clone()))
            .collect();
        self.totals = Some((snapshot.upload_total, snapshot.download_total));
        folded
    }
}
