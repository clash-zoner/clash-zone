use std::time::Duration;

use gpui_kit::{AppContext as _, TestAppContext};
use mihomo_client::{Connection, Connections, Metadata};
use zone_core::{ColumnPreference, CoreState, Settings, Switch, UiSettings};

use super::{
    Ui,
    page_support::{
        click_sort, double_click_in_row, headers, labels, press, right_click_in_row, type_into,
        wait,
    },
};
use crate::bridge::{Command, Event, Feed};

/// Both long before any clock the tests run on, ten minutes apart: the later one is the newer.
const OLDER: &str = "2020-01-01T00:00:00+00:00";
const NEWER: &str = "2020-01-01T00:10:00+00:00";

fn connection(
    id: &str,
    host: &str,
    network: &str,
    chains: &[&str],
    bytes: (u64, u64),
    start: &str,
) -> Connection {
    Connection {
        id: id.into(),
        metadata: Metadata {
            network: network.into(),
            kind: "HTTPS".into(),
            source_ip: "192.168.1.2".into(),
            source_port: "50000".into(),
            destination_ip: "93.184.216.34".into(),
            destination_port: "443".into(),
            host: host.into(),
            sniff_host: String::new(),
            remote_destination: String::new(),
            inbound_name: "DEFAULT-MIXED".into(),
            dns_mode: "normal".into(),
            process: "firefox".into(),
            process_path: String::new(),
        },
        upload: bytes.0,
        download: bytes.1,
        start: start.into(),
        chains: chains.iter().map(|chain| (*chain).into()).collect(),
        rule: "DomainSuffix".into(),
        rule_payload: host.into(),
    }
}

/// A snapshot whose totals are the given (download, upload).
fn snapshot(totals: (u64, u64), connections: Vec<Connection>) -> Event {
    Event::Connections(Box::new(Connections {
        download_total: totals.0,
        upload_total: totals.1,
        connections,
        memory: 0,
    }))
}

/// Two connections: `a` to a named host through a chain, the older; `b` to a bare address, newer.
fn two(a_bytes: (u64, u64)) -> Vec<Connection> {
    vec![
        connection(
            "a",
            "example.com",
            "tcp",
            &["node", "Auto", "Proxy"],
            a_bytes,
            OLDER,
        ),
        connection("b", "", "udp", &["DIRECT"], (0, 0), NEWER),
    ]
}

/// The table's columns, in the order of a fresh table.
const COLUMN_KEYS: [&str; 10] = [
    "host",
    "network",
    "type",
    "chains",
    "rule",
    "upload",
    "download",
    "upload_speed",
    "download_speed",
    "age",
];

/// The settings of a user whose ten columns are all 60 wide, so every one fits the window and
/// the table draws all of them.
fn narrow_columns() -> Settings {
    Settings {
        ui: UiSettings {
            connection_columns: COLUMN_KEYS
                .map(|key| ColumnPreference {
                    key: key.into(),
                    width: 60,
                    visible: true,
                })
                .to_vec(),
            ..UiSettings::default()
        },
        ..Settings::default()
    }
}

/// A window the worker has reported these settings to, on the home page.
fn open_with(cx: &mut TestAppContext, settings: Settings) -> Ui<'_> {
    let mut ui = Ui::open(cx);
    ui.receive(Event::Settings(Box::new(settings)));
    ui.sent();
    ui
}

/// A window the worker has reported narrow columns to, on the home page.
fn open(cx: &mut TestAppContext) -> Ui<'_> {
    open_with(cx, narrow_columns())
}

/// The window on the connections page, with what opening it asked for already read.
fn on_connections(cx: &mut TestAppContext) -> Ui<'_> {
    let mut ui = open(cx);
    ui.click("nav-connections");
    ui.sent();
    ui
}

fn label(ui: &mut Ui, id: &str) -> Option<String> {
    ui.find(id).label().map(|label| label.to_string())
}

