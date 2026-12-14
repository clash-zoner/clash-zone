use std::{collections::BTreeMap, fs, sync::Arc};

use jiff::civil::date;
use mihomo_client::Connection;
use proptest::{collection::vec, prelude::*};
use serde_json::json;

use super::*;
use crate::{paths::AppPaths, settings::CoreSettings};

fn keys(host: &str) -> Keys {
    Keys {
        process: "curl".into(),
        host: host.into(),
        source: "127.0.0.1".into(),
        proxy: "DIRECT".into(),
        rule: "MATCH".into(),
    }
}

fn tally(upload: u64, download: u64, connections: u64) -> Tally {
    Tally {
        upload,
        download,
        connections,
    }
}

/// What moved: `bytes` by host, plus `extra` that no connection showed.
fn folded(bytes: &[(&str, Tally)], extra: Tally) -> Folded {
    Folded {
        total: bytes.iter().fold(extra, |sum, (_, tally)| sum.plus(*tally)),
        moved: bytes
            .iter()
            .map(|(host, tally)| Moved {
                keys: keys(host),
                bytes: *tally,
            })
            .collect(),
        closed: Vec::new(),
    }
}

fn closed(id: &str) -> Closed {
    Closed {
        connection: serde_json::from_value::<Connection>(json!({ "id": id, "metadata": {} }))
            .unwrap(),
        closed_at: 0,
    }
}

fn files_in(paths: &AppPaths) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(paths.stats_dir())
        .map(|listing| {
            listing
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

#[test]
fn a_day_is_written_and_carried_on_with_after_a_restart() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    let today = date(2026, 12, 14);
    let mut ledger = Ledger::open(&paths, today, Keep::Month);
    ledger.record(
        today,
        folded(&[("a.test", tally(10, 20, 1))], tally(5, 5, 0)),
        Tallying::On,
    );
    ledger.flush().unwrap();
    let mut again = Ledger::open(&paths, today, Keep::Month);
    again.record(
        today,
        folded(&[("a.test", tally(1, 2, 0))], Tally::default()),
        Tallying::On,
    );
    let report = again.report(again.history());
    assert_eq!(
        (files_in(&paths), report.today.total, report.today.host.rows),
        (
            vec!["2026-12-14.json".to_owned()],
            tally(16, 27, 1),
            BTreeMap::from([("a.test".to_owned(), tally(11, 22, 1))]),
        )
    );
}

#[test]
fn a_new_day_writes_the_last_and_days_older_than_kept_are_deleted() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    fs::create_dir_all(paths.stats_dir()).unwrap();
    // Kept a week: the 8th is the first day kept on the 14th, so the 7th goes at once and the
    // 8th once the 15th starts.
    ["2026-12-07.json", "2026-12-08.json", "notes.txt"]
        .into_iter()
        .for_each(|name| fs::write(paths.stats_dir().join(name), r#"{"version":1}"#).unwrap());
    let mut ledger = Ledger::open(&paths, date(2026, 12, 14), Keep::Week);
    let opened = files_in(&paths);
    ledger.record(
        date(2026, 12, 14),
        folded(&[("a.test", tally(1, 1, 1))], Tally::default()),
        Tallying::On,
    );
    ledger.record(date(2026, 12, 15), Folded::default(), Tallying::On);
    let history = ledger.history();
    assert_eq!(
        (
            opened,
            files_in(&paths),
            history
                .iter()
                .map(|(day, totals)| (*day, totals.total))
                .collect::<Vec<_>>(),
        ),
        (
            vec!["2026-12-08.json".to_owned(), "notes.txt".into()],
            vec!["2026-12-14.json".to_owned(), "notes.txt".into()],
            vec![(date(2026, 12, 14), tally(1, 1, 1))],
        )
    );
}

#[test]
fn a_file_that_does_not_read_is_skipped() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    fs::create_dir_all(paths.stats_dir()).unwrap();
    [
        ("2026-12-12.json", "not json"),
        ("2026-12-13.json", r#"{"version":2,"total":{"upload":1}}"#),
    ]
    .into_iter()
    .for_each(|(name, text)| fs::write(paths.stats_dir().join(name), text).unwrap());
    let ledger = Ledger::open(&paths, date(2026, 12, 14), Keep::Month);
    assert_eq!(*ledger.history(), Vec::new());
}

#[test]
fn clearing_forgets_every_day_and_the_closed_connections() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    let today = date(2026, 12, 14);
    let mut ledger = Ledger::open(&paths, today, Keep::Month);
    ledger.record(
        today,
        Folded {
            closed: vec![closed("c1")],
            ..folded(&[("a.test", tally(1, 1, 1))], Tally::default())
        },
        Tallying::On,
    );
    ledger.flush().unwrap();
    ledger.clear().unwrap();
    assert_eq!(
        (files_in(&paths), ledger.report(Arc::default())),
        (
            Vec::<String>::new(),
            Report {
                day: today,
                today: DayTotals::default(),
                history: Arc::default(),
                closed: Vec::new(),
            }
        )
    );
}

#[test]
fn with_tallying_off_only_closed_connections_are_kept() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    let today = date(2026, 12, 14);
    let mut ledger = Ledger::open(&paths, today, Keep::Month);
    (0..CLOSED_KEPT + 2).for_each(|index| {
        ledger.record(
            today,
            Folded {
                closed: vec![closed(&format!("c{index}"))],
                ..folded(&[("a.test", tally(1, 1, 1))], Tally::default())
            },
            Tallying::Off,
        )
    });
    ledger.flush().unwrap();
    let report = ledger.report(Arc::default());
    assert_eq!(
        (
            files_in(&paths),
            report.today,
            report.closed.len(),
            report
                .closed
                .first()
                .map(|closed| closed.connection.id.clone()),
        ),
        (
            Vec::<String>::new(),
            DayTotals::default(),
            CLOSED_KEPT,
            Some("c2".to_owned()),
        )
    );
}

