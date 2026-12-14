use std::{
    fs,
    net::SocketAddr,
    path::{Path, PathBuf},
};

use mihomo_client::{LogLevel, Mode};
use proptest::{collection::vec, prelude::*, sample::select};
use serde_yaml_ng::{Mapping, Value};

use super::*;
use crate::{
    platform::TunSupport,
    settings::{ControllerSettings, TunSettings, TunStack},
};

/// A short home, so the controller socket stays where `AppPaths` first puts it.
fn paths() -> AppPaths {
    AppPaths::at("/zone-home")
}

/// No failure files, since the sandbox's source tree is read-only, and few enough cases for the
/// gate.
fn cases() -> ProptestConfig {
    ProptestConfig {
        failure_persistence: None,
        cases: 256,
        ..ProptestConfig::default()
    }
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/runtime")
}

#[test]
fn golden_fixtures() {
    let mut cases = fs::read_dir(fixtures())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect::<Vec<_>>();
    cases.sort();
    let (built, expected): (Vec<_>, Vec<_>) = cases
        .iter()
        .map(|case| {
            let name = case.file_name().unwrap().to_string_lossy().into_owned();
            let read = |file: &str| fs::read_to_string(case.join(file)).ok();
            let overlay = read("overlay.yaml")
                .map(|text| serde_yaml_ng::from_str::<Overlay>(&text).unwrap())
                .unwrap_or_default();
            let core = read("core.toml")
                .map(|text| toml::from_str::<CoreSettings>(&text).unwrap())
                .unwrap_or_default();
            // The expected files describe Linux; macOS differs only where TUN needs an attached core.
            let yaml = build_on(
                &read("profile.yaml").unwrap(),
                &overlay,
                &core,
                &paths(),
                Platform::Linux,
            )
            .unwrap();
            (
                (
                    name.clone(),
                    serde_yaml_ng::from_str::<Value>(&yaml).unwrap(),
                ),
                (
                    name,
                    serde_yaml_ng::from_str::<Value>(&read("expected.yaml").unwrap()).unwrap(),
                ),
            )
        })
        .unzip();
    assert_eq!(built, expected);
}

#[test]
fn strings_that_look_like_numbers_stay_quoted() {
    // Passwords and Reality short ids are strings to mihomo even when they read as numbers, and
    // leading zeros must not be lost on the way through.
    let yaml = build(
        "password: '0123'\nshort-id: '00112233'\nnote: 'null'\n",
        &Overlay::default(),
        &CoreSettings::default(),
        &paths(),
    )
    .unwrap();
    assert_eq!(
        yaml.lines().take(3).collect::<Vec<_>>(),
        ["password: '0123'", "short-id: '00112233'", "note: 'null'"]
    );
}

#[test]
fn a_profile_must_be_a_yaml_mapping() {
    let errors = ["", "- a\n- b\n", "just text\n"].map(|yaml| {
        build(
            yaml,
            &Overlay::default(),
            &CoreSettings::default(),
            &paths(),
        )
        .unwrap_err()
        .to_string()
    });
    assert_eq!(errors, ["profile is not a YAML mapping"; 3]);
}

#[test]
fn broken_yaml_and_bad_overlays_are_reported() {
    let overlay: Overlay =
        serde_yaml_ng::from_str("prepend:\n  rules: ['MATCH,DIRECT']\n").unwrap();
    let errors = [
        build(
            "mixed-port: [1\n",
            &Overlay::default(),
            &CoreSettings::default(),
            &paths(),
        ),
        build(
            "rules: nope\n",
            &overlay,
            &CoreSettings::default(),
            &paths(),
        ),
    ]
    .map(|result| result.unwrap_err());
    assert_eq!(
        (
            matches!(errors[0], RuntimeError::Profile(_)),
            errors[1].to_string()
        ),
        (true, "rules is not a sequence".to_owned())
    );
}