#[gpui_kit::test]
fn opening_watches_connections_and_rows_show_newest_first_with_speeds(cx: &mut TestAppContext) {
    let mut ui = open(cx);
    ui.click("nav-connections");
    let opening = ui.sent();
    ui.receive(snapshot((3072, 1024), two((100, 1000))));
    let first_speeds = labels(&mut ui, "connection-download_speed");
    ui.receive(snapshot((3072, 1024), two((150, 4072))));
    assert_eq!(
        (
            opening,
            labels(&mut ui, "connection-host"),
            labels(&mut ui, "connection-network"),
            labels(&mut ui, "connection-chains"),
            labels(&mut ui, "connection-rule"),
            labels(&mut ui, "connection-download"),
            first_speeds,
            labels(&mut ui, "connection-download_speed"),
            labels(&mut ui, "connection-upload_speed"),
            label(&mut ui, "connections-count"),
            label(&mut ui, "connections-totals"),
        ),
        (
            vec![
                Command::Watch(Feed::Memory, Switch::Off),
                Command::Watch(Feed::Connections, Switch::On),
            ],
            vec!["93.184.216.34:443".to_owned(), "example.com".into()],
            vec!["UDP".to_owned(), "TCP".into()],
            vec!["DIRECT".to_owned(), "Proxy → Auto → node".into()],
            vec![
                "DomainSuffix".to_owned(),
                "DomainSuffix(example.com)".into(),
            ],
            vec!["0 B".to_owned(), "4.0 KB".into()],
            vec!["0 B/s".to_owned(), "0 B/s".into()],
            vec!["0 B/s".to_owned(), "3.0 KB/s".into()],
            vec!["0 B/s".to_owned(), "50 B/s".into()],
            Some("2 connections".into()),
            Some("↓ 3.0 KB  ↑ 1.0 KB".into()),
        )
    );
}

#[gpui_kit::test]
fn the_filter_and_the_transport_buttons_narrow_the_rows(cx: &mut TestAppContext) {
    let mut ui = on_connections(cx);
    ui.receive(snapshot((0, 0), two((0, 0))));
    type_into(&mut ui, "connections-filter", "EXAMPLE");
    let by_host = labels(&mut ui, "connection-host");
    (0..7).for_each(|_| press(&mut ui, "backspace"));
    type_into(&mut ui, "connections-filter", "direct");
    let by_chain = labels(&mut ui, "connection-host");
    (0..6).for_each(|_| press(&mut ui, "backspace"));
    ui.click("connections-tcp");
    let tcp = labels(&mut ui, "connection-host");
    ui.click("connections-udp");
    let udp = labels(&mut ui, "connection-host");
    ui.click("connections-all");
    assert_eq!(
        (
            by_host,
            by_chain,
            tcp,
            udp,
            labels(&mut ui, "connection-host")
        ),
        (
            vec!["example.com".to_owned()],
            vec!["93.184.216.34:443".to_owned()],
            vec!["example.com".to_owned()],
            vec!["93.184.216.34:443".to_owned()],
            vec!["93.184.216.34:443".to_owned(), "example.com".into()],
        )
    );
}

#[gpui_kit::test]
fn clicking_a_header_sorts_the_rows_by_that_column(cx: &mut TestAppContext) {
    // Three columns, wide enough to hold a header and its sort icon.
    let mut few = narrow_columns();
    few.ui
        .connection_columns
        .iter_mut()
        .for_each(|column| match column.key.as_str() {
            "host" | "download" | "age" => column.width = 160,
            _ => column.visible = false,
        });
    let mut ui = open_with(cx, few);
    ui.click("nav-connections");
    ui.sent();
    ui.receive(snapshot((0, 0), two((0, 5000))));
    let download = headers(&mut ui)
        .iter()
        .position(|header| header == "Download")
        .expect("a download column");
    click_sort(&mut ui, download);
    let descending = labels(&mut ui, "connection-host");
    click_sort(&mut ui, download);
    let ascending = labels(&mut ui, "connection-host");
    ui.receive(snapshot((0, 0), two((0, 9000))));
    assert_eq!(
        (descending, ascending, labels(&mut ui, "connection-host")),
        (
            vec!["example.com".to_owned(), "93.184.216.34:443".into()],
            vec!["93.184.216.34:443".to_owned(), "example.com".into()],
            vec!["93.184.216.34:443".to_owned(), "example.com".into()],
        )
    );
}

#[gpui_kit::test]
fn a_connections_details_open_in_a_sheet_that_closes_it(cx: &mut TestAppContext) {
    let mut ui = on_connections(cx);
    ui.receive(snapshot((0, 0), two((100, 1000))));
    double_click_in_row(&mut ui, 1, "connection-host");
    let shown = [
        "detail-host",
        "detail-chains",
        "detail-process",
        "detail-rule",
        "detail-upload",
    ]
    .map(|id| label(&mut ui, id));
    ui.click("connection-close");
    assert_eq!(
        (shown, ui.sent()),
        (
            [
                Some("example.com".to_owned()),
                Some("Proxy → Auto → node".into()),
                Some("firefox".into()),
                Some("DomainSuffix".into()),
                Some("100 B".into()),
            ],
            vec![Command::CloseConnection("a".into())]
        )
    );
}

