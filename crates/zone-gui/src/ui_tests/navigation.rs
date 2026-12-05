use gpui_kit::TestAppContext;
use mihomo_client::Traffic;
use zone_core::{CoreState, Settings, SidebarLayout, Switch, UiSettings};

use super::{Ui, save};
use crate::{
    app::Page,
    bridge::{Command, Data, Event, Feed},
};

#[gpui_kit::test]
fn opening_asks_for_home_data_and_the_sidebar_meter(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    let mut sent = ui.sent();
    sent.sort_by_key(|command| format!("{command:?}"));
    assert_eq!(
        sent,
        vec![
            Command::Refresh(Data::Configs),
            Command::Refresh(Data::Proxies),
            Command::Refresh(Data::ProxyProviders),
            Command::Watch(Feed::Memory, Switch::On),
            Command::Watch(Feed::Traffic, Switch::On),
        ]
    );
}

#[gpui_kit::test]
fn the_sidebar_switches_pages_and_their_feeds(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.sent();
    ui.click("nav-connections");
    let to_connections = ui.sent();
    ui.click("nav-rules");
    let to_rules = ui.sent();
    assert_eq!(
        (ui.read(|view, _| view.page), to_connections, to_rules),
        (
            Page::Rules,
            vec![
                Command::Watch(Feed::Memory, Switch::Off),
                Command::Watch(Feed::Connections, Switch::On),
            ],
            vec![
                Command::Refresh(Data::Rules),
                Command::Refresh(Data::RuleProviders),
                Command::Watch(Feed::Connections, Switch::Off),
            ],
        )
    );
}

#[gpui_kit::test]
fn the_sidebar_graphs_the_traffic_under_its_rates(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    let first = ui.try_find("sidebar-traffic-graph").is_some();
    [(1024, 2048), (3072, 4096)]
        .into_iter()
        .for_each(|(up, down)| {
            ui.receive(Event::Traffic(Traffic {
                up,
                down,
                up_total: 0,
                down_total: 0,
            }));
        });
    let rates = ui.find("traffic-meter").label().map(str::to_owned);
    assert_eq!(
        (first, ui.try_find("sidebar-traffic-graph").is_some(), rates),
        (false, true, Some("↑ 3.0 KB/s ↓ 4.0 KB/s".into()))
    );
}

fn with_sidebar(sidebar: SidebarLayout) -> Settings {
    Settings {
        ui: UiSettings {
            sidebar,
            ..UiSettings::default()
        },
        ..Settings::default()
    }
}

#[gpui_kit::test]
fn the_sidebar_folds_to_its_icons_and_saves_that(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.receive(Event::Core(CoreState::Stopped));
    ui.receive(Event::Settings(Box::default()));
    ui.sent();
    let wide = ui.find("nav-home").bounds().size.width;
    ui.click("sidebar-toggle");
    let collapse = ui.sent();
    ui.receive(Event::Settings(Box::new(with_sidebar(
        SidebarLayout::Collapsed,
    ))));
    // The folded row's name and tooltip are the kit's `SidebarMenuItem`'s, on an element of its
    // own that tests cannot query.
    let collapsed = (
        ui.find("nav-home").bounds().size.width < wide,
        ui.try_find("traffic-meter").is_some(),
    );
    ui.click("sidebar-toggle");
    assert_eq!(
        (collapse, collapsed, ui.sent()),
        (
            vec![save(
                Settings::default(),
                with_sidebar(SidebarLayout::Collapsed)
            )],
            (true, false),
            // The first save is not answered yet, so this one builds on it.
            vec![save(
                with_sidebar(SidebarLayout::Collapsed),
                Settings::default()
            )],
        )
    );
}

#[gpui_kit::test]
fn the_sidebar_is_not_saved_before_the_worker_reports_the_settings(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.sent();
    ui.click("sidebar-toggle");
    let starting = ui.sent();
    // A started session reports the core's state first, then the settings.
    ui.receive(Event::Core(CoreState::Running {
        version: "1.19.34".into(),
    }));
    ui.click("sidebar-toggle");
    assert_eq!((starting, ui.sent()), (vec![], vec![]));
}

#[gpui_kit::test]
fn the_title_bar_follows_the_core(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    let status = |ui: &mut Ui| {
        ui.find("core-status")
            .label()
            .map(|label| label.to_string())
    };
    let stopped = status(&mut ui);
    ui.receive(Event::Core(CoreState::Running {
        version: "1.19.34".into(),
    }));
    let running = status(&mut ui);
    let failure_before = ui.try_find("start-failed-reason").is_some();
    ui.receive(Event::StartFailed("no mihomo binary found".into()));
    assert_eq!(
        (
            stopped,
            running,
            failure_before,
            ui.try_find("start-failed-reason").is_some(),
        ),
        (
            Some("Core not running".into()),
            Some("Core 1.19.34".into()),
            false,
            true,
        )
    );
}