#[test]
fn last_good_is_copied_both_ways_and_may_be_missing() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    write(&paths, "mixed-port: 1\n").unwrap();
    let missing = restore_last_good(&paths).unwrap_err().to_string();
    promote_last_good(&paths).unwrap();
    write(&paths, "mixed-port: 2\n").unwrap();
    restore_last_good(&paths).unwrap();
    assert_eq!(
        (
            missing,
            [paths.runtime_config(), last_good_file(&paths)]
                .map(|file| fs::read_to_string(file).unwrap()),
        ),
        (
            "there is no last-good runtime config".to_owned(),
            ["mixed-port: 1\n".to_owned(), "mixed-port: 1\n".to_owned()],
        )
    );
}

/// Every key `build` sets, removes or reads, plus a few it ignores. `rules`, `proxies` and
/// `proxy-groups` are left out so that generated profiles never hit a list error.
const KEYS: [&str; 15] = [
    "port",
    "socks-port",
    "redir-port",
    "tproxy-port",
    "external-controller",
    "external-controller-tls",
    "external-controller-unix",
    "secret",
    "mixed-port",
    "allow-lan",
    "mode",
    "log-level",
    "ipv6",
    "tun",
    "dns",
];

fn key() -> impl Strategy<Value = String> {
    prop_oneof![select(KEYS.to_vec()).prop_map(String::from), "[a-z]{1,3}"]
}

fn value() -> impl Strategy<Value = Value> {
    prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::from),
        any::<i32>().prop_map(Value::from),
        "[a-z0-9 ]{0,6}".prop_map(Value::from),
    ]
    .prop_recursive(3, 24, 4, |inner| {
        prop_oneof![
            vec(inner.clone(), 0..4).prop_map(Value::Sequence),
            vec((key(), inner), 0..4).prop_map(|pairs| Value::Mapping(
                pairs
                    .into_iter()
                    .map(|(key, value)| (Value::from(key), value))
                    .collect()
            )),
        ]
    })
}

fn mapping() -> impl Strategy<Value = Mapping> {
    vec((key(), value()), 0..8).prop_map(|pairs| {
        pairs
            .into_iter()
            .map(|(key, value)| (Value::from(key), value))
            .collect()
    })
}

prop_compose! {
    fn core_settings()(
        mode in select(vec![Mode::Rule, Mode::Global, Mode::Direct]),
        log_level in select(vec![
            LogLevel::Debug,
            LogLevel::Info,
            LogLevel::Warning,
            LogLevel::Error,
            LogLevel::Silent,
        ]),
        stack in select(vec![TunStack::System, TunStack::Gvisor, TunStack::Mixed]),
        mixed_port in any::<u16>(),
        flags in any::<[bool; 4]>(),
        dns_hijack in vec("[a-z:0-9.]{1,8}", 0..3),
        tcp in proptest::option::of(any::<SocketAddr>()),
        secret in proptest::option::of("[ -~]{0,8}"),
    ) -> CoreSettings {
        CoreSettings {
            mode,
            mixed_port,
            allow_lan: flags[0],
            log_level,
            ipv6: flags[1],
            tun: TunSettings {
                enable: flags[2],
                stack,
                auto_route: flags[3],
                auto_detect_interface: !flags[3],
                dns_hijack,
            },
            controller: ControllerSettings { tcp, secret },
            ..CoreSettings::default()
        }
    }
}

