//! The connections page's Closed tab, and the statistics settings.

use std::{collections::BTreeMap, sync::Arc};

use gpui_kit::{AppContext as _, TestAppContext, test::TestWindowExt as _};
use zone_core::{
    Breakdown, Closed, CoreSettings, DayTotals, Keep, Report, Settings, StatsSettings, Switch,
    Tally,
};

use super::{
    Ui,
    connections::{NEWER, OLDER, connection},
    page_support::{headers, labels, right_click_in_row},
    settings::{choose, open, saved},
};
use crate::{
    bridge::{Command, Event, Feed},
    format::{bytes, rate},
};

/// Show the connections page's tab at `index`: Active, Closed, Statistics.
fn tab(ui: &mut Ui, index: usize) {
    ui.act(|window, cx| window.within("connections-tabs").click(index, cx));
}

/// A report of no traffic, with `a` closed a minute ago and `b` just now.
fn closed_two() -> Event {
    let now = jiff::Timestamp::now().as_second();
    Event::Stats(Box::new(Report {
        day: jiff::civil::date(2026, 12, 14),
        today: DayTotals::default(),
        history: Arc::default(),
        closed: vec![
            Closed {
                connection: connection("a", "example.com", "tcp", &["DIRECT"], (1, 2), OLDER),
                closed_at: now - 60,
            },
            Closed {
                connection: connection("b", "", "udp", &["DIRECT"], (3, 4), NEWER),
                closed_at: now - 5,
            },
        ],
    }))
}

#[gpui_kit::test]
fn the_closed_tab_watches_the_statistics_instead(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.sent();
    ui.click("nav-connections");
    ui.sent();
    tab(&mut ui, 1);
    let closed = ui.sent();
    tab(&mut ui, 0);
    assert_eq!(
        (closed, ui.sent()),
        (
            vec![
                Command::Watch(Feed::Connections, Switch::Off),
                Command::Watch(Feed::Stats, Switch::On),
            ],
            vec![
                Command::Watch(Feed::Stats, Switch::Off),
                Command::Watch(Feed::Connections, Switch::On),
            ],
        )
    );
}

#[gpui_kit::test]
fn closed_connections_show_the_latest_first_and_cannot_be_closed(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.click("nav-connections");
    tab(&mut ui, 1);
    ui.receive(closed_two());
    let hosts = labels(&mut ui, "connection-host");
    let columns = headers(&mut ui);
    right_click_in_row(&mut ui, 0, "connection-host");
    assert_eq!(
        (
            hosts,
            columns,
            ui.try_find("connection-menu-details").is_some(),
            ui.try_find("connection-menu-close").is_some(),
        ),
        (
            vec!["93.184.216.34:443".to_owned(), "example.com".into()],
            [
                "Host", "Network", "Type", "Chains", "Rule", "Upload", "Download", "Ended",
            ]
            .map(String::from)
            .to_vec(),
            true,
            false,
        )
    );
}

#[gpui_kit::test]
fn the_statistics_settings_save_and_clear_asks_first(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    open(&mut ui, &Settings::default(), "data");
    ui.click("settings-stats-enable");
    let off = saved(&mut ui);
    choose(&mut ui, "settings-stats-keep", &["down"]);
    let quarter = saved(&mut ui);
    ui.click("settings-stats-clear");
    let asked = ui.sent();
    ui.click("settings-stats-clear-confirm");
    let switched_off = |keep: Keep| Settings {
        core: CoreSettings {
            stats: StatsSettings {
                enable: false,
                keep,
            },
            ..CoreSettings::default()
        },
        ..Settings::default()
    };
    assert_eq!(
        (off, quarter, asked, ui.sent()),
        (
            switched_off(Keep::Month),
            switched_off(Keep::Quarter),
            Vec::new(),
            vec![Command::ClearStats],
        )
    );
}

fn tally(upload: u64, download: u64, connections: u64) -> Tally {
    Tally {
        upload,
        download,
        connections,
    }
}

