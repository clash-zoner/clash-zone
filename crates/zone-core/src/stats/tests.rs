use std::{collections::BTreeMap, fs, sync::Arc};

use jiff::civil::date;
use mihomo_client::Connection;
use proptest::{collection::vec, prelude::*};
use serde_json::json;

use super::*;
use crate::{paths::AppPaths, settings::CoreSettings};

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
                keys: Keys {
                    process: "curl".into(),
                    host: (*host).into(),
                    source: "127.0.0.1".into(),
                    proxy: "DIRECT".into(),
                    rule: "MATCH".into(),
                },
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
    let report = again.report(again.history().0);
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
    let history = ledger.history().0;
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
    assert_eq!(*ledger.history().0, Vec::new());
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

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, cases: 128, ..ProptestConfig::default() })]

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

/// A directory where a day's file goes: the day cannot be written there, for root too.
fn block(paths: &AppPaths, day: Day) -> std::path::PathBuf {
    let blocked = paths.stats_dir().join(format!("{day}.json"));
    fs::create_dir_all(&blocked).unwrap();
    blocked
}

#[test]
fn a_day_that_cannot_be_written_waits_without_holding_the_next_back() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    let (fourteenth, fifteenth) = (date(2026, 12, 14), date(2026, 12, 15));
    let blocked = block(&paths, fourteenth);
    let mut ledger = Ledger::open(&paths, fourteenth, Keep::Month);
    let moved = |ledger: &mut Ledger, day| {
        ledger.record(
            day,
            folded(&[("a.test", tally(1, 2, 1))], Tally::default()),
            Tallying::On,
        )
    };
    moved(&mut ledger, fourteenth);
    moved(&mut ledger, fifteenth);
    let held = ledger.flush().is_err();
    let waiting: Vec<Day> = ledger.history().0.iter().map(|(day, _)| *day).collect();
    let written_meanwhile = files_in(&paths);
    fs::remove_dir(blocked).unwrap();
    ledger.flush().unwrap();
    assert_eq!(
        (held, waiting, written_meanwhile, files_in(&paths)),
        (
            true,
            vec![fourteenth],
            vec!["2026-12-14.json".to_owned(), "2026-12-15.json".into()],
            vec!["2026-12-14.json".to_owned(), "2026-12-15.json".into()],
        )
    );
}

#[test]
fn a_waiting_day_resumes_when_the_clock_goes_back_and_goes_with_a_clear_or_its_time() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    let (fourteenth, fifteenth) = (date(2026, 12, 14), date(2026, 12, 15));
    let blocked = block(&paths, fourteenth);
    let waiting = |keep| {
        let mut ledger = Ledger::open(&paths, fourteenth, keep);
        ledger.record(
            fourteenth,
            folded(&[("a.test", tally(1, 2, 1))], Tally::default()),
            Tallying::On,
        );
        ledger.turn(fifteenth);
        ledger
    };
    let mut back = waiting(Keep::Month);
    back.turn(fourteenth);
    let resumed = (
        back.report(back.history().0).today.total,
        back.history().0.len(),
    );
    let mut cleared = waiting(Keep::Month);
    let mut expired = waiting(Keep::Week);
    expired.turn(date(2026, 12, 22));
    fs::remove_dir(blocked).unwrap();
    cleared.clear().unwrap();
    cleared.flush().unwrap();
    expired.flush().unwrap();
    assert_eq!(
        (resumed, files_in(&paths)),
        ((tally(1, 2, 1), 0), Vec::<String>::new())
    );
}

