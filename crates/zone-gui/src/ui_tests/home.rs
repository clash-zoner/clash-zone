use std::{collections::BTreeMap, time::Duration};

use gpui_kit::TestAppContext;
use jiff::tz::TimeZone;
use mihomo_client::{
    Configs, DelayRecord, LogLevel, Memory, Mode, Proxy, ProxyKind, ProxyProvider, Traffic, Tun,
    Vehicle,
};
use zone_core::{
    CoreState, IpInfo, Profile, ProfileSource, Settings, SubscriptionUsage, Switch, UpdatePolicy,
};

use super::Ui;
use crate::{
    app::Page,
    bridge::{Command, DelayTarget, Event},
    format,
};

const GIB: u64 = 1024 * 1024 * 1024;

fn running() -> Event {
    Event::Core(CoreState::Running {
        version: "1.19.34".into(),
    })
}

pub(super) fn configs(mode: Mode) -> Event {
    Event::Configs(Box::new(Configs {
        port: 0,
        socks_port: 0,
        redir_port: 0,
        tproxy_port: 0,
        mixed_port: 7890,
        allow_lan: false,
        bind_address: String::new(),
        mode,
        log_level: LogLevel::Info,
        ipv6: false,
        tun: Tun::default(),
    }))
}

fn proxy(name: &str, kind: ProxyKind, now: Option<&str>, all: &[&str], history: &[u16]) -> Proxy {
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

fn profile(source: ProfileSource, usage: Option<SubscriptionUsage>) -> Profile {
    Profile {
        id: "work".parse().expect("a valid profile id"),
        name: "Work".into(),
        updated_at: 1_796_340_600,
        web_page: None,
        source,
        usage,
    }
}

fn remote() -> ProfileSource {
    ProfileSource::Remote {
        url: "https://example.com/sub".into(),
        update: UpdatePolicy::Manual,
    }
}

fn tokyo() -> IpInfo {
    IpInfo {
        ip: "203.0.113.7".into(),
        country: Some("Japan".into()),
        country_code: Some("JP".into()),
        region: Some("Tokyo".into()),
        city: Some("Shinjuku".into()),
        asn: Some(64500),
        org: Some("Example Net".into()),
    }
}

fn label(ui: &mut Ui, id: &str) -> Option<String> {
    ui.find(id).label().map(str::to_owned)
}

#[gpui_kit::test]
fn the_core_card_shows_the_core_and_restarts_it(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    let ids = ["home-core-state", "home-core-version", "home-core-memory"];
    let stopped = ids.map(|id| label(&mut ui, id));
    ui.receive(running());
    ui.receive(Event::Memory(Memory {
        inuse: 52 * 1024 * 1024,
        oslimit: 0,
    }));
    let running = ids.map(|id| label(&mut ui, id));
    ui.sent();
    ui.click("home-restart-core");
    assert_eq!(
        (stopped, running, ui.sent()),
        (
            ["Not running", "—", "—"].map(|text| Some(text.to_owned())),
            ["Running", "1.19.34", "52.0 MB"].map(|text| Some(text.to_owned())),
            vec![Command::RestartCore],
        )
    );
}

#[gpui_kit::test]
fn the_mode_buttons_switch_the_mode(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    let ids = ["home-mode-rule", "home-mode-global", "home-mode-direct"];
    let selected = |ui: &mut Ui| ids.map(|id| ui.find(id).checked());
    let disabled_without_core = ui.find("home-mode-global").disabled();
    ui.receive(running());
    ui.receive(configs(Mode::Rule));
    ui.sent();
    let before = selected(&mut ui);
    ui.click("home-mode-global");
    let sent = ui.sent();
    ui.receive(configs(Mode::Global));
    let after = selected(&mut ui);
    assert_eq!(
        (disabled_without_core, before, sent, after),
        (
            Some(true),
            [Some(true), Some(false), Some(false)],
            vec![Command::SetMode(Mode::Global)],
            [Some(false), Some(true), Some(false)],
        )
    );
}

#[gpui_kit::test]
fn the_switches_ask_for_the_opposite_of_what_they_show(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.scroll_to_end("home");
    ui.sent();
    let shown = |ui: &mut Ui| {
        (
            ui.find("home-system-proxy").checked(),
            ui.find("home-tun").checked(),
        )
    };
    let off = shown(&mut ui);
    ui.click("home-system-proxy");
    ui.click("home-tun");
    let asked_on = ui.sent();
    ui.receive(Event::SystemProxy(Switch::On));
    let mut settings = Settings::default();
    settings.core.tun.enable = true;
    ui.receive(Event::Settings(Box::new(settings)));
    let on = shown(&mut ui);
    ui.click("home-system-proxy");
    ui.click("home-tun");
    assert_eq!(
        (off, asked_on, on, ui.sent()),
        (
            (Some(false), Some(false)),
            vec![
                Command::SetSystemProxy(Switch::On),
                Command::SetTun(Switch::On)
            ],
            (Some(true), Some(true)),
            vec![
                Command::SetSystemProxy(Switch::Off),
                Command::SetTun(Switch::Off)
            ],
        )
    );
}

/// An attached core whose own config runs TUN while the settings say off: the switch shows what
/// the core runs, and turning it off asks for off.
#[gpui_kit::test]
fn the_tun_switch_shows_what_the_core_runs_whatever_the_settings_say(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.scroll_to_end("home");
    ui.receive(Event::Settings(Box::default()));
    let saved = ui.find("home-tun").checked();
    let reported = match configs(Mode::Rule) {
        Event::Configs(configs) => Configs {
            tun: Tun {
                enable: true,
                ..configs.tun
            },
            ..*configs
        },
        other => panic!("not a configs event: {other:?}"),
    };
    ui.receive(Event::Configs(Box::new(reported)));
    let shown = ui.find("home-tun").checked();
    ui.sent();
    ui.click("home-tun");
    assert_eq!(
        (saved, shown, ui.sent()),
        (Some(false), Some(true), vec![Command::SetTun(Switch::Off)])
    );
}

#[gpui_kit::test]
fn without_a_profile_the_card_leads_to_profiles(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.scroll_to_end("home");
    let empty = ui.try_find("home-profile-empty").is_some();
    ui.click("home-profile-open");
    assert_eq!(
        (empty, ui.read(|view, _| view.page)),
        (true, Page::Profiles)
    );
}

#[gpui_kit::test]
fn the_profile_card_shows_the_plan_and_updates_the_profile(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    let zone = TimeZone::system();
    let work = profile(
        remote(),
        Some(SubscriptionUsage {
            upload: GIB,
            download: 3 * GIB,
            total: 100 * GIB,
            expire: Some(1_800_000_000),
        }),
    );
    let id = work.id.clone();
    ui.receive(Event::Profiles {
        profiles: vec![work.clone()],
        active: Some(id.clone()),
    });
    let ids = [
        "home-profile-name",
        "home-profile-updated",
        "home-profile-usage",
        "home-profile-expiry",
    ];
    let full = ids.map(|id| label(&mut ui, id));
    let empty_before = ui.try_find("home-profile-empty").is_some();
    ui.scroll_to_end("home");
    ui.sent();
    ui.click("home-profile-update");
    let update = ui.sent();
    // A provider that reports no total and no expiry still shows what was used.
    ui.receive(Event::Profiles {
        profiles: vec![Profile {
            usage: Some(SubscriptionUsage {
                upload: GIB,
                download: GIB,
                total: 0,
                expire: None,
            }),
            ..work.clone()
        }],
        active: Some(id.clone()),
    });
    let open_ended = ["home-profile-usage", "home-profile-expiry"].map(|id| label(&mut ui, id));
    // A local profile has nothing to download.
    ui.receive(Event::Profiles {
        profiles: vec![Profile {
            source: ProfileSource::Local,
            ..work.clone()
        }],
        active: Some(id.clone()),
    });
    let local_updatable = ui.try_find("home-profile-update").is_some();
    assert_eq!(
        (full, empty_before, update, open_ended, local_updatable),
        (
            [
                Some("Work".to_owned()),
                Some(format::date_time(work.updated_at, &zone)),
                Some("4.0 GB of 100.0 GB".to_owned()),
                Some(format::date(1_800_000_000, &zone)),
            ],
            false,
            vec![Command::UpdateProfile(id)],
            [Some("2.0 GB used".to_owned()), Some("Never".to_owned())],
            false,
        )
    );
}

#[gpui_kit::test]
fn the_proxy_card_tests_the_selected_node(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    let ids = [
        "home-proxy-group",
        "home-proxy-selected",
        "home-proxy-delay",
    ];
    let empty_before = ui.try_find("home-proxy-empty").is_some();
    ui.receive(running());
    ui.receive(Event::Proxies(BTreeMap::from([
        (
            "GLOBAL".into(),
            proxy("GLOBAL", ProxyKind::Selector, None, &["Auto"], &[]),
        ),
        (
            "Auto".into(),
            proxy("Auto", ProxyKind::UrlTest, Some("node"), &["node"], &[]),
        ),
        (
            "node".into(),
            proxy("node", ProxyKind::Shadowsocks, None, &[], &[120]),
        ),
    ])));
    let measured = ids.map(|id| label(&mut ui, id));
    ui.scroll_to_end("home");
    ui.sent();
    ui.click("home-proxy-test");
    let sent = ui.sent();
    let testing = label(&mut ui, "home-proxy-delay");
    ui.receive(Event::Delay {
        name: "node".into(),
        delay: Some(85),
        at: jiff::Timestamp::now(),
    });
    let retested = label(&mut ui, "home-proxy-delay");
    assert_eq!(
        (empty_before, measured, sent, testing, retested),
        (
            true,
            ["Auto", "node", "120 ms"].map(|text| Some(text.to_owned())),
            vec![Command::TestDelay(DelayTarget::Proxy("node".into()))],
            Some("Testing…".to_owned()),
            Some("85 ms".to_owned()),
        )
    );
}

/// The node a group uses can come from a provider, which mihomo leaves out of `/proxies`: its
/// history comes with the provider.
#[gpui_kit::test]
fn the_proxy_card_shows_the_delay_a_provider_reported_for_its_node(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.receive(running());
    ui.receive(Event::Proxies(BTreeMap::from([
        (
            "GLOBAL".into(),
            proxy("GLOBAL", ProxyKind::Selector, None, &["Auto"], &[]),
        ),
        (
            "Auto".into(),
            proxy("Auto", ProxyKind::UrlTest, Some("node"), &["node"], &[]),
        ),
    ])));
    let before = label(&mut ui, "home-proxy-delay");
    ui.receive(Event::ProxyProviders(BTreeMap::from([(
        "sub".into(),
        ProxyProvider {
            name: "sub".into(),
            vehicle: Vehicle::Http,
            test_url: None,
            updated_at: jiff::Timestamp::now().to_string(),
            proxies: vec![proxy("node", ProxyKind::Shadowsocks, None, &[], &[95])],
            subscription: None,
        },
    )])));
    assert_eq!(
        (before, label(&mut ui, "home-proxy-delay")),
        (Some("—".to_owned()), Some("95 ms".to_owned()))
    );
}

#[gpui_kit::test]
fn the_traffic_card_shows_rates_totals_and_the_chart_range(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    let waiting = ui.try_find("home-traffic-waiting").is_some();
    let idle = [
        "home-traffic-download",
        "home-traffic-upload",
        "home-traffic-download-total",
    ]
    .map(|id| label(&mut ui, id));
    (1..=3).for_each(|second| {
        ui.receive(Event::Traffic(Traffic {
            up: 1024,
            down: 2048 * second,
            up_total: 1024 * second,
            down_total: 5 * 1024 * 1024,
        }));
    });
    let charted = !ui.try_find("home-traffic-waiting").is_some();
    let live = [
        "home-traffic-download",
        "home-traffic-upload",
        "home-traffic-download-total",
        "home-traffic-upload-total",
    ]
    .map(|id| label(&mut ui, id));
    let ranges = ["home-range-1", "home-range-5", "home-range-10"];
    let selected = |ui: &mut Ui| ranges.map(|id| ui.find(id).checked());
    let before = selected(&mut ui);
    ui.click("home-range-1");
    let after = selected(&mut ui);
    assert_eq!(
        (waiting, idle, charted, live, before, after),
        (
            true,
            ["—", "—", "—"].map(|text| Some(text.to_owned())),
            true,
            [
                "6.0 KB/s",
                "1.0 KB/s",
                "5.0 MB this session",
                "3.0 KB this session"
            ]
            .map(|text| Some(text.to_owned())),
            [Some(false), Some(true), Some(false)],
            [Some(true), Some(false), Some(false)],
        )
    );
}

#[gpui_kit::test]
fn the_exit_ip_is_looked_up_once_the_core_runs_and_the_settings_are_known(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.find("home-ip-empty");
    let before_core = ui.sent().contains(&Command::LookupIp);
    // As a started session reports them: the core's state, then the settings.
    ui.receive(running());
    ui.find("home-ip-empty");
    let before_settings = ui.sent().contains(&Command::LookupIp);
    ui.receive(Event::Settings(Box::default()));
    ui.find("home-ip-empty");
    let opening = ui.sent();
    ui.receive(Event::Memory(Memory::default()));
    ui.find("home-ip-empty");
    assert_eq!(
        (before_core, before_settings, opening, ui.sent()),
        (false, false, vec![Command::LookupIp], vec![])
    );
}

#[gpui_kit::test]
fn a_known_exit_ip_is_not_looked_up_on_open(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.sent();
    ui.receive(Event::IpInfo(Ok(tokyo())));
    ui.receive(running());
    ui.find("home-ip-address");
    assert_eq!(ui.sent(), vec![]);
}

#[gpui_kit::test]
fn the_exit_ip_card_shows_the_answer_and_looks_again_on_request(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.receive(running());
    ui.find("home-ip-empty");
    ui.sent();
    ui.receive(Event::IpInfo(Ok(tokyo())));
    let found =
        ["home-ip-address", "home-ip-location", "home-ip-network"].map(|id| label(&mut ui, id));
    ui.scroll_to_end("home");
    ui.click("home-ip-refresh");
    let asked = ui.sent();
    // The card is busy until the answer arrives.
    ui.click("home-ip-refresh");
    let while_busy = ui.sent();
    ui.receive(Event::IpInfo(Err("every provider failed".into())));
    let failed = label(&mut ui, "home-ip-error");
    ui.click("home-ip-refresh");
    assert_eq!(
        (found, asked, while_busy, failed, ui.sent()),
        (
            [
                "203.0.113.7",
                "Shinjuku, Tokyo, Japan",
                "AS64500 · Example Net"
            ]
            .map(|text| Some(text.to_owned())),
            vec![Command::LookupIp],
            vec![],
            Some("Lookup failed: every provider failed".to_owned()),
            vec![Command::LookupIp],
        )
    );
}

#[gpui_kit::test]
fn a_replaced_core_ends_the_wait_for_the_exit_ip(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.receive(running());
    ui.find("home-ip-empty");
    ui.sent();
    // The worker drops what the old core's lookup reports (see `bridge::replies`).
    ui.receive(Event::CoreReplaced);
    ui.scroll_to_end("home");
    ui.click("home-ip-refresh");
    assert_eq!(ui.sent(), vec![Command::LookupIp]);
}

#[gpui_kit::test]
fn the_exit_ip_refreshes_every_five_minutes_only_on_home(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.receive(Event::IpInfo(Ok(tokyo())));
    ui.receive(running());
    ui.receive(Event::Settings(Box::default()));
    ui.find("home-ip-address");
    ui.sent();
    ui.advance(Duration::from_secs(4 * 60));
    let early = ui.sent();
    ui.advance(Duration::from_secs(60));
    let due = ui.sent();
    ui.click("nav-proxies");
    ui.sent();
    ui.advance(Duration::from_secs(5 * 60));
    assert_eq!(
        (early, due, ui.sent()),
        (vec![], vec![Command::LookupIp], vec![])
    );
}

#[gpui_kit::test]
fn a_turned_off_exit_ip_hides_the_card_and_never_looks(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    let mut settings = Settings::default();
    settings.ui.show_exit_ip = false;
    // As a started session reports them: the core's state, then the settings.
    ui.receive(running());
    ui.receive(Event::Settings(Box::new(settings)));
    ui.advance(Duration::from_secs(6 * 60));
    assert_eq!(
        (
            ui.try_find("home-ip").is_some(),
            ui.sent().contains(&Command::LookupIp),
        ),
        (false, false)
    );
}