proptest! {
    #![proptest_config(cases())]

    #[test]
    fn enforced_keys_win_over_the_profile_and_the_overlay(
        profile in mapping(),
        overrides in mapping(),
        remove in vec(key(), 0..4),
        core in core_settings(),
    ) {
        let overlay = Overlay { overrides, remove, ..Overlay::default() };
        let yaml = build(&serde_yaml_ng::to_string(&profile).unwrap(), &overlay, &core, &paths()).unwrap();
        let built: Mapping = serde_yaml_ng::from_str(&yaml).unwrap();

        let enforced = [
            ("external-controller-unix", Some(Value::from("/zone-home/core/mihomo.sock"))),
            ("external-controller", core.controller.tcp.map(|addr| Value::from(addr.to_string()))),
            ("external-controller-tls", None),
            (
                "secret",
                core.controller.secret.clone().filter(|secret| !secret.is_empty()).map(Value::from),
            ),
            ("mixed-port", Some(Value::from(core.mixed_port))),
            ("allow-lan", Some(Value::from(core.allow_lan))),
            ("mode", Some(serde_yaml_ng::to_value(core.mode).unwrap())),
            ("log-level", Some(serde_yaml_ng::to_value(core.log_level).unwrap())),
            ("ipv6", Some(Value::from(core.ipv6))),
            ("find-process-mode", Some(Value::from("always"))),
        ];
        prop_assert_eq!(
            enforced.clone().map(|(key, _)| (key, built.get(key).cloned())),
            enforced
        );

        // Whatever the profile or the overlay put in `tun`, the five keys the app sets win;
        // `enable` only where this platform offers TUN for the core, and `dns-hijack` only where
        // the config has a DNS service to answer what it catches.
        let dns_enabled = built.get("dns").and_then(|dns| dns.get("enable")) == Some(&Value::from(true));
        let tun = serde_yaml_ng::to_value(TunSettings {
            enable: match TunSupport::of(&core.source, Platform::current()) {
                TunSupport::Available => core.tun.enable,
                TunSupport::AttachOnly => false,
            },
            dns_hijack: match dns_enabled {
                true => core.tun.dns_hijack.clone(),
                false => Vec::new(),
            },
            ..core.tun.clone()
        })
        .unwrap();
        let built_tun = built.get("tun").and_then(Value::as_mapping).cloned().unwrap_or_default();
        prop_assert_eq!(
            tun.as_mapping().unwrap().keys().map(|key| (key.clone(), built_tun.get(key).cloned())).collect::<Vec<_>>(),
            tun.as_mapping().unwrap().iter().map(|(key, value)| (key.clone(), Some(value.clone()))).collect::<Vec<_>>(),
        );
    }

    /// mihomo answers what the hijack catches from its DNS service, and without one every
    /// intercepted query fails; so the hijack is on only while the config enables DNS.
    #[test]
    fn dns_hijack_is_on_only_while_the_config_enables_dns(
        core in core_settings(),
        dns in proptest::option::of(any::<bool>()),
    ) {
        let profile = Mapping::from_iter(
            dns.map(|enable| (Value::from("dns"), Value::Mapping(Mapping::from_iter([(Value::from("enable"), Value::from(enable))]))))
        );
        let yaml = build(&serde_yaml_ng::to_string(&profile).unwrap(), &Overlay::default(), &core, &paths()).unwrap();
        let built: Mapping = serde_yaml_ng::from_str(&yaml).unwrap();
        prop_assert_eq!(
            built["tun"]["dns-hijack"].clone(),
            match dns {
                Some(true) => serde_yaml_ng::to_value(&core.tun.dns_hijack).unwrap(),
                Some(false) | None => Value::Sequence(Vec::new()),
            }
        );
    }

    #[test]
    fn profile_ports_are_dropped_but_an_overlay_can_set_them(
        profile in mapping(),
        port in any::<u16>(),
    ) {
        let ports = ["port", "socks-port", "redir-port", "tproxy-port"];
        let overlay = Overlay {
            overrides: Mapping::from_iter([(Value::from("socks-port"), Value::from(port))]),
            ..Overlay::default()
        };
        let build_with = |overlay: &Overlay| -> Mapping {
            serde_yaml_ng::from_str(
                &build(&serde_yaml_ng::to_string(&profile).unwrap(), overlay, &CoreSettings::default(), &paths()).unwrap(),
            )
            .unwrap()
        };
        let plain = build_with(&Overlay::default());
        prop_assert_eq!(
            (
                ports.map(|key| plain.get(key).cloned()),
                build_with(&overlay).get("socks-port").cloned(),
            ),
            ([None, None, None, None], Some(Value::from(port)))
        );
    }
}

