//! The models decode responses recorded from mihomo 1.19.34 (see `tests/fixtures/`).
#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;

use mihomo_client::{
    Configs, Connection, Connections, Delay, DelayRecord, LogLevel, Metadata, Mode, Proxy,
    ProxyKind, ProxyProvider, Rule, RuleProvider, RuleStats, Tun, UrlHistory, Vehicle, Version,
};
use serde::de::DeserializeOwned;

fn fixture<T: DeserializeOwned>(name: &str) -> T {
    let path = format!("{}/tests/fixtures/{name}.json", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
}

fn group(name: &str, kind: ProxyKind, all: &[&str], now: &str) -> Proxy {
    Proxy {
        name: name.into(),
        kind,
        alive: true,
        udp: true,
        history: Vec::new(),
        extra: BTreeMap::new(),
        provider_name: None,
        now: Some(now.into()),
        all: all.iter().map(|member| (*member).into()).collect(),
        fixed: None,
        test_url: None,
        hidden: false,
        icon: None,
    }
}

#[test]
fn version() {
    assert_eq!(
        fixture::<Version>("version"),
        Version {
            meta: true,
            version: "1.19.34".into()
        }
    );
}

#[test]
fn configs() {
    assert_eq!(
        fixture::<Configs>("configs"),
        Configs {
            port: 0,
            socks_port: 0,
            redir_port: 0,
            tproxy_port: 0,
            mixed_port: 17911,
            allow_lan: false,
            bind_address: "*".into(),
            mode: Mode::Rule,
            log_level: LogLevel::Info,
            ipv6: false,
            tun: Tun {
                enable: false,
                device: String::new(),
                stack: "Mips".into(),
                auto_route: true,
                auto_detect_interface: true,
                dns_hijack: vec!["0.0.0.0:53".into()],
            },
        }
    );
}

#[test]
fn selector_group() {
    assert_eq!(
        fixture::<Proxy>("proxy-selector"),
        group(
            "PROXY",
            ProxyKind::Selector,
            &["direct-a", "direct-b", "AUTO", "provided-a", "provided-b"],
            "direct-a",
        )
    );
}

#[test]
fn url_test_group() {
    assert_eq!(
        fixture::<Proxy>("proxy-urltest"),
        Proxy {
            test_url: Some("https://www.gstatic.com/generate_204".into()),
            ..group(
                "AUTO",
                ProxyKind::UrlTest,
                &["direct-a", "direct-b"],
                "direct-a"
            )
        }
    );
}

#[test]
fn tested_proxy_keeps_history() {
    let history = vec![
        DelayRecord {
            time: "2026-12-03T20:17:20.846694183+08:00".into(),
            delay: 374,
        },
        DelayRecord {
            time: "2026-12-03T20:17:21.179568149+08:00".into(),
            delay: 706,
        },
        DelayRecord {
            time: "2026-12-03T20:17:22.037137334+08:00".into(),
            delay: 1412,
        },
        DelayRecord {
            time: "2026-12-03T20:17:22.147477694+08:00".into(),
            delay: 102,
        },
    ];
    assert_eq!(
        fixture::<Proxy>("proxy-tested"),
        Proxy {
            name: "direct-a".into(),
            kind: ProxyKind::Direct,
            alive: true,
            udp: true,
            history: history.clone(),
            extra: BTreeMap::from([(
                "https://www.gstatic.com/generate_204".into(),
                UrlHistory {
                    alive: true,
                    history,
                },
            )]),
            provider_name: None,
            now: None,
            all: Vec::new(),
            fixed: None,
            test_url: None,
            hidden: false,
            icon: None,
        }
    );
}

#[test]
fn proxy_map_lists_builtins_and_config_entries() {
    let proxies: BTreeMap<String, BTreeMap<String, Proxy>> = fixture("proxies");
    let kinds: Vec<_> = proxies["proxies"]
        .iter()
        .map(|(name, proxy)| (name.as_str(), proxy.kind))
        .collect();
    assert_eq!(
        kinds,
        vec![
            ("AUTO", ProxyKind::UrlTest),
            ("COMPATIBLE", ProxyKind::Compatible),
            ("DIRECT", ProxyKind::Direct),
            ("FALLBACK", ProxyKind::Fallback),
            ("GLOBAL", ProxyKind::Selector),
            ("PASS", ProxyKind::Pass),
            ("PASS-RULE", ProxyKind::PassRule),
            ("PROXY", ProxyKind::Selector),
            ("REJECT", ProxyKind::Reject),
            ("REJECT-DROP", ProxyKind::RejectDrop),
            ("blocked", ProxyKind::Reject),
            ("direct-a", ProxyKind::Direct),
            ("direct-b", ProxyKind::Direct),
        ]
    );
}

#[test]
fn delays() {
    assert_eq!(
        (
            fixture::<Delay>("proxy-delay"),
            fixture::<BTreeMap<String, u16>>("group-delay"),
        ),
        (
            Delay { delay: 1412 },
            BTreeMap::from([("direct-a".into(), 102), ("direct-b".into(), 112)]),
        )
    );
}

#[test]
fn file_provider() {
    let providers: BTreeMap<String, BTreeMap<String, ProxyProvider>> = fixture("proxy-providers");
    let extra = &providers["providers"]["extra"];
    assert_eq!(
        (
            extra.vehicle,
            extra.test_url.clone(),
            extra
                .proxies
                .iter()
                .map(|proxy| (proxy.name.clone(), proxy.provider_name.clone()))
                .collect::<Vec<_>>(),
            extra.subscription,
        ),
        (
            Vehicle::File,
            Some("https://www.gstatic.com/generate_204".into()),
            vec![
                ("provided-a".into(), Some("extra".into())),
                ("provided-b".into(), Some("extra".into())),
            ],
            None,
        )
    );
}

#[test]
fn rules_and_rule_providers() {
    let stats = RuleStats {
        disabled: false,
        hit_count: 0,
        hit_at: "1970-01-01T08:00:00+08:00".into(),
        miss_count: 0,
        miss_at: "1970-01-01T08:00:00+08:00".into(),
    };
    let rule = |index, kind: &str, payload: &str, proxy: &str| Rule {
        index,
        kind: kind.into(),
        payload: payload.into(),
        proxy: proxy.into(),
        size: -1,
        extra: Some(stats.clone()),
    };
    let rules: BTreeMap<String, Vec<Rule>> = fixture("rules");
    let providers: BTreeMap<String, BTreeMap<String, RuleProvider>> = fixture("rule-providers");
    assert_eq!(
        (
            rules["rules"].clone(),
            providers["providers"]["block"].clone()
        ),
        (
            vec![
                rule(0, "RuleSet", "block", "REJECT"),
                rule(1, "DomainSuffix", "example.org", "FALLBACK"),
                rule(2, "Match", "", "PROXY"),
            ],
            RuleProvider {
                name: "block".into(),
                behavior: "Classical".into(),
                format: "YamlRule".into(),
                rule_count: 2,
                vehicle: Vehicle::File,
                updated_at: "2026-12-03T20:17:20.450588644+08:00".into(),
            }
        )
    );
}

#[test]
fn connections() {
    let snapshot: Connections = fixture("connections");
    let connection = &snapshot.connections[0];
    assert_eq!(
        Connections {
            connections: Vec::new(),
            ..snapshot.clone()
        },
        Connections {
            download_total: snapshot.download_total,
            upload_total: snapshot.upload_total,
            connections: Vec::new(),
            memory: 0,
        }
    );
    assert_eq!(
        connection,
        &Connection {
            id: connection.id.clone(),
            metadata: Metadata {
                network: "tcp".into(),
                kind: "HTTPS".into(),
                source_ip: "127.0.0.1".into(),
                source_port: connection.metadata.source_port.clone(),
                destination_ip: String::new(),
                destination_port: "443".into(),
                host: "speed.cloudflare.com".into(),
                sniff_host: String::new(),
                remote_destination: connection.metadata.remote_destination.clone(),
                inbound_name: "DEFAULT-MIXED".into(),
                dns_mode: "normal".into(),
                process: String::new(),
                process_path: String::new(),
            },
            upload: connection.upload,
            download: connection.download,
            start: connection.start.clone(),
            chains: vec!["direct-a".into(), "PROXY".into()],
            rule: "Match".into(),
            rule_payload: String::new(),
        }
    );
}

#[test]
fn empty_connection_list_is_null() {
    let snapshot: Connections = serde_json::from_str(
        r#"{"downloadTotal":0,"uploadTotal":0,"connections":null,"memory":0}"#,
    )
    .unwrap();
    assert_eq!(
        snapshot,
        Connections {
            download_total: 0,
            upload_total: 0,
            connections: Vec::new(),
            memory: 0,
        }
    );
}
