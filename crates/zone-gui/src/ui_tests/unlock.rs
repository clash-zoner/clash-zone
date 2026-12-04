use std::time::Duration;

use gpui_kit::TestAppContext;
use jiff::tz::TimeZone;
use zone_core::{CoreState, Switch, UnlockCheckResult, UnlockService, UnlockStatus};

use super::Ui;
use crate::{
    bridge::{Command, Data, Event, Feed},
    format,
};

const CHECKED_AT: u64 = 1_796_340_600;

fn result(service: UnlockService, status: UnlockStatus, checked_at: u64) -> Event {
    Event::Unlock(UnlockCheckResult {
        service,
        status,
        checked_at,
    })
}

/// The page with the core running, and the commands of getting there forgotten.
fn open_unlock(ui: &mut Ui) {
    ui.click("nav-unlock");
    ui.receive(Event::Core(CoreState::Running {
        version: "1.19.34".into(),
    }));
    ui.sent();
}

fn label(ui: &mut Ui, id: &str) -> Option<String> {
    ui.find(id).label().map(str::to_owned)
}

#[gpui_kit::test]
fn opening_the_page_loads_the_saved_results(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.sent();
    ui.click("nav-unlock");
    assert_eq!(
        ui.sent(),
        vec![
            Command::Refresh(Data::Unlock),
            Command::Watch(Feed::Memory, Switch::Off),
        ]
    );
}

#[gpui_kit::test]
fn the_rows_show_each_services_result(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.click("nav-unlock");
    [
        result(
            UnlockService::Netflix,
            UnlockStatus::Unlocked {
                region: Some("JP".into()),
            },
            CHECKED_AT,
        ),
        result(
            UnlockService::DisneyPlus,
            UnlockStatus::Partial { region: None },
            CHECKED_AT,
        ),
        result(UnlockService::Spotify, UnlockStatus::Blocked, CHECKED_AT),
        result(
            UnlockService::Gemini,
            UnlockStatus::Unavailable("timed out".into()),
            CHECKED_AT,
        ),
    ]
    .into_iter()
    .for_each(|event| {
        ui.receive(event);
    });
    let statuses = [
        "unlock-status-netflix",
        "unlock-status-disney-plus",
        "unlock-status-spotify",
        "unlock-status-gemini",
        "unlock-status-tiktok",
    ]
    .map(|id| label(&mut ui, id));
    let reasons = [
        label(&mut ui, "unlock-reason-gemini"),
        ui.try_find("unlock-reason-netflix")
            .and_then(|found| found.label().map(str::to_owned)),
    ];
    let time = label(&mut ui, "unlock-time-netflix");
    assert_eq!(
        (statuses, reasons, time),
        (
            [
                "Unlocked (JP)",
                "Partial",
                "Blocked",
                "Unavailable",
                "Not checked yet"
            ]
            .map(|text| Some(text.to_owned())),
            [Some("timed out".to_owned()), None],
            Some(format!(
                "Checked {}",
                format::date_time(CHECKED_AT, &TimeZone::system())
            )),
        )
    );
}

#[gpui_kit::test]
fn checking_one_or_all_waits_for_the_results(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.click("nav-unlock");
    let without_core = (
        ui.find("unlock-check-all").disabled(),
        ui.find("unlock-check-netflix").disabled(),
    );
    ui.receive(Event::Core(CoreState::Running {
        version: "1.19.34".into(),
    }));
    ui.sent();
    ui.click("unlock-check-netflix");
    let one = ui.sent();
    // While Netflix is out, neither it nor "Check all" can be pressed.
    ui.click("unlock-check-netflix");
    ui.click("unlock-check-all");
    let while_one_is_out = ui.sent();
    ui.receive(result(
        UnlockService::Netflix,
        UnlockStatus::Blocked,
        CHECKED_AT,
    ));
    ui.click("unlock-check-all");
    let all = ui.sent();
    ui.click("unlock-check-spotify");
    let while_all_are_out = ui.sent();
    // A fresh result of a service answers its check even when only its time differs.
    UnlockService::ALL.into_iter().for_each(|service| {
        ui.receive(result(service, UnlockStatus::Blocked, CHECKED_AT + 60));
    });
    ui.click("unlock-check-spotify");
    assert_eq!(
        (
            without_core,
            one,
            while_one_is_out,
            all,
            while_all_are_out,
            ui.sent()
        ),
        (
            (Some(true), Some(true)),
            vec![Command::CheckUnlock(vec![UnlockService::Netflix])],
            vec![],
            vec![Command::CheckUnlock(UnlockService::ALL.to_vec())],
            vec![],
            vec![Command::CheckUnlock(vec![UnlockService::Spotify])],
        )
    );
}

