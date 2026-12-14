//! The connections page's Closed tab, and the statistics settings.

use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use gpui_kit::TestAppContext;
use zone_core::{Closed, CoreSettings, DayTotals, Keep, Report, Settings, StatsSettings, Switch};

use super::{
    Ui,
    connections::{NEWER, OLDER, connection},
    page_support::{headers, labels, right_click_in_row},
    settings::{choose, open, saved},
};
use crate::bridge::{Command, Event, Feed};

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as i64)
}

/// A report of no traffic, with `a` closed a minute ago and `b` just now.
fn closed_two() -> Event {
    let now = now();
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
    ui.click("connections-tab-closed");
    let closed = ui.sent();
    ui.click("connections-tab-active");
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
    ui.click("connections-tab-closed");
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
    let stats = |enable: bool, keep: Keep| Settings {
        core: CoreSettings {
            stats: StatsSettings { enable, keep },
            ..CoreSettings::default()
        },
        ..Settings::default()
    };
    assert_eq!(
        (off, quarter, asked, ui.sent()),
        (
            stats(false, Keep::Month),
            stats(false, Keep::Quarter),
            Vec::new(),
            vec![Command::ClearStats],
        )
    );
}
