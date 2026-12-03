use gpui_kit::TestAppContext;
use zone_core::{CoreState, Switch};

use super::Ui;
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
