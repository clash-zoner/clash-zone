use std::{collections::BTreeMap, time::Duration};

use gpui_kit::TestAppContext;
use jiff::tz::TimeZone;
use mihomo_client::{Mode, Proxy, ProxyKind};
use zone_core::{
    CoreState, Switch, UNLOCK_GROUP, UnlockCheckResult, UnlockRoute, UnlockService, UnlockStatus,
};

use super::{Ui, home::configs};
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

/// A core's proxies: nodes `us` and `jp`, the user's group on `us`, and the unlock group on
/// `unlock_now`.
fn proxies(unlock_now: &str) -> Event {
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
    Event::Proxies(BTreeMap::from([
        (
            "GLOBAL".into(),
            proxy(
                "GLOBAL",
                ProxyKind::Selector,
                &["Pick", UNLOCK_GROUP],
                Some("Pick"),
            ),
        ),
        (
            "Pick".into(),
            proxy("Pick", ProxyKind::Selector, &["us", "jp"], Some("us")),
        ),
        (
            UNLOCK_GROUP.into(),
            Proxy {
                hidden: true,
                ..proxy(
                    UNLOCK_GROUP,
                    ProxyKind::Selector,
                    &["jp", "us"],
                    Some(unlock_now),
                )
            },
        ),
        ("us".into(), proxy("us", ProxyKind::Shadowsocks, &[], None)),
        ("jp".into(), proxy("jp", ProxyKind::Shadowsocks, &[], None)),
    ]))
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
            vec![Command::CheckUnlock {
                services: vec![UnlockService::Netflix],
                route: UnlockRoute::CoreRouting
            }],
            vec![],
            vec![Command::CheckUnlock {
                services: UnlockService::ALL.to_vec(),
                route: UnlockRoute::CoreRouting
            }],
            vec![],
            vec![Command::CheckUnlock {
                services: vec![UnlockService::Spotify],
                route: UnlockRoute::CoreRouting
            }],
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
            vec![Command::CheckUnlock {
                services: vec![UnlockService::Gemini],
                route: UnlockRoute::CoreRouting
            }],
            vec![],
            vec![Command::CheckUnlock {
                services: vec![UnlockService::Gemini],
                route: UnlockRoute::CoreRouting
            }],
        )
    );
}

#[gpui_kit::test]
fn a_replaced_core_ends_the_wait_for_the_checks_sent_to_the_old_one(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    open_unlock(&mut ui);
    ui.click("unlock-check-gemini");
    ui.sent();
    // The worker drops what the old core's checks report (see `bridge::replies`).
    ui.receive(Event::CoreReplaced);
    ui.click("unlock-check-gemini");
    assert_eq!(
        ui.sent(),
        vec![Command::CheckUnlock {
            services: vec![UnlockService::Gemini],
            route: UnlockRoute::CoreRouting
        }]
    );
}

#[gpui_kit::test]
fn a_chosen_node_takes_only_the_checks_in_every_mode(cx: &mut TestAppContext) {
    let label = |ui: &mut Ui| {
        ui.try_find("unlock-through")
            .and_then(|button| button.label().map(str::to_owned))
    };
    let check = |route| Command::CheckUnlock {
        services: vec![UnlockService::Netflix],
        route,
    };
    let mut ui = Ui::open(cx);
    open_unlock(&mut ui);
    ui.receive(proxies("jp"));
    ui.receive(configs(Mode::Rule));
    let at_first = label(&mut ui);
    ui.click("unlock-through");
    ui.click("unlock-through-us");
    let picked = ui.sent();
    ui.receive(proxies("us"));
    let through_us = label(&mut ui);
    ui.click("unlock-check-netflix");
    let checked_through_us = ui.sent();
    ui.receive(result(
        UnlockService::Netflix,
        UnlockStatus::Blocked,
        CHECKED_AT,
    ));
    // Direct mode routes nothing through a group, yet the chosen node still takes the checks.
    ui.receive(configs(Mode::Direct));
    let in_direct_mode = label(&mut ui);
    ui.click("unlock-check-netflix");
    let checked_in_direct_mode = ui.sent();
    ui.receive(result(
        UnlockService::Netflix,
        UnlockStatus::Blocked,
        CHECKED_AT + 1,
    ));
    ui.click("unlock-through");
    ui.click("unlock-route-core");
    let back_to_the_core = (ui.sent(), label(&mut ui));
    ui.click("unlock-check-netflix");
    assert_eq!(
        (
            at_first,
            picked,
            through_us,
            checked_through_us,
            in_direct_mode,
            checked_in_direct_mode,
            back_to_the_core,
            ui.sent(),
        ),
        (
            Some("Through: Core's own routing".to_owned()),
            vec![Command::Select {
                group: UNLOCK_GROUP.into(),
                member: "us".into(),
            }],
            Some("Through: us".to_owned()),
            vec![check(UnlockRoute::ChosenNode)],
            Some("Through: us".to_owned()),
            vec![check(UnlockRoute::ChosenNode)],
            (vec![], Some("Through: Core's own routing".to_owned())),
            vec![check(UnlockRoute::CoreRouting)],
        )
    );
}

#[gpui_kit::test]
fn a_page_opened_again_while_checks_run_keeps_the_node(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    open_unlock(&mut ui);
    ui.receive(proxies("jp"));
    ui.click("unlock-check-netflix");
    ui.receive(Event::UnlockChecks(1));
    // The window closed and opened again: the page starts over, without the checks it asked for.
    ui.reopen();
    ui.click("nav-unlock");
    ui.sent();
    let fixed_while_checking = ui.find("unlock-through").disabled();
    ui.click("unlock-through");
    let picked_while_checking = match ui.try_find("unlock-through-us") {
        Some(_) => {
            ui.click("unlock-through-us");
            ui.sent()
        }
        None => ui.sent(),
    };
    ui.receive(Event::UnlockChecks(0));
    ui.click("unlock-through");
    ui.click("unlock-through-us");
    assert_eq!(
        (fixed_while_checking, picked_while_checking, ui.sent()),
        (
            Some(true),
            vec![],
            vec![Command::Select {
                group: UNLOCK_GROUP.into(),
                member: "us".into(),
            }],
        )
    );
}

#[gpui_kit::test]
fn the_node_stays_fixed_while_a_check_runs(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    open_unlock(&mut ui);
    ui.receive(proxies("jp"));
    ui.click("unlock-through");
    ui.click("unlock-through-jp");
    ui.click("unlock-check-netflix");
    ui.sent();
    // The check's requests go through the unlock group: another node picked now would take the
    // rest of them.
    let fixed_while_checking = ui.find("unlock-through").disabled();
    ui.click("unlock-through");
    let picked_while_checking = match ui.try_find("unlock-through-us") {
        Some(_) => {
            ui.click("unlock-through-us");
            ui.sent()
        }
        None => ui.sent(),
    };
    ui.receive(result(
        UnlockService::Netflix,
        UnlockStatus::Blocked,
        CHECKED_AT,
    ));
    ui.click("unlock-through");
    ui.click("unlock-through-us");
    assert_eq!(
        (fixed_while_checking, picked_while_checking, ui.sent()),
        (
            Some(true),
            vec![],
            vec![Command::Select {
                group: UNLOCK_GROUP.into(),
                member: "us".into(),
            }],
        )
    );
}