#[test]
fn staged_leftovers_go_and_history_reaches_back_only_as_far_as_a_view() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    fs::create_dir_all(paths.stats_dir()).unwrap();
    let today = date(2026, 12, 14);
    // A year of days, and what a write stopped halfway left behind.
    (1..=60_i64).for_each(|back| {
        let day = today.checked_sub(jiff::Span::new().days(back)).unwrap();
        fs::write(
            paths.stats_dir().join(format!("{day}.json")),
            r#"{"version":1,"total":{"upload":1}}"#,
        )
        .unwrap();
    });
    fs::write(
        paths
            .stats_dir()
            .join(".2026-12-13.json.00ff00ff00ff00ff.tmp"),
        "{}",
    )
    .unwrap();
    // A name the atomic writer never makes: someone else's, which stays.
    fs::write(paths.stats_dir().join(".2026-12-13.json.bad.tmp"), "{}").unwrap();
    let ledger = Ledger::open(&paths, today, Keep::Year);
    let history = ledger.history().0;
    assert_eq!(
        (
            files_in(&paths)
                .into_iter()
                .filter(|name| name.ends_with(".tmp"))
                .collect::<Vec<_>>(),
            history.first().map(|(day, _)| *day),
            history.len(),
        ),
        (
            vec![".2026-12-13.json.bad.tmp".to_owned()],
            Some(date(2026, 11, 15)),
            29
        )
    );
}

/// A directory that cannot be listed is not taken for one without days, to be kept until the day
/// turns: the history is partial, and holds the days waiting to be written, which are known.
#[test]
fn history_that_cannot_be_listed_is_partial_with_the_days_waiting() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    fs::create_dir_all(paths.stats_dir().parent().unwrap()).unwrap();
    fs::write(paths.stats_dir(), "not a directory").unwrap();
    let (fourteenth, fifteenth) = (date(2026, 12, 14), date(2026, 12, 15));
    let mut ledger = Ledger::open(&paths, fourteenth, Keep::Month);
    ledger.record(
        fourteenth,
        folded(&[("a.test", tally(1, 2, 1))], Tally::default()),
        Tallying::On,
    );
    ledger.turn(fifteenth);
    let (history, completeness) = ledger.history();
    assert_eq!(
        (
            history.iter().map(|(day, _)| *day).collect::<Vec<_>>(),
            completeness
        ),
        (vec![fourteenth], Completeness::Partial)
    );
}

/// A day file that cannot be read, which may pass, makes the history partial, to be read again,
/// without taking the days that did read with it.
#[test]
fn a_day_that_cannot_be_read_leaves_the_others_and_a_partial_history() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    // A directory where the 12th's file would be: there, but not readable as one.
    fs::create_dir_all(paths.stats_dir().join("2026-12-12.json")).unwrap();
    fs::write(
        paths.stats_dir().join("2026-12-13.json"),
        r#"{"version":1,"total":{"upload":1}}"#,
    )
    .unwrap();
    let ledger = Ledger::open(&paths, date(2026, 12, 14), Keep::Month);
    let (history, completeness) = ledger.history();
    assert_eq!(
        (
            history.iter().map(|(day, _)| *day).collect::<Vec<_>>(),
            completeness
        ),
        (vec![date(2026, 12, 13)], Completeness::Partial)
    );
}

/// A batch closing at once that is longer than the list keeps leaves its latest, and none of the
/// connections closed before it.
#[test]
fn a_batch_longer_than_the_closed_list_keeps_its_latest() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    let today = date(2026, 12, 14);
    let mut ledger = Ledger::open(&paths, today, Keep::Month);
    let batch = |prefix: &str, count: usize| Folded {
        closed: (0..count)
            .map(|index| closed(&format!("{prefix}{index}")))
            .collect(),
        ..Folded::default()
    };
    ledger.record(today, batch("before", 5), Tallying::On);
    ledger.record(today, batch("batch", CLOSED_KEPT + 10), Tallying::On);
    let kept: Vec<String> = ledger
        .report(Arc::default())
        .closed
        .into_iter()
        .map(|closed| closed.connection.id)
        .collect();
    assert_eq!(
        kept,
        (10..CLOSED_KEPT + 10)
            .map(|index| format!("batch{index}"))
            .collect::<Vec<_>>()
    );
}