#[test]
fn only_how_long_statistics_are_kept_leaves_the_core_alone() {
    let core = |stats: StatsSettings| CoreSettings {
        stats,
        ..CoreSettings::default()
    };
    let base = core(StatsSettings::default());
    assert_eq!(
        [
            base.runs_alike(&core(StatsSettings {
                keep: Keep::Year,
                ..StatsSettings::default()
            })),
            base.runs_alike(&core(StatsSettings {
                enable: false,
                ..StatsSettings::default()
            })),
        ],
        [true, false]
    );
}

fn cases() -> ProptestConfig {
    ProptestConfig {
        failure_persistence: None,
        cases: 128,
        ..ProptestConfig::default()
    }
}

proptest! {
    #![proptest_config(cases())]

    /// However many keys a day sees, every breakdown adds up to what moved, compacted or not, and
    /// the day as written names at most BREAKDOWN_KEYS keys in each.
    #[test]
    fn every_breakdown_adds_up_and_a_written_day_stays_small(
        moves in vec(([0..1000_usize, 0..1000, 0..50, 0..5, 0..30], 0..100_u64, 0..100_u64), 0..1200),
    ) {
        let home = tempfile::tempdir().unwrap();
        let paths = AppPaths::at(home.path());
        let today = date(2026, 12, 14);
        let mut ledger = Ledger::open(&paths, today, Keep::Month);
        moves.iter().for_each(|([process, host, source, proxy, rule], upload, download)| {
            let bytes = tally(*upload, *download, 1);
            ledger.record(
                today,
                Folded {
                    total: bytes,
                    moved: vec![Moved {
                        keys: Keys {
                            process: format!("p{process}"),
                            host: format!("h{host}"),
                            source: format!("s{source}"),
                            proxy: format!("x{proxy}"),
                            rule: format!("r{rule}"),
                        },
                        bytes,
                    }],
                    closed: Vec::new(),
                },
                Tallying::On,
            )
        });
        let moved = moves
            .iter()
            .fold(Tally::default(), |sum, (_, upload, download)| sum.plus(tally(*upload, *download, 1)));
        let sums = |totals: &DayTotals| {
            Dimension::ALL.map(|dimension| {
                let breakdown = totals.breakdown(dimension);
                breakdown.rows.values().fold(breakdown.other, |sum, tally| sum.plus(*tally))
            })
        };
        let kept = ledger.report(Arc::default()).today;
        ledger.flush().unwrap();
        let written = Ledger::open(&paths, today, Keep::Month).report(Arc::default()).today;
        prop_assert_eq!(
            (
                sums(&kept),
                sums(&written),
                Dimension::ALL.iter().all(|dimension| written.breakdown(*dimension).rows.len() <= BREAKDOWN_KEYS),
            ),
            ([moved; 5], [moved; 5], true)
        );
    }

    /// The rows, `other` and what no connection showed add up to the total, over any range of
    /// any days, and rows come busiest first.
    #[test]
    fn a_ranking_adds_up_to_the_total(
        days in vec(vec((0..8_usize, 0..100_u64, 0..100_u64), 0..20), 1..10),
        unseen in 0..50_u64,
        limit in 0..6_usize,
        range in prop_oneof![Just(Range::Today), Just(Range::Week), Just(Range::Month)],
    ) {
        let totals = |moves: &Vec<(usize, u64, u64)>| {
            let mut totals = DayTotals::default();
            let bytes: Vec<(String, Tally)> = moves
                .iter()
                .map(|(host, upload, download)| (format!("h{host}"), tally(*upload, *download, 1)))
                .collect();
            let borrowed: Vec<(&str, Tally)> = bytes.iter().map(|(host, tally)| (host.as_str(), *tally)).collect();
            totals.record(&folded(&borrowed, tally(unseen, unseen, 0)));
            totals
        };
        let today = date(2026, 12, 14);
        let (last, before) = days.split_last().unwrap();
        let history: Vec<(Day, DayTotals)> = before
            .iter()
            .enumerate()
            .map(|(back, moves)| (today.checked_sub(jiff::Span::new().days(i64::try_from(before.len() - back).unwrap())).unwrap(), totals(moves)))
            .collect();
        let report = Report { day: today, today: totals(last), history: Arc::new(history), closed: Vec::new() };
        let ranked = report.top(range, Dimension::Host, limit);
        let sum = ranked.rows.iter().fold(ranked.other.plus(ranked.unattributed), |sum, (_, tally)| sum.plus(*tally));
        let busiest_first = ranked.rows.windows(2).all(|pair| {
            pair[0].1.upload + pair[0].1.download >= pair[1].1.upload + pair[1].1.download
        });
        prop_assert_eq!((sum, ranked.rows.len() <= limit, busiest_first), (ranked.total, true, true));
    }
}

