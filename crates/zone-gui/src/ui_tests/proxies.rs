use std::collections::{BTreeMap, HashMap};

use gpui_kit::{AppContext as _, TestAppContext, test::TestWindowExt as _};
use mihomo_client::{DelayRecord, Proxy, ProxyKind, ProxyProvider, SubscriptionInfo, Vehicle};
use zone_core::CoreState;

use super::Ui;
use crate::{
    bridge::{Command, DelayTarget, Event},
    store::DelayEntry,
};

fn proxy(name: &str, kind: ProxyKind, all: &[&str], now: Option<&str>, history: &[u16]) -> Proxy {
    Proxy {
        name: name.into(),
        kind,
        alive: true,
        udp: true,
        history: history
            .iter()
            .map(|delay| DelayRecord {
                time: jiff::Timestamp::now().to_string(),
                delay: *delay,
            })
            .collect(),
        extra: BTreeMap::new(),
        provider_name: None,
        now: now.map(Into::into),
        all: all.iter().map(|member| (*member).into()).collect(),
        fixed: None,
        test_url: None,
        hidden: false,
        icon: None,
    }
}

/// A selector `Pick` over `us`, `hk` and `jp` (using `hk`), then a url-test `Auto` over `hk` and
/// `jp` that was fixed to `jp`.
fn groups() -> BTreeMap<String, Proxy> {
    let auto = Proxy {
        fixed: Some("jp".into()),
        ..proxy("Auto", ProxyKind::UrlTest, &["hk", "jp"], Some("jp"), &[])
    };
    BTreeMap::from([
        (
            "GLOBAL".into(),
            proxy("GLOBAL", ProxyKind::Selector, &["Pick", "Auto"], None, &[]),
        ),
        (
            "Pick".into(),
            proxy(
                "Pick",
                ProxyKind::Selector,
                &["us", "hk", "jp"],
                Some("hk"),
                &[],
            ),
        ),
        ("Auto".into(), auto),
        ("us".into(), proxy("us", ProxyKind::Trojan, &[], None, &[])),
        (
            "hk".into(),
            proxy("hk", ProxyKind::Vmess, &[], None, &[120]),
        ),
        (
            "jp".into(),
            proxy("jp", ProxyKind::Shadowsocks, &[], None, &[]),
        ),
    ])
}

/// The proxies page over a running core that reported `groups()`, with the commands the opening
/// sent already read.
fn open_page(cx: &mut TestAppContext) -> Ui<'_> {
    let mut ui = Ui::open(cx);
    ui.receive(Event::Core(CoreState::Running {
        version: "1.19.34".into(),
    }));
    ui.receive(Event::Proxies(groups()));
    ui.click("nav-proxies");
    ui.sent();
    ui
}

/// The top-left corner of the element, which orders what the page lays out in reading order.
fn position(ui: &mut Ui, id: &str) -> (f32, f32) {
    let origin = ui.find(id).bounds().origin;
    (origin.y.into(), origin.x.into())
}

fn label(ui: &mut Ui, id: &str) -> Option<String> {
    ui.find(id).label().map(str::to_owned)
}

#[gpui_kit::test]
fn groups_render_in_config_order_with_their_summary(cx: &mut TestAppContext) {
    let mut ui = open_page(cx);
    let (pick, auto) = (
        position(&mut ui, "group-Pick"),
        position(&mut ui, "group-Auto"),
    );
    assert_eq!(
        (
            pick < auto,
            label(&mut ui, "group-Pick"),
            label(&mut ui, "group-Auto"),
        ),
        (
            true,
            Some("Pick · Selector · now: hk · 3".into()),
            Some("Auto · URLTest · now: jp · 2".into()),
        )
    );
}

#[gpui_kit::test]
fn only_the_first_group_starts_open_and_headers_fold_and_unfold(cx: &mut TestAppContext) {
    let mut ui = open_page(cx);
    let open =
        |ui: &mut Ui| ["member-Pick/hk", "member-Auto/hk"].map(|id| ui.try_find(id).is_some());
    let start = open(&mut ui);
    ui.click("group-Auto");
    let unfolded = open(&mut ui);
    ui.click("group-Pick");
    let folded = open(&mut ui);
    assert_eq!(
        (start, unfolded, folded),
        ([true, false], [true, true], [false, true])
    );
}

#[gpui_kit::test]
fn clicking_a_member_of_a_selector_selects_it(cx: &mut TestAppContext) {
    let mut ui = open_page(cx);
    ui.click("member-Pick/jp");
    assert_eq!(
        ui.sent(),
        vec![Command::Select {
            group: "Pick".into(),
            member: "jp".into(),
        }]
    );
}

