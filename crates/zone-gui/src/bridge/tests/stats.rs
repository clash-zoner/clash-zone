//! The tap: the core's connections feed the traffic statistics whether or not the window
//! watches, at the pace the window and the settings ask for.

use std::{collections::BTreeMap, sync::Arc, time::Duration};

use zone_core::{
    AppPaths, Breakdown, CoreSettings, CoreState, DayTotals, Keep, Ledger, Settings, StatsSettings,
    Switch, Tally,
};

use super::{Answers, FakeCore, ONE_EMPTY_SNAPSHOT, Reloads, Window, free_port, start};
use crate::bridge::{Command, Event, Feed, stop::Lifecycle};

/// A connection to `a.test` that grows, then closes, and one to `b.test` that opens in between.
/// The core's totals also hold what no connection shows.
const SNAPSHOTS: &[&str] = &[
    r#"{"uploadTotal":0,"downloadTotal":0,"connections":[
        {"id":"c1","metadata":{"host":"a.test"},"upload":10,"download":20,"chains":["DIRECT"],"rule":"MATCH"}]}"#,
    r#"{"uploadTotal":110,"downloadTotal":200,"connections":[
        {"id":"c1","metadata":{"host":"a.test"},"upload":60,"download":120,"chains":["DIRECT"],"rule":"MATCH"},
        {"id":"c2","metadata":{"host":"b.test"},"upload":40,"download":50,"chains":["DIRECT"],"rule":"MATCH"}]}"#,
    r#"{"uploadTotal":130,"downloadTotal":250,"connections":[
        {"id":"c2","metadata":{"host":"b.test"},"upload":50,"download":60,"chains":["DIRECT"],"rule":"MATCH"}]}"#,
];

async fn core(snapshots: &'static [&'static str]) -> FakeCore {
    FakeCore::answering(Answers {
        proxies: r#"{"proxies":{}}"#,
        delay_after: Duration::ZERO,
        version_after: Duration::ZERO,
        data_after: Duration::ZERO,
        mixed_port: None,
        reloads: Reloads::Taken,
        snapshots,
    })
    .await
}

/// A home whose settings attach to `core`, statistics on or off.
fn home(core: &FakeCore, stats: StatsSettings) -> (tempfile::TempDir, AppPaths) {
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    Settings {
        core: CoreSettings {
            source: core.attached(),
            mixed_port: free_port(),
            stats,
            ..CoreSettings::default()
        },
        ..Settings::default()
    }
    .save(&paths.settings_file())
    .unwrap();
    (home, paths)
}

/// The `/connections` subscriptions the tap made: the supervisor of an attached core holds one of
/// its own, an hour apart, to notice the core go away.
fn tapped(core: &FakeCore) -> Vec<String> {
    core.asked()
        .into_iter()
        .filter(|asked| {
            asked.starts_with("/connections") && asked != "/connections?interval=3600000"
        })
        .collect()
}

/// Stop the worker and read what it sends until it is gone.
async fn stop(window: &mut Window) {
    window.lifecycle.send(Lifecycle::Stopping).unwrap();
    while window.events.recv().await.is_some() {}
}

fn today() -> zone_core::Day {
    jiff::ZonedDateTime::now().date()
}

