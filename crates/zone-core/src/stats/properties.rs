//! The collector against a model of connections that open, grow and close over a run of
//! snapshots, one per step.

use std::collections::BTreeSet;

use mihomo_client::{Connection, Connections};
use proptest::{collection::vec, prelude::*};
use serde_json::json;

use super::{Collector, Folded, Tally};

const STEPS: usize = 8;

/// One connection of the model: the steps it is open at, `born..died`, and the bytes it has moved
/// by each step, which never go down.
#[derive(Debug, Clone)]
struct Life {
    born: usize,
    died: usize,
    /// Cumulative (upload, download) at each step.
    bytes: Vec<(u64, u64)>,
}

fn life() -> impl Strategy<Value = Life> {
    (0..STEPS, 0..=STEPS, vec((0..1000_u64, 0..1000_u64), STEPS)).prop_map(
        |(born, length, growth)| {
            let bytes = growth
                .iter()
                .scan((0, 0), |(up, down), (more_up, more_down)| {
                    *up += more_up;
                    *down += more_down;
                    Some((*up, *down))
                })
                .collect();
            Life {
                born,
                died: (born + length).min(STEPS),
                bytes,
            }
        },
    )
}

fn connection(id: usize, (upload, download): (u64, u64)) -> Connection {
    serde_json::from_value(json!({
        "id": format!("c{id}"),
        "metadata": { "host": format!("h{}", id % 3), "process": "curl", "sourceIP": "127.0.0.1" },
        "upload": upload,
        "download": download,
        "chains": ["DIRECT"],
        "rule": "MATCH",
    }))
    .unwrap()
}

/// What the core reports at `step`: the connections open then, and its totals, which also hold
/// what closed connections moved while they were open.
fn snapshot(lives: &[Life], step: usize) -> Connections {
    let moved_by = |life: &Life| match (life.born <= step, life.died > life.born) {
        (true, true) => life.bytes[step.min(life.died - 1)],
        (true, false) | (false, _) => (0, 0),
    };
    Connections {
        upload_total: lives.iter().map(|life| moved_by(life).0).sum(),
        download_total: lives.iter().map(|life| moved_by(life).1).sum(),
        connections: lives
            .iter()
            .enumerate()
            .filter(|(_, life)| life.born <= step && step < life.died)
            .map(|(id, life)| connection(id, life.bytes[step]))
            .collect(),
        memory: 0,
    }
}

fn ids(snapshot: &Connections) -> BTreeSet<String> {
    snapshot
        .connections
        .iter()
        .map(|connection| connection.id.clone())
        .collect()
}

fn cases() -> ProptestConfig {
    ProptestConfig {
        failure_persistence: None,
        cases: 256,
        ..ProptestConfig::default()
    }
}

proptest! {
    #![proptest_config(cases())]

    /// The totals add up to the core's own since the first snapshot. What open connections
    /// moved is counted once each: from what a connection had at the first snapshot, or from
    /// zero for one that opened after it, to what it had when last seen. A connection that
    /// closed is reported once, at the first snapshot without it.
    #[test]
    fn snapshots_fold_into_what_moved_and_what_closed(lives in vec(life(), 0..6)) {
        let snapshots: Vec<Connections> = (0..STEPS).map(|step| snapshot(&lives, step)).collect();
        let mut collector = Collector::default();
        let folded: Vec<Folded> = snapshots
            .iter()
            .enumerate()
            .map(|(step, snapshot)| collector.fold(snapshot, step as i64))
            .collect();

        let total = folded.iter().fold(Tally::default(), |sum, folded| sum.plus(folded.total));
        let attributed = folded
            .iter()
            .flat_map(|folded| &folded.moved)
            .fold(Tally::default(), |sum, moved| sum.plus(moved.bytes));
        let seen = lives.iter().filter(|life| life.died > life.born);
        let expected_attributed = seen.clone().fold(Tally::default(), |sum, life| {
            let last = life.bytes[life.died - 1];
            let (first, opened) = match life.born {
                0 => (life.bytes[0], 0),
                _ => ((0, 0), 1),
            };
            sum.plus(Tally {
                upload: last.0 - first.0,
                download: last.1 - first.1,
                connections: opened,
            })
        });
        let last = &snapshots[STEPS - 1];
        prop_assert_eq!(
            (total.upload, total.download, attributed),
            (
                last.upload_total - snapshots[0].upload_total,
                last.download_total - snapshots[0].download_total,
                expected_attributed,
            )
        );
        prop_assert_eq!(
            folded
                .iter()
                .map(|folded| folded.closed.iter().map(|closed| closed.connection.id.clone()).collect::<BTreeSet<_>>())
                .collect::<Vec<_>>(),
            (0..STEPS)
                .map(|step| match step {
                    0 => BTreeSet::new(),
                    _ => ids(&snapshots[step - 1]).difference(&ids(&snapshots[step])).cloned().collect(),
                })
                .collect::<Vec<_>>()
        );
    }

    /// The same snapshot twice moves and closes nothing the second time.
    #[test]
    fn a_snapshot_folded_again_adds_nothing(lives in vec(life(), 0..6), step in 0..STEPS) {
        let snapshot = snapshot(&lives, step);
        let mut collector = Collector::default();
        collector.fold(&snapshot, 0);
        collector.fold(&snapshot, 1);
        prop_assert_eq!(collector.fold(&snapshot, 2), Folded::default());
    }

    /// A core that started again reports smaller totals and new connections: what it moved
    /// since counts from zero, and the old connections are closed.
    #[test]
    fn a_restarted_core_counts_from_zero(lives in vec(life(), 1..6), after in vec(life(), 0..6)) {
        let before = snapshot(&lives, STEPS - 1);
        let restarted = Connections {
            connections: Vec::new(),
            ..snapshot(&after, 0)
        };
        let restarted = Connections {
            upload_total: restarted.upload_total.min(before.upload_total.saturating_sub(1)),
            download_total: restarted.download_total.min(before.download_total.saturating_sub(1)),
            ..restarted
        };
        let mut collector = Collector::default();
        collector.fold(&before, 0);
        let folded = collector.fold(&restarted, 1);
        prop_assert_eq!(
            (
                folded.total,
                folded.closed.iter().map(|closed| closed.connection.id.clone()).collect::<BTreeSet<_>>(),
            ),
            (
                Tally {
                    upload: match restarted.upload_total < before.upload_total {
                        true => restarted.upload_total,
                        false => 0,
                    },
                    download: match restarted.download_total < before.download_total {
                        true => restarted.download_total,
                        false => 0,
                    },
                    connections: 0,
                },
                ids(&before),
            )
        );
    }
}