#[gpui_kit::test]
fn members_of_automatic_groups_are_not_selectable(cx: &mut TestAppContext) {
    let mut ui = open_page(cx);
    ui.click("group-Auto");
    ui.sent();
    ui.click("member-Auto/hk");
    assert_eq!(ui.sent(), Vec::<Command>::new());
}

#[gpui_kit::test]
fn the_group_now_is_highlighted_as_selected(cx: &mut TestAppContext) {
    let mut ui = open_page(cx);
    let selected =
        ["us", "hk", "jp"].map(|member| ui.find(&format!("member-Pick/{member}")).selected());
    assert_eq!(selected, [Some(false), Some(true), Some(false)]);
}

#[gpui_kit::test]
fn testing_a_group_marks_its_members_and_sends_the_test(cx: &mut TestAppContext) {
    let mut ui = open_page(cx);
    ui.click("test-group-Pick");
    let labels = ["us", "hk", "jp"].map(|member| label(&mut ui, &format!("delay-Pick/{member}")));
    let delays = ui.read(|view, cx| view.store.read(cx).delays.clone());
    assert_eq!(
        (ui.sent(), delays, labels),
        (
            vec![Command::TestDelay(DelayTarget::Group {
                group: "Pick".into(),
                members: ["us", "hk", "jp"].map(String::from).to_vec(),
            })],
            HashMap::from([
                ("us".to_owned(), DelayEntry::Testing),
                ("hk".to_owned(), DelayEntry::Testing),
                ("jp".to_owned(), DelayEntry::Testing),
            ]),
            ["Testing…"; 3].map(|label| Some(label.to_owned())),
        )
    );
}

#[gpui_kit::test]
fn the_delay_badge_tests_that_member_alone(cx: &mut TestAppContext) {
    let mut ui = open_page(cx);
    ui.click("delay-Pick/jp");
    let delays = ui.read(|view, cx| view.store.read(cx).delays.clone());
    assert_eq!(
        (ui.sent(), delays),
        (
            vec![Command::TestDelay(DelayTarget::Proxy("jp".into()))],
            HashMap::from([("jp".to_owned(), DelayEntry::Testing)]),
        )
    );
}

#[gpui_kit::test]
fn test_all_tests_every_group_on_the_page(cx: &mut TestAppContext) {
    let mut ui = open_page(cx);
    ui.click("test-all");
    assert_eq!(
        ui.sent(),
        vec![
            Command::TestDelay(DelayTarget::Group {
                group: "Pick".into(),
                members: ["us", "hk", "jp"].map(String::from).to_vec(),
            }),
            Command::TestDelay(DelayTarget::Group {
                group: "Auto".into(),
                members: ["hk", "jp"].map(String::from).to_vec(),
            }),
        ]
    );
}

#[gpui_kit::test]
fn delay_events_render_as_milliseconds_or_a_timeout(cx: &mut TestAppContext) {
    let mut ui = open_page(cx);
    let before = ["us", "hk", "jp"].map(|member| label(&mut ui, &format!("delay-Pick/{member}")));
    ui.receive(Event::Delay {
        name: "us".into(),
        delay: Some(85),
        at: jiff::Timestamp::now(),
    });
    ui.receive(Event::Delay {
        name: "jp".into(),
        delay: None,
        at: jiff::Timestamp::now(),
    });
    let after = ["us", "hk", "jp"].map(|member| label(&mut ui, &format!("delay-Pick/{member}")));
    assert_eq!(
        (before, after),
        (
            [
                Some("Not tested".into()),
                Some("120 ms".into()),
                Some("Not tested".into()),
            ],
            [
                Some("85 ms".into()),
                Some("120 ms".into()),
                Some("Timeout".into()),
            ],
        )
    );
}

#[gpui_kit::test]
fn the_filter_narrows_members_and_hides_groups_without_a_match(cx: &mut TestAppContext) {
    let mut ui = open_page(cx);
    ui.click("group-Auto");
    let members = |ui: &mut Ui| {
        [
            "member-Pick/us",
            "member-Pick/hk",
            "member-Pick/jp",
            "member-Auto/hk",
            "member-Auto/jp",
        ]
        .map(|id| ui.try_find(id).is_some())
    };
    let all = members(&mut ui);
    ui.click("proxies-filter");
    ui.cx
        .update_window(ui.window, |_, window, cx| window.input("US", cx))
        .expect("the window closed");
    ui.settle();
    let narrowed = members(&mut ui);
    let hidden = ui.try_find("group-Auto").is_none();
    assert_eq!(
        (all, narrowed, hidden),
        ([true; 5], [true, false, false, false, false], true,)
    );
}