#[gpui_kit::test]
fn a_check_that_never_answers_stops_waiting(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    open_unlock(&mut ui);
    ui.click("unlock-check-gemini");
    let first = ui.sent();
    ui.click("unlock-check-gemini");
    let while_waiting = ui.sent();
    ui.advance(Duration::from_secs(31));
    ui.click("unlock-check-gemini");
    assert_eq!(
        (first, while_waiting, ui.sent()),
        (
            vec![Command::CheckUnlock(vec![UnlockService::Gemini])],
            vec![],
            vec![Command::CheckUnlock(vec![UnlockService::Gemini])],
        )
    );
}

#[gpui_kit::test]
fn the_node_menu_selects_in_the_main_group_and_is_gone_in_direct_mode(cx: &mut TestAppContext) {
    use std::collections::BTreeMap;

    use mihomo_client::{Mode, Proxy, ProxyKind};

    use super::home::configs;

    let proxy = |name: &str, kind: ProxyKind, all: &[&str], now: Option<&str>| Proxy {
        name: name.into(),
        kind,
        alive: true,
        udp: true,
        history: Vec::new(),
        extra: BTreeMap::new(),
        provider_name: None,
        now: now.map(str::to_owned),
        all: all.iter().map(|member| (*member).into()).collect(),
        fixed: None,
        test_url: None,
        hidden: false,
        icon: None,
    };
    let mut ui = Ui::open(cx);
    open_unlock(&mut ui);
    ui.receive(Event::Proxies(BTreeMap::from([
        (
            "GLOBAL".into(),
            proxy(
                "GLOBAL",
                ProxyKind::Selector,
                &["Auto", "Pick"],
                Some("DIRECT"),
            ),
        ),
        (
            "Auto".into(),
            proxy("Auto", ProxyKind::UrlTest, &["us", "jp"], Some("us")),
        ),
        (
            "Pick".into(),
            proxy("Pick", ProxyKind::Selector, &["us", "jp"], Some("us")),
        ),
        ("us".into(), proxy("us", ProxyKind::Shadowsocks, &[], None)),
        ("jp".into(), proxy("jp", ProxyKind::Shadowsocks, &[], None)),
    ])));
    let label = |ui: &mut Ui| {
        ui.try_find("unlock-through")
            .and_then(|button| button.label().map(str::to_owned))
    };
    ui.receive(configs(Mode::Rule));
    let in_rule_mode = label(&mut ui);
    ui.click("unlock-through");
    ui.click("unlock-through-jp");
    let sent = ui.sent();
    ui.receive(configs(Mode::Global));
    let in_global_mode = label(&mut ui);
    ui.receive(configs(Mode::Direct));
    let in_direct_mode = label(&mut ui);
    assert_eq!(
        (in_rule_mode, sent, in_global_mode, in_direct_mode),
        (
            Some("Node in Pick: us".to_owned()),
            vec![Command::Select {
                group: "Pick".into(),
                member: "jp".into(),
            }],
            Some("Node in GLOBAL: DIRECT".to_owned()),
            None,
        )
    );
}