#[test]
fn tun_is_on_where_the_settings_ask_unless_macos_runs_the_apps_own_core() {
    use crate::settings::{AttachEndpoint, ConfigDelivery, CoreSource};

    // The whole domain of the rule: both platforms, every kind of core source and delivery, and
    // TUN asked for or not.
    let sources = [
        CoreSource::Managed { binary: None },
        CoreSource::Managed {
            binary: Some("/opt/mihomo".into()),
        },
        CoreSource::Attach {
            endpoint: AttachEndpoint::Unix {
                path: "/var/run/clash-zone.sock".into(),
            },
            delivery: ConfigDelivery::Payload,
        },
        CoreSource::Attach {
            endpoint: AttachEndpoint::Http {
                url: "http://127.0.0.1:9090".into(),
                secret: None,
            },
            delivery: ConfigDelivery::SharedDir {
                path: "/var/lib/clash-zone".into(),
            },
        },
    ];
    let cases = [Platform::Linux, Platform::Macos]
        .into_iter()
        .flat_map(|platform| {
            sources.iter().flat_map(move |source| {
                [false, true].map(|enable| (platform, source.clone(), enable))
            })
        });
    let (built, expected): (Vec<_>, Vec<_>) = cases
        .map(|(platform, source, enable)| {
            let own_core_on_macos = matches!(
                (platform, &source),
                (Platform::Macos, CoreSource::Managed { .. })
            );
            let core = CoreSettings {
                source,
                tun: TunSettings {
                    enable,
                    ..TunSettings::default()
                },
                ..CoreSettings::default()
            };
            let yaml = build_on("{}", &Overlay::default(), &core, &paths(), platform).unwrap();
            let config: Mapping = serde_yaml_ng::from_str(&yaml).unwrap();
            let point = (platform, core.source.clone(), enable);
            (
                (point.clone(), config["tun"]["enable"].clone()),
                (point, Value::from(enable && !own_core_on_macos)),
            )
        })
        .unzip();
    assert_eq!(built, expected);
}

#[test]
fn a_core_attached_over_https_is_given_no_config() {
    use crate::settings::{AttachEndpoint, ConfigDelivery, CoreSource};

    let attached = |url: &str| CoreSettings {
        source: CoreSource::Attach {
            endpoint: AttachEndpoint::Http {
                url: url.into(),
                secret: None,
            },
            delivery: ConfigDelivery::Payload,
        },
        ..CoreSettings::default()
    };
    let profile = "external-controller-tls: 127.0.0.1:9443\n";
    let built = |url: &str| match build(profile, &Overlay::default(), &attached(url), &paths()) {
        Ok(_) => Ok(()),
        Err(RuntimeError::TlsController(url)) => Err(url),
        Err(other) => panic!("unexpected error: {other}"),
    };
    assert_eq!(
        [
            built("https://127.0.0.1:9443"),
            built("http://127.0.0.1:9090")
        ],
        [Err("https://127.0.0.1:9443".to_owned()), Ok(())]
    );
}

#[test]
fn an_attached_core_keeps_the_controller_the_app_reaches_it_on() {
    use crate::settings::{AttachEndpoint, ConfigDelivery, CoreSource};

    let profile =
        "external-controller: 0.0.0.0:9999\nexternal-controller-unix: /tmp/x.sock\nsecret: old\n";
    let attached = |endpoint| CoreSettings {
        source: CoreSource::Attach {
            endpoint,
            delivery: ConfigDelivery::Payload,
        },
        ..CoreSettings::default()
    };
    let controller_of = |core: &CoreSettings| {
        let built: Mapping =
            serde_yaml_ng::from_str(&build(profile, &Overlay::default(), core, &paths()).unwrap())
                .unwrap();
        ["external-controller-unix", "external-controller", "secret"]
            .map(|key| built.get(key).cloned())
    };
    assert_eq!(
        [
            controller_of(&attached(AttachEndpoint::Http {
                url: "http://127.0.0.1:9090".into(),
                secret: Some("s3cret".into()),
            })),
            controller_of(&attached(AttachEndpoint::Http {
                url: "not a url".into(),
                secret: None,
            })),
            controller_of(&attached(AttachEndpoint::Unix {
                path: "/run/clash-zone/mihomo.sock".into(),
            })),
        ],
        [
            [
                None,
                Some(Value::from("127.0.0.1:9090")),
                Some(Value::from("s3cret"))
            ],
            [None, Some(Value::from("0.0.0.0:9999")), None],
            [Some(Value::from("/run/clash-zone/mihomo.sock")), None, None],
        ]
    );
}

mod properties;