#[gpui_kit::test]
fn the_sort_select_reorders_members(cx: &mut TestAppContext) {
    let mut ui = open_page(cx);
    let order = |ui: &mut Ui| {
        let mut ids = ["us", "hk", "jp"]
            .map(|member| format!("member-Pick/{member}"))
            .to_vec();
        ids.sort_by(|a, b| {
            position(ui, a)
                .partial_cmp(&position(ui, b))
                .expect("positions are numbers")
        });
        ids
    };
    let config = order(&mut ui);
    ui.click("proxies-sort");
    ui.cx
        .update_window(ui.window, |_, window, cx| {
            window.press("down", cx);
            window.press("enter", cx);
        })
        .expect("the window closed");
    ui.settle();
    let by_name = order(&mut ui);
    assert_eq!(
        (config, by_name),
        (
            ["us", "hk", "jp"]
                .map(|member| format!("member-Pick/{member}"))
                .to_vec(),
            ["hk", "jp", "us"]
                .map(|member| format!("member-Pick/{member}"))
                .to_vec(),
        )
    );
}

#[gpui_kit::test]
fn unfix_is_offered_for_a_fixed_automatic_group_and_sends_unfix(cx: &mut TestAppContext) {
    let mut ui = open_page(cx);
    let offered = [
        ui.try_find("unfix-Auto").is_some(),
        ui.try_find("unfix-Pick").is_some(),
    ];
    ui.click("unfix-Auto");
    assert_eq!(
        (offered, ui.sent()),
        ([true, false], vec![Command::Unfix("Auto".into())])
    );
}

fn provider(name: &str, vehicle: Vehicle, subscription: Option<SubscriptionInfo>) -> ProxyProvider {
    ProxyProvider {
        name: name.into(),
        vehicle,
        test_url: None,
        updated_at: "2026-12-01T10:30:15.123+08:00".into(),
        proxies: vec![proxy("hk", ProxyKind::Vmess, &[], None, &[])],
        subscription,
    }
}

/// An HTTP provider `sub` with subscription info, and the compatible provider mihomo lists for
/// every group, which is not a provider here.
fn providers(updated_at: &str) -> Event {
    let sub = ProxyProvider {
        updated_at: updated_at.into(),
        ..provider(
            "sub",
            Vehicle::Http,
            Some(SubscriptionInfo {
                upload: 1024 * 1024,
                download: 2 * 1024 * 1024,
                total: 10 * 1024 * 1024 * 1024,
                // 2027-01-01 00:00:00 UTC.
                expire: 1_798_761_600,
            }),
        )
    };
    Event::ProxyProviders(BTreeMap::from([
        ("sub".into(), sub),
        ("Pick".into(), provider("Pick", Vehicle::Compatible, None)),
    ]))
}

/// mihomo lists a provider's node among its group's members but leaves it out of `/proxies`;
/// the node's history comes with its provider.
#[gpui_kit::test]
fn a_provider_node_shows_the_delay_its_provider_reported(cx: &mut TestAppContext) {
    let mut ui = open_page(cx);
    let mut proxies = groups();
    proxies.insert(
        "Pick".into(),
        proxy(
            "Pick",
            ProxyKind::Selector,
            &["us", "hk", "jp", "sg"],
            Some("hk"),
            &[],
        ),
    );
    ui.receive(Event::Proxies(proxies));
    let before = label(&mut ui, "delay-Pick/sg");
    ui.receive(Event::ProxyProviders(BTreeMap::from([(
        "sub".into(),
        ProxyProvider {
            proxies: vec![proxy("sg", ProxyKind::Trojan, &[], None, &[95])],
            ..provider("sub", Vehicle::Http, None)
        },
    )])));
    assert_eq!(
        (before, label(&mut ui, "delay-Pick/sg")),
        (Some("Not tested".into()), Some("95 ms".into()))
    );
}

/// The type of a provider's node comes with its provider too; `/proxies` wins when both list the
/// name.
#[gpui_kit::test]
fn a_provider_node_shows_the_type_its_provider_reported(cx: &mut TestAppContext) {
    let mut ui = open_page(cx);
    let mut proxies = groups();
    proxies.insert(
        "Pick".into(),
        proxy(
            "Pick",
            ProxyKind::Selector,
            &["us", "hk", "jp", "sg"],
            Some("hk"),
            &[],
        ),
    );
    ui.receive(Event::Proxies(proxies));
    ui.receive(Event::ProxyProviders(BTreeMap::from([(
        "sub".into(),
        ProxyProvider {
            proxies: vec![
                proxy("sg", ProxyKind::Shadowsocks, &[], None, &[]),
                proxy("hk", ProxyKind::Trojan, &[], None, &[]),
            ],
            ..provider("sub", Vehicle::Http, None)
        },
    )])));
    assert_eq!(
        ["sg", "hk"].map(|member| label(&mut ui, &format!("kind-Pick/{member}"))),
        [Some("Shadowsocks".into()), Some("Vmess".into())]
    );
}