/// A day whose hosts and proxies moved `hosts`, and whose total adds `unseen` to that.
fn day(hosts: &[(&str, Tally)], unseen: Tally) -> DayTotals {
    let shown = hosts
        .iter()
        .fold(Tally::default(), |sum, (_, tally)| sum.plus(*tally));
    DayTotals {
        total: shown.plus(unseen),
        host: Breakdown {
            rows: hosts
                .iter()
                .map(|(host, tally)| ((*host).to_owned(), *tally))
                .collect(),
            other: Tally::default(),
        },
        proxy: Breakdown {
            rows: BTreeMap::from([("DIRECT".to_owned(), shown)]),
            other: Tally::default(),
        },
        ..DayTotals::default()
    }
}

/// Today with two hosts and bytes no connection showed, and three days ago with a third host.
fn report() -> Event {
    let today = jiff::civil::date(2026, 12, 14);
    Event::Stats(Box::new(Report {
        day: today,
        today: day(
            &[("a.test", tally(50, 100, 0)), ("b.test", tally(50, 60, 1))],
            tally(30, 40, 0),
        ),
        history: Arc::new(vec![(
            jiff::civil::date(2026, 12, 11),
            day(&[("c.test", tally(5, 5, 1))], Tally::default()),
        )]),
        closed: Vec::new(),
    }))
}

fn row(name: &str, tally: Tally) -> String {
    format!(
        "{name} ↓ {} ↑ {} Σ {} · {}",
        bytes(tally.download),
        bytes(tally.upload),
        bytes(tally.upload + tally.download),
        tally.connections
    )
}

/// The window on the Statistics tab, with what opening it asked for already read.
fn on_statistics(cx: &mut TestAppContext) -> Ui<'_> {
    let mut ui = Ui::open(cx);
    ui.click("nav-connections");
    tab(&mut ui, 2);
    ui.sent();
    ui
}

#[gpui_kit::test]
fn statistics_rank_hosts_and_say_what_no_connection_showed(cx: &mut TestAppContext) {
    let mut ui = on_statistics(cx);
    let empty = ui.try_find("stats-empty").is_some();
    ui.receive(report());
    assert_eq!(
        (
            empty,
            labels(&mut ui, "stats-row"),
            labels(&mut ui, "stats-summary"),
            labels(&mut ui, "stats-unattributed"),
            ui.try_find("stats-off").is_some(),
        ),
        (
            true,
            vec![
                row("a.test", tally(50, 100, 0)),
                row("b.test", tally(50, 60, 1)),
            ],
            vec![format!(
                "↓ {}  ↑ {}  · 1 connections",
                bytes(200),
                bytes(130)
            )],
            vec![format!(
                "{} is not broken down: connections that opened and closed between two snapshots, \
                 and the last bytes of those that closed.",
                bytes(70)
            )],
            false,
        )
    );
}

#[gpui_kit::test]
fn the_range_and_the_breakdown_change_the_rows_without_asking_the_worker(cx: &mut TestAppContext) {
    let mut ui = on_statistics(cx);
    ui.receive(report());
    ui.click("stats-range-week");
    let week = labels(&mut ui, "stats-row");
    ui.click("stats-dim-proxy");
    let proxies = labels(&mut ui, "stats-row");
    assert_eq!(
        (week, proxies, ui.sent()),
        (
            vec![
                row("a.test", tally(50, 100, 0)),
                row("b.test", tally(50, 60, 1)),
                row("c.test", tally(5, 5, 1)),
            ],
            vec![row("DIRECT", tally(105, 165, 2))],
            Vec::new(),
        )
    );
}

#[gpui_kit::test]
fn the_tab_says_when_statistics_are_off(cx: &mut TestAppContext) {
    let mut ui = on_statistics(cx);
    ui.receive(Event::Settings(Box::new(Settings {
        core: CoreSettings {
            stats: StatsSettings {
                enable: false,
                ..StatsSettings::default()
            },
            ..CoreSettings::default()
        },
        ..Settings::default()
    })));
    assert_eq!(
        labels(&mut ui, "stats-off"),
        ["Traffic statistics are off. Turn them on in Settings → Data."]
    );
}

