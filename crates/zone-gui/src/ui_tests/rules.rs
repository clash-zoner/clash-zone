use std::collections::BTreeMap;

use gpui_kit::TestAppContext;
use mihomo_client::{Rule, RuleProvider, RuleStats, Vehicle};
use zone_core::Switch;

use super::{
    Ui,
    page_support::{labels, press, type_into},
};
use crate::bridge::{Command, Data, Event, Feed};

fn rule(index: u32, kind: &str, payload: &str, proxy: &str, hits: Option<u64>) -> Rule {
    Rule {
        index,
        kind: kind.into(),
        payload: payload.into(),
        proxy: proxy.into(),
        size: -1,
        extra: hits.map(|hit_count| RuleStats {
            disabled: false,
            hit_count,
            hit_at: String::new(),
            miss_count: 0,
            miss_at: String::new(),
        }),
    }
}

fn provider(name: &str, vehicle: Vehicle) -> RuleProvider {
    RuleProvider {
        name: name.into(),
        behavior: "domain".into(),
        format: "yaml".into(),
        rule_count: 1200,
        vehicle,
        updated_at: "2026-12-03T10:15:30.5+08:00".into(),
    }
}

#[gpui_kit::test]
fn opening_asks_for_rules_and_providers_and_rows_follow_the_list(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.sent();
    ui.click("nav-rules");
    let opening = ui.sent();
    ui.receive(Event::Rules(vec![
        rule(0, "DomainSuffix", "example.com", "Proxy", Some(12)),
        rule(1, "GeoIP", "CN", "DIRECT", None),
    ]));
    assert_eq!(
        (opening, labels(&mut ui, "rule-row")),
        (
            vec![
                Command::Refresh(Data::Rules),
                Command::Refresh(Data::RuleProviders),
                Command::Watch(Feed::Memory, Switch::Off),
            ],
            vec![
                "0, DomainSuffix, example.com, Proxy".to_owned(),
                "1, GeoIP, CN, DIRECT".into(),
            ],
        )
    );
}

#[gpui_kit::test]
fn search_matches_payload_type_or_proxy_ignoring_case(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.click("nav-rules");
    ui.receive(Event::Rules(vec![
        rule(0, "DomainSuffix", "example.com", "Proxy", None),
        rule(1, "GeoIP", "CN", "DIRECT", None),
        rule(2, "Match", "", "Proxy", None),
    ]));
    type_into(&mut ui, "rule-search", "EXAMPLE");
    let by_payload = labels(&mut ui, "rule-row");
    (0..7).for_each(|_| press(&mut ui, "backspace"));
    type_into(&mut ui, "rule-search", "geoip");
    let by_type = labels(&mut ui, "rule-row");
    (0..5).for_each(|_| press(&mut ui, "backspace"));
    type_into(&mut ui, "rule-search", "proxy");
    assert_eq!(
        (by_payload, by_type, labels(&mut ui, "rule-row")),
        (
            vec!["0, DomainSuffix, example.com, Proxy".to_owned()],
            vec!["1, GeoIP, CN, DIRECT".to_owned()],
            vec![
                "0, DomainSuffix, example.com, Proxy".to_owned(),
                "2, Match, , Proxy".into(),
            ],
        )
    );
}

#[gpui_kit::test]
fn providers_list_with_their_details_and_update_one_or_all(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.click("nav-rules");
    ui.receive(Event::RuleProviders(BTreeMap::from([
        ("geosite".to_owned(), provider("geosite", Vehicle::Http)),
        ("inline".to_owned(), provider("inline", Vehicle::Inline)),
        ("ads".to_owned(), provider("ads", Vehicle::File)),
    ])));
    ui.click("providers-section");
    ui.sent();
    let listed = labels(&mut ui, "rule-provider");
    ui.click("rule-provider-update-geosite");
    let one = ui.sent();
    ui.click("rule-providers-update-all");
    let all = ui.sent();
    assert_eq!(
        (
            listed,
            one,
            all,
            ui.try_find("rule-provider-update-inline").is_some()
        ),
        (
            vec![
                "ads, domain, yaml, 1200, 2026-12-03 10:15".to_owned(),
                "geosite, domain, yaml, 1200, 2026-12-03 10:15".into(),
                "inline, domain, yaml, 1200, 2026-12-03 10:15".into(),
            ],
            vec![Command::UpdateRuleProvider("geosite".into())],
            vec![
                Command::UpdateRuleProvider("ads".into()),
                Command::UpdateRuleProvider("geosite".into()),
                Command::UpdateRuleProvider("inline".into()),
            ],
            false,
        )
    );
}