#[gpui_kit::test]
fn providers_open_in_a_sheet_from_the_header_and_send_their_actions(cx: &mut TestAppContext) {
    let mut ui = open_page(cx);
    let without_providers = ui.try_find("proxies-providers").is_some();
    ui.receive(providers("2026-12-01T10:30:15.123+08:00"));
    let in_the_list = ui.try_find("provider-sub").is_some();
    ui.click("proxies-providers");
    let listed = (
        label(&mut ui, "provider-sub"),
        ui.try_find("provider-Pick").is_none(),
    );
    ui.click("provider-update-sub");
    let update = ui.sent();
    ui.click("provider-healthcheck-sub");
    let healthcheck = ui.sent();
    ui.receive(providers("2026-12-02T08:00:00.000+08:00"));
    assert_eq!(
        (
            without_providers,
            in_the_list,
            listed,
            update,
            healthcheck,
            label(&mut ui, "provider-sub"),
        ),
        (
            false,
            false,
            (
                Some(
                    "sub · HTTP · Updated 2026-12-01 10:30 · 3.0 MB of 10.0 GB used · Expires 2027-01-01"
                        .into()
                ),
                true,
            ),
            vec![Command::UpdateProxyProvider("sub".into())],
            vec![Command::HealthcheckProxyProvider("sub".into())],
            Some(
                "sub · HTTP · Updated 2026-12-02 08:00 · 3.0 MB of 10.0 GB used · Expires 2027-01-01"
                    .into()
            ),
        )
    );
}

#[gpui_kit::test]
fn the_page_says_so_when_the_core_is_not_running_or_has_no_groups(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.click("nav-proxies");
    let stopped = label(&mut ui, "proxies-core-stopped");
    ui.receive(Event::Core(CoreState::Running {
        version: "1.19.34".into(),
    }));
    let none = (
        ui.try_find("proxies-core-stopped").is_some(),
        label(&mut ui, "proxies-no-groups"),
    );
    assert_eq!(
        (stopped, none),
        (
            Some("The core is not running.".into()),
            (false, Some("No proxy groups yet.".into())),
        )
    );
}

/// A member's card is its option throughout, delay badge included, so the option's hover fill
/// covers the whole card rather than stopping where the badge starts.
#[gpui_kit::test]
fn a_member_s_option_spans_its_card_and_holds_its_delay(cx: &mut TestAppContext) {
    let mut ui = open_page(cx);
    let (option, delay) = (
        ui.find("member-Pick/jp").bounds(),
        ui.find("delay-Pick/jp").bounds(),
    );
    assert_eq!(option.intersect(&delay), delay);
}

/// A name too long for its card gives way to the delay badge, which stays on the card.
#[gpui_kit::test]
fn a_long_member_name_gives_way_to_its_delay(cx: &mut TestAppContext) {
    let long = "新加坡BGP3[x1|Vless|Reality] through Tokyo, Osaka and Hong Kong";
    let mut ui = Ui::open(cx);
    ui.receive(Event::Core(CoreState::Running {
        version: "1.19.34".into(),
    }));
    ui.receive(Event::Proxies(BTreeMap::from([
        (
            "GLOBAL".into(),
            proxy("GLOBAL", ProxyKind::Selector, &["Pick"], None, &[]),
        ),
        (
            "Pick".into(),
            proxy("Pick", ProxyKind::Selector, &[long], Some(long), &[]),
        ),
        (long.into(), proxy(long, ProxyKind::Trojan, &[], None, &[])),
    ])));
    ui.click("nav-proxies");
    let (option, delay) = (
        ui.find(&format!("member-Pick/{long}")).bounds(),
        ui.find(&format!("delay-Pick/{long}")).bounds(),
    );
    assert_eq!(option.intersect(&delay), delay);
}

/// The delay badge's tooltip, read out after its label too, says clicking it tests the delay, or
/// tests again once the badge shows a result; while a test runs it says nothing more.
#[gpui_kit::test]
fn the_delay_badge_says_clicking_it_tests_the_delay(cx: &mut TestAppContext) {
    let mut ui = open_page(cx);
    let hint = |ui: &mut Ui, member: &str| {
        ui.find(&format!("delay-Pick/{member}"))
            .description()
            .map(str::to_owned)
    };
    let (untested, measured) = (hint(&mut ui, "us"), hint(&mut ui, "hk"));
    ui.click("delay-Pick/us");
    let testing = hint(&mut ui, "us");
    ui.receive(Event::Delay {
        name: "jp".into(),
        delay: None,
        at: jiff::Timestamp::now(),
    });
    let timed_out = hint(&mut ui, "jp");
    assert_eq!(
        [untested, measured, testing, timed_out],
        [
            Some("Click to test the delay".into()),
            Some("Click to test again".into()),
            None,
            Some("Click to test again".into()),
        ]
    );
}