/// What the three snapshots add up to: everything the core moved after the first, and what the
/// connections showed, the same in every breakdown but the host's.
fn expected() -> DayTotals {
    let shown = Tally {
        upload: 100,
        download: 160,
        connections: 1,
    };
    let one = |key: &str, tally: Tally| Breakdown {
        rows: BTreeMap::from([(key.to_owned(), tally)]),
        other: Tally::default(),
    };
    DayTotals {
        total: Tally {
            upload: 130,
            download: 250,
            connections: 1,
        },
        process: one("", shown),
        host: Breakdown {
            rows: BTreeMap::from([
                (
                    "a.test".to_owned(),
                    Tally {
                        upload: 50,
                        download: 100,
                        connections: 0,
                    },
                ),
                (
                    "b.test".to_owned(),
                    Tally {
                        upload: 50,
                        download: 60,
                        connections: 1,
                    },
                ),
            ]),
            other: Tally::default(),
        },
        source: one("", shown),
        proxy: one("DIRECT", shown),
        rule: one("MATCH", shown),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn statistics_are_counted_and_written_while_the_window_watches() {
    let core = core(SNAPSHOTS).await;
    let (_home, paths) = home(&core, StatsSettings::default());
    let (worker, mut window) = start(&paths).await;
    let script = async {
        window
            .until(|event| matches!(event, Event::Core(CoreState::Attached { .. })))
            .await;
        window
            .commands
            .send(Command::Watch(Feed::Stats, Switch::On))
            .unwrap();
        let report = loop {
            match window.events.recv().await {
                // Live or as saved: whichever brings the totals first.
                Some(Event::Stats(report) | Event::SavedStats(report))
                    if report.today == expected() =>
                {
                    break report;
                }
                Some(_) => {}
                None => panic!("the worker stopped before the statistics added up"),
            }
        };
        stop(&mut window).await;
        report
    };
    let (finished, report) = tokio::join!(worker, script);
    let written = Ledger::open(&paths, report.day, Keep::Month).report(Arc::default());
    assert_eq!(
        (
            finished.is_ok(),
            report
                .closed
                .iter()
                .map(|closed| closed.connection.id.clone())
                .collect::<Vec<_>>(),
            written.today,
        ),
        (true, vec!["c1".to_owned()], expected())
    );
}

/// Only the pace: what the snapshots add up to, and its day on disk, the watched test checks, as
/// nothing the window sees tells when an unwatched snapshot was folded.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn with_no_window_watching_the_statistics_follow_at_a_slower_pace() {
    let core = core(ONE_EMPTY_SNAPSHOT).await;
    let (_home, paths) = home(&core, StatsSettings::default());
    let (worker, mut window) = start(&paths).await;
    let script = async {
        window
            .until(|event| matches!(event, Event::Core(CoreState::Attached { .. })))
            .await;
        tokio::time::timeout(Duration::from_secs(10), async {
            while tapped(&core).is_empty() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the statistics subscribe with no window watching");
        stop(&mut window).await;
    };
    let (finished, ()) = tokio::join!(worker, script);
    assert_eq!(
        (finished.is_ok(), tapped(&core)),
        (true, vec!["/connections?interval=5000".to_owned()])
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn with_statistics_off_the_connections_page_alone_subscribes() {
    let core = core(SNAPSHOTS).await;
    let off = StatsSettings {
        enable: false,
        ..StatsSettings::default()
    };
    let (_home, paths) = home(&core, off);
    let (worker, mut window) = start(&paths).await;
    let script = async {
        window
            .until(|event| matches!(event, Event::Core(CoreState::Attached { .. })))
            .await;
        // The stand-in speaks no WebSocket for traffic: its loss shows the worker took the
        // commands sent before it, the tap's start among them.
        window
            .commands
            .send(Command::Watch(Feed::Traffic, Switch::On))
            .unwrap();
        window
            .until(|event| *event == Event::FeedLost(Feed::Traffic))
            .await;
        let before = tapped(&core);
        window
            .commands
            .send(Command::Watch(Feed::Connections, Switch::On))
            .unwrap();
        window
            .until(|event| matches!(event, Event::Connections(_)))
            .await;
        stop(&mut window).await;
        before
    };
    let (finished, unwatched) = tokio::join!(worker, script);
    assert_eq!(
        (
            finished.is_ok(),
            unwatched,
            tapped(&core),
            paths.stats_dir().exists(),
        ),
        (
            true,
            Vec::<String>::new(),
            vec!["/connections?interval=1000".to_owned()],
            false
        )
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn clearing_forgets_the_statistics_and_their_files() {
    let core = core(SNAPSHOTS).await;
    let (_home, paths) = home(&core, StatsSettings::default());
    // A day written before, which the clear must delete from disk.
    let yesterday = today().yesterday().unwrap();
    std::fs::create_dir_all(paths.stats_dir()).unwrap();
    std::fs::write(
        paths.stats_dir().join(format!("{yesterday}.json")),
        r#"{"version":1,"total":{"upload":1}}"#,
    )
    .unwrap();
    let (worker, mut window) = start(&paths).await;
    let script = async {
        window
            .until(|event| matches!(event, Event::Core(CoreState::Attached { .. })))
            .await;
        window
            .commands
            .send(Command::Watch(Feed::Stats, Switch::On))
            .unwrap();
        window
            .until(|event| {
                matches!(event, Event::Stats(report) | Event::SavedStats(report) if report.today == expected())
            })
            .await;
        // Not watched any more, the clear still sends the report as it now stands, then its
        // notice. Without the clear, the totals would be written on the way out.
        window
            .commands
            .send(Command::Watch(Feed::Stats, Switch::Off))
            .unwrap();
        window.commands.send(Command::ClearStats).unwrap();
        let cleared = loop {
            match window.events.recv().await {
                Some(Event::SavedStats(report)) => break report,
                Some(_) => {}
                None => panic!("the worker stopped before it answered the clear"),
            }
        };
        window
            .until(|event| matches!(event, Event::Notice(..)))
            .await;
        stop(&mut window).await;
        cleared
    };
    let (finished, cleared) = tokio::join!(worker, script);
    let files: Vec<_> = std::fs::read_dir(paths.stats_dir())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    let left = Ledger::open(&paths, cleared.day, Keep::Month).report(Arc::default());
    assert_eq!(
        (
            finished.is_ok(),
            cleared.today,
            cleared.closed.len(),
            files.len(),
            left.today
        ),
        (true, DayTotals::default(), 0, 0, DayTotals::default())
    );
}

/// A core that does not start leaves the statistics saved so far readable.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn saved_statistics_show_with_no_core_running() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    Settings {
        core: CoreSettings {
            source: zone_core::CoreSource::Managed {
                binary: Some(home.path().join("no-such-mihomo")),
            },
            ..CoreSettings::default()
        },
        ..Settings::default()
    }
    .save(&paths.settings_file())
    .unwrap();
    std::fs::create_dir_all(paths.stats_dir()).unwrap();
    let saved = today();
    std::fs::write(
        paths.stats_dir().join(format!("{saved}.json")),
        r#"{"version":1,"total":{"upload":5,"download":7,"connections":1}}"#,
    )
    .unwrap();
    let (worker, mut window) = start(&paths).await;
    let script = async {
        window
            .until(|event| matches!(event, Event::StartFailed(..)))
            .await;
        window
            .commands
            .send(Command::Watch(Feed::Stats, Switch::On))
            .unwrap();
        let total = loop {
            match window.events.recv().await {
                // The saved day's, as today or, past midnight, as the day before.
                Some(Event::SavedStats(report)) => {
                    break match report.day == saved {
                        true => report.today.total,
                        false => report
                            .history
                            .iter()
                            .find(|(day, _)| *day == saved)
                            .map(|(_, totals)| totals.total)
                            .unwrap_or_default(),
                    };
                }
                Some(_) => {}
                None => panic!("the worker stopped before it sent the statistics"),
            }
        };
        stop(&mut window).await;
        total
    };
    let (finished, total) = tokio::join!(worker, script);
    assert_eq!(
        (finished.is_ok(), total),
        (
            true,
            Tally {
                upload: 5,
                download: 7,
                connections: 1
            }
        )
    );
}

/// One snapshot that does not decode leaves the stream open: the counts go on from the one
/// before it, and add up as without it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_snapshot_that_does_not_decode_loses_no_traffic() {
    const WITH_A_BAD_ONE: &[&str] = &[SNAPSHOTS[0], SNAPSHOTS[1], "not a snapshot", SNAPSHOTS[2]];
    let core = core(WITH_A_BAD_ONE).await;
    let (_home, paths) = home(&core, StatsSettings::default());
    let (worker, mut window) = start(&paths).await;
    let script = async {
        window
            .until(|event| matches!(event, Event::Core(CoreState::Attached { .. })))
            .await;
        window
            .commands
            .send(Command::Watch(Feed::Stats, Switch::On))
            .unwrap();
        let added_up = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                match window.events.recv().await {
                    Some(Event::Stats(report) | Event::SavedStats(report))
                        if report.today == expected() =>
                    {
                        break;
                    }
                    Some(_) => {}
                    None => panic!("the worker stopped before the statistics added up"),
                }
            }
        })
        .await
        .is_ok();
        stop(&mut window).await;
        added_up
    };
    let (finished, added_up) = tokio::join!(worker, script);
    assert_eq!((finished.is_ok(), added_up), (true, true));
}