#[test]
fn a_day_turns_and_old_days_go_with_no_snapshot_arriving() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    let mut ledger = Ledger::open(&paths, date(2026, 12, 14), Keep::Week);
    ledger.record(
        date(2026, 12, 14),
        folded(&[("a.test", tally(1, 1, 1))], Tally::default()),
        Tallying::On,
    );
    // A week later, with no snapshot in between: the 14th is written, then deleted as too old.
    ledger.turn(date(2026, 12, 15));
    let written = files_in(&paths);
    ledger.turn(date(2026, 12, 21));
    assert_eq!(
        (written, files_in(&paths), ledger.day()),
        (
            vec!["2026-12-14.json".to_owned()],
            Vec::<String>::new(),
            date(2026, 12, 21)
        )
    );
}

#[test]
fn a_day_that_could_not_be_written_at_midnight_is_written_later() {
    use std::os::unix::fs::PermissionsExt as _;
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    fs::create_dir_all(paths.stats_dir()).unwrap();
    let mut ledger = Ledger::open(&paths, date(2026, 12, 14), Keep::Month);
    ledger.record(
        date(2026, 12, 14),
        folded(&[("a.test", tally(1, 2, 1))], Tally::default()),
        Tallying::On,
    );
    let mode = |mode: u32| {
        fs::set_permissions(paths.stats_dir(), fs::Permissions::from_mode(mode)).unwrap()
    };
    mode(0o500);
    ledger.turn(date(2026, 12, 15));
    let refused = files_in(&paths);
    mode(0o700);
    ledger.flush().unwrap();
    let written = Ledger::open(&paths, date(2026, 12, 14), Keep::Month).report(Arc::default());
    assert_eq!(
        (refused, files_in(&paths), written.today.total),
        (
            Vec::<String>::new(),
            vec!["2026-12-14.json".to_owned()],
            tally(1, 2, 1)
        )
    );
}

#[test]
fn days_that_could_not_be_written_wait_together_and_a_clear_drops_them() {
    use std::os::unix::fs::PermissionsExt as _;
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    fs::create_dir_all(paths.stats_dir()).unwrap();
    let mode = |mode: u32| {
        fs::set_permissions(paths.stats_dir(), fs::Permissions::from_mode(mode)).unwrap()
    };
    let moved = |ledger: &mut Ledger, day| {
        ledger.record(
            day,
            folded(&[("a.test", tally(1, 2, 1))], Tally::default()),
            Tallying::On,
        )
    };
    let mut ledger = Ledger::open(&paths, date(2026, 12, 13), Keep::Month);
    mode(0o500);
    moved(&mut ledger, date(2026, 12, 13));
    moved(&mut ledger, date(2026, 12, 14));
    ledger.turn(date(2026, 12, 15));
    // Both days wait, and history shows them as they stand.
    let waiting: Vec<Day> = ledger.history().iter().map(|(day, _)| *day).collect();
    mode(0o700);
    let mut cleared = Ledger::open(&paths, date(2026, 12, 15), Keep::Month);
    mode(0o500);
    moved(&mut cleared, date(2026, 12, 15));
    cleared.turn(date(2026, 12, 16));
    mode(0o700);
    cleared.clear().unwrap();
    cleared.flush().unwrap();
    let after_clear = files_in(&paths);
    ledger.flush().unwrap();
    assert_eq!(
        (waiting, after_clear, files_in(&paths)),
        (
            vec![date(2026, 12, 13), date(2026, 12, 14)],
            Vec::<String>::new(),
            vec!["2026-12-13.json".to_owned(), "2026-12-14.json".into()],
        )
    );
}