/// Traffic that no connection showed is not "no traffic": the list is left empty, and the line on
/// it says what moved.
#[gpui_kit::test]
fn a_range_with_only_unattributed_traffic_is_not_called_empty(cx: &mut TestAppContext) {
    let mut ui = on_statistics(cx);
    ui.receive(Event::Stats(Box::new(Report {
        day: jiff::civil::date(2026, 12, 14),
        today: day(&[], tally(30, 40, 0)),
        history: Arc::default(),
        closed: Vec::new(),
    })));
    assert_eq!(
        (
            ui.try_find("stats-empty").is_some(),
            ui.try_find("stats-unattributed").is_some(),
            labels(&mut ui, "stats-row"),
        ),
        (false, true, Vec::<String>::new())
    );
}

/// Back on Active after a while away, no snapshot arrived in between: the first one has no speed
/// rather than all that moved meanwhile as one second's.
#[gpui_kit::test]
fn speeds_start_again_after_another_tab(cx: &mut TestAppContext) {
    let snapshot = |download: u64| {
        Event::Connections(Box::new(mihomo_client::Connections {
            download_total: download,
            upload_total: 0,
            connections: vec![connection(
                "a",
                "example.com",
                "tcp",
                &["DIRECT"],
                (0, download),
                OLDER,
            )],
            memory: 0,
        }))
    };
    let mut ui = Ui::open(cx);
    ui.click("nav-connections");
    ui.receive(snapshot(100));
    ui.receive(snapshot(150));
    let before = labels(&mut ui, "connection-download_speed");
    tab(&mut ui, 2);
    tab(&mut ui, 0);
    ui.receive(snapshot(60_000));
    let back = labels(&mut ui, "connection-download_speed");
    ui.receive(snapshot(60_100));
    assert_eq!(
        (before, back, labels(&mut ui, "connection-download_speed")),
        (vec![rate(50)], vec![rate(0)], vec![rate(100)])
    );
}

/// With a week kept, the 30-day range would show that week alone: it is left out, and one picked
/// before the retention was shortened shows the week.
#[gpui_kit::test]
fn a_range_longer_than_the_days_kept_is_left_out(cx: &mut TestAppContext) {
    let mut ui = on_statistics(cx);
    ui.receive(report());
    ui.click("stats-range-week");
    let week = labels(&mut ui, "stats-row");
    ui.click("stats-range-month");
    let offered = ui.try_find("stats-range-month").is_some();
    ui.receive(Event::Settings(Box::new(Settings {
        core: CoreSettings {
            stats: StatsSettings {
                keep: Keep::Week,
                ..StatsSettings::default()
            },
            ..CoreSettings::default()
        },
        ..Settings::default()
    })));
    ui.frames();
    assert_eq!(
        (
            offered,
            ui.try_find("stats-range-month").is_some(),
            labels(&mut ui, "stats-row"),
        ),
        (true, false, week)
    );
}

/// More rows than the window shows make the list's content as tall as all of them, so it scrolls
/// down to the last: the content is not squeezed into the view's height with rows past its end.
#[gpui_kit::test]
fn a_long_ranking_holds_its_last_row(cx: &mut TestAppContext) {
    let mut ui = on_statistics(cx);
    let hosts: Vec<(String, Tally)> = (0..100)
        .map(|index| (format!("host-{index:03}.test"), tally(10, 10, 1)))
        .collect();
    let hosts: Vec<(&str, Tally)> = hosts
        .iter()
        .map(|(host, tally)| (host.as_str(), *tally))
        .collect();
    ui.receive(Event::Stats(Box::new(Report {
        day: jiff::civil::date(2026, 12, 14),
        today: day(&hosts, Tally::default()),
        history: Arc::default(),
        closed: Vec::new(),
    })));
    let (content, last) = ui
        .cx
        .update_window(ui.window, |_, window, cx| {
            window.render_frame(cx);
            (
                window.find_all("stats-rows")[0].bounds(),
                window.find_all("stats-row").last().map(|row| row.bounds()),
            )
        })
        .expect("the window closed");
    let last = last.expect("no rows were drawn");
    assert!(
        last.bottom() <= content.bottom(),
        "the last row ({last:?}) is past the end of the content ({content:?})"
    );
}