#[gpui_kit::test]
fn a_rows_context_menu_closes_that_connection(cx: &mut TestAppContext) {
    let mut ui = on_connections(cx);
    ui.receive(snapshot((0, 0), two((0, 0))));
    right_click_in_row(&mut ui, 0, "connection-host");
    ui.click("connection-menu-close");
    assert_eq!(ui.sent(), vec![Command::CloseConnection("b".into())]);
}

#[gpui_kit::test]
fn closing_all_waits_for_the_confirmation(cx: &mut TestAppContext) {
    let mut ui = on_connections(cx);
    ui.receive(snapshot((0, 0), two((0, 0))));
    ui.click("close-all");
    let asked = ui.sent();
    ui.click("close-all-cancel");
    let cancelled = ui.sent();
    ui.click("close-all");
    ui.click("close-all-confirm");
    assert_eq!(
        (asked, cancelled, ui.sent()),
        (vec![], vec![], vec![Command::CloseAllConnections])
    );
}

#[gpui_kit::test]
fn a_dropped_feed_shows_reconnecting_until_a_snapshot_arrives(cx: &mut TestAppContext) {
    let mut ui = on_connections(cx);
    ui.receive(snapshot((0, 0), two((0, 0))));
    let before = ui.try_find("connections-stale").is_some();
    ui.receive(Event::FeedLost(Feed::Connections));
    let lost = label(&mut ui, "connections-stale");
    ui.receive(snapshot((0, 0), two((0, 0))));
    assert_eq!(
        (before, lost, ui.try_find("connections-stale").is_some()),
        (false, Some("Reconnecting…".into()), false)
    );
}

#[gpui_kit::test]
fn hiding_a_column_is_saved_once_the_columns_stand_still(cx: &mut TestAppContext) {
    let mut ui = open(cx);
    ui.receive(Event::Core(CoreState::Running {
        version: "1.19.34".into(),
    }));
    ui.click("nav-connections");
    ui.sent();
    let before = headers(&mut ui).len();
    ui.click("connection-columns");
    ui.click("connection-column-network");
    let at_once = ui.sent();
    wait(&mut ui, Duration::from_millis(900));
    let mut hidden = narrow_columns();
    hidden.ui.connection_columns[1].visible = false;
    assert_eq!(
        (before, headers(&mut ui).len(), at_once, ui.sent()),
        (10, 9, vec![], vec![Command::SaveSettings(Box::new(hidden))])
    );
}

/// The connections page over a running core with the network column just hidden, before the
/// columns stood still long enough to be saved; and the settings that save will hold.
fn network_just_hidden(cx: &mut TestAppContext) -> (Ui<'_>, Settings) {
    let mut ui = open(cx);
    ui.receive(Event::Core(CoreState::Running {
        version: "1.19.34".into(),
    }));
    ui.click("nav-connections");
    ui.click("connection-columns");
    ui.click("connection-column-network");
    ui.sent();
    let mut hidden = narrow_columns();
    hidden.ui.connection_columns[1].visible = false;
    (ui, hidden)
}

/// The settings saves among the commands sent since the last look.
fn saves(ui: &mut Ui) -> Vec<Command> {
    ui.sent()
        .into_iter()
        .filter(|command| matches!(command, Command::SaveSettings(_)))
        .collect()
}

#[gpui_kit::test]
fn leaving_the_page_saves_the_columns_at_once(cx: &mut TestAppContext) {
    let (mut ui, hidden) = network_just_hidden(cx);
    ui.click("nav-home");
    let on_leaving = saves(&mut ui);
    wait(&mut ui, Duration::from_millis(900));
    assert_eq!(
        (on_leaving, saves(&mut ui)),
        (vec![Command::SaveSettings(Box::new(hidden))], vec![])
    );
}

#[gpui_kit::test]
fn closing_the_window_saves_the_columns_at_once(cx: &mut TestAppContext) {
    let (mut ui, hidden) = network_just_hidden(cx);
    ui.cx
        .update_window(ui.window, |_, window, _| window.remove_window())
        .expect("the window closed");
    ui.settle();
    assert_eq!(
        saves(&mut ui),
        vec![Command::SaveSettings(Box::new(hidden))]
    );
}

#[gpui_kit::test]
fn saved_columns_come_back_in_their_order_with_their_visibility(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    let mut saved = narrow_columns();
    // Duration first, and the host hidden.
    saved.ui.connection_columns.rotate_right(1);
    saved.ui.connection_columns[1].visible = false;
    ui.receive(Event::Settings(Box::new(saved)));
    ui.click("nav-connections");
    ui.settle();
    assert_eq!(
        headers(&mut ui),
        [
            "Duration",
            "Network",
            "Type",
            "Chains",
            "Rule",
            "Upload",
            "Download",
            "Upload speed",
            "Download speed",
        ]
        .map(String::from)
    );
}
