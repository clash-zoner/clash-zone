//! Settings changes for an attached core that runs its own config.
//!
//! While no profile is active the app hands an attached core no config, so a settings change
//! reaches it as a `PATCH /configs` of the keys that changed. The core keeps patched values only
//! until it restarts: then it loads its own config file again.
//!
//! mihomo answers a patch with 204 even for a key it ignored or could not apply, such as TUN
//! without the rights to open a device, or a port another program holds, which also closes the
//! listener on the old port. So the core's `/configs` is read back after the patch; if a key did
//! not take, or the patch or the read-back failed, every key the patch sent goes back to what the
//! core had before.

use mihomo_client::{Client, ConfigPatch, Configs, TunPatch};

use super::SessionError;
use crate::settings::{CoreSettings, TunSettings, TunStack};

/// Change the core behind `client` from `previous` to `next` settings, which have the same source.
///
/// Settings that mihomo cannot change while it runs fail with [`SessionError::NeedsProfile`]
/// before anything is sent; keys the core did not apply fail with [`SessionError::NotApplied`].
#[tracing::instrument(level = "debug", skip_all, err)]
pub(super) async fn apply(
    client: &Client,
    previous: &CoreSettings,
    next: &CoreSettings,
) -> Result<(), SessionError> {
    let patch = changes(previous, next)
        .map_err(|settings| SessionError::NeedsProfile(settings.join(" and ")))?;
    // A change only the app reads, such as whether it keeps statistics, asks nothing of the core:
    // a core that cannot be reached does not hold it back.
    if patch == ConfigPatch::default() {
        return Ok(());
    }
    let before = client.configs().await?;
    // From here on the core may hold the patch whatever it answers: a patch or a read-back that
    // fails is put back like a key that did not take, or the session would keep the previous
    // settings while the core runs the new ones.
    let applied = async {
        client.patch_configs(&patch).await?;
        let got = reported(&client.configs().await?, &patch);
        let (wanted_tun, got_tun) = (
            patch.tun.clone().unwrap_or_default(),
            got.tun.clone().unwrap_or_default(),
        );
        let missed: Vec<&str> = [
            ("mode", patch.mode != got.mode),
            ("log-level", patch.log_level != got.log_level),
            ("mixed-port", patch.mixed_port != got.mixed_port),
            ("allow-lan", patch.allow_lan != got.allow_lan),
            ("ipv6", patch.ipv6 != got.ipv6),
            ("tun.enable", wanted_tun.enable != got_tun.enable),
            ("tun.stack", wanted_tun.stack != got_tun.stack),
            (
                "tun.auto-route",
                wanted_tun.auto_route != got_tun.auto_route,
            ),
            (
                "tun.auto-detect-interface",
                wanted_tun.auto_detect_interface != got_tun.auto_detect_interface,
            ),
            // mihomo sorts the list as it applies it (`listener/config/tun.go`, `Tun::Sort`).
            (
                "tun.dns-hijack",
                sorted(&wanted_tun.dns_hijack) != sorted(&got_tun.dns_hijack),
            ),
        ]
        .into_iter()
        .filter_map(|(key, differs)| differs.then_some(key))
        .collect();
        match missed.as_slice() {
            [] => Ok(()),
            keys => Err(SessionError::NotApplied(keys.join(", "))),
        }
    }
    .await;
    match applied {
        Ok(()) => Ok(()),
        Err(error) => {
            if let Err(error) = client.patch_configs(&reported(&before, &patch)).await {
                tracing::warn!(%error, "could not put the attached core back");
            }
            Err(error)
        }
    }
}

/// `value` when it differs from `before`.
fn changed<T: PartialEq + Clone>(before: &T, value: &T) -> Option<T> {
    (before != value).then(|| value.clone())
}

/// The patch that takes a core from `previous` to `next`: the keys that changed, and only those,
/// since the core's own config, not the app's settings, holds the rest. `Err` names the settings
/// that changed but only reach a core in a config the app hands it.
fn changes(previous: &CoreSettings, next: &CoreSettings) -> Result<ConfigPatch, Vec<&'static str>> {
    // Taken apart in full, so that a new setting has to be sorted into one kind or the other.
    let CoreSettings {
        source: _,
        mode,
        mixed_port,
        unlock_port,
        allow_lan,
        log_level,
        ipv6,
        tun,
        // A core that runs its own config looks programs up as that config says; statistics
        // still count it, by the names the core gives.
        stats: _,
        // A change of it never gets here: the session refuses it for an attached core.
        controller: _,
        // No core reads where the core is downloaded from: the session changes nothing for it.
        download: _,
    } = next;
    let TunSettings {
        enable,
        stack,
        auto_route,
        auto_detect_interface,
        dns_hijack,
    } = tun;
    let fixed: Vec<&'static str> = (previous.unlock_port != *unlock_port)
        .then_some("the unlock check port")
        .into_iter()
        .collect();
    match fixed.as_slice() {
        [] => Ok(ConfigPatch {
            mode: changed(&previous.mode, mode),
            log_level: changed(&previous.log_level, log_level),
            mixed_port: changed(&previous.mixed_port, mixed_port),
            allow_lan: changed(&previous.allow_lan, allow_lan),
            ipv6: changed(&previous.ipv6, ipv6),
            tun: Some(TunPatch {
                enable: changed(&previous.tun.enable, enable),
                stack: changed(&previous.tun.stack, stack).map(|stack| stack.as_str().to_owned()),
                auto_route: changed(&previous.tun.auto_route, auto_route),
                auto_detect_interface: changed(
                    &previous.tun.auto_detect_interface,
                    auto_detect_interface,
                ),
                dns_hijack: changed(&previous.tun.dns_hijack, dns_hijack),
            })
            .filter(|tun| *tun != TunPatch::default()),
        }),
        names => Err(names.to_vec()),
    }
}

/// What `configs` shows for each key `like` sets, spelled as a patch: what a patch is compared
/// with, and what puts those keys back. mihomo shows the TUN stack capitalized (`gVisor`); a
/// stack it shows under a name the app does not know is left out.
/// `list` in the order mihomo keeps it, to compare one sent with one it reports.
fn sorted(list: &Option<Vec<String>>) -> Option<Vec<String>> {
    list.clone().map(|mut list| {
        list.sort();
        list
    })
}

fn reported(configs: &Configs, like: &ConfigPatch) -> ConfigPatch {
    let ConfigPatch {
        mode,
        log_level,
        mixed_port,
        allow_lan,
        ipv6,
        tun,
    } = like;
    let shown = &configs.tun;
    ConfigPatch {
        mode: mode.map(|_| configs.mode),
        log_level: log_level.map(|_| configs.log_level),
        mixed_port: mixed_port.map(|_| configs.mixed_port),
        allow_lan: allow_lan.map(|_| configs.allow_lan),
        ipv6: ipv6.map(|_| configs.ipv6),
        tun: tun.as_ref().map(|tun| {
            let TunPatch {
                enable,
                stack,
                auto_route,
                auto_detect_interface,
                dns_hijack,
            } = tun;
            TunPatch {
                enable: enable.map(|_| shown.enable),
                stack: stack.as_ref().and_then(|_| {
                    [TunStack::System, TunStack::Gvisor, TunStack::Mixed]
                        .map(TunStack::as_str)
                        .into_iter()
                        .find(|known| known.eq_ignore_ascii_case(&shown.stack))
                        .map(str::to_owned)
                }),
                auto_route: auto_route.map(|_| shown.auto_route),
                auto_detect_interface: auto_detect_interface.map(|_| shown.auto_detect_interface),
                dns_hijack: dns_hijack.as_ref().map(|_| shown.dns_hijack.clone()),
            }
        }),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use mihomo_client::{Endpoint, LogLevel, Mode, Tun};
    use serde_json::{Value, json};

    use super::*;
    use crate::fake_http::{FakeResponse, FakeServer};

    /// Whether the app keeps statistics is the app's alone: an attached core that does not answer
    /// does not hold the change back, and is not asked anything.
    #[tokio::test]
    async fn a_change_the_core_does_not_read_sends_nothing() {
        let server = FakeServer::start(|_| FakeResponse::new(500, r#"{"message":"down"}"#)).await;
        let client = Client::new(Endpoint::Http {
            base: server.url("").parse().unwrap(),
            secret: None,
        })
        .unwrap();
        let next = CoreSettings {
            stats: crate::stats::StatsSettings {
                enable: false,
                ..crate::stats::StatsSettings::default()
            },
            ..CoreSettings::default()
        };
        let outcome = apply(&client, &CoreSettings::default(), &next)
            .await
            .map_err(|error| error.to_string());
        assert_eq!((outcome, server.requests().len()), (Ok(()), 0));
    }

    #[tokio::test]
    async fn a_patch_whose_read_back_fails_is_put_back() {
        // The core takes the patch, then fails the read-back that should show it.
        let reads = AtomicUsize::new(0);
        let server = FakeServer::start(move |request| {
            match (request.method.as_str(), request.target.as_str()) {
                ("GET", "/configs") => match reads.fetch_add(1, Ordering::SeqCst) {
                    0 => FakeResponse::new(
                        200,
                        r#"{"mixed-port":7890,"mode":"rule","log-level":"info","tun":{"enable":false,"stack":"System"}}"#,
                    ),
                    _ => FakeResponse::new(500, r#"{"message":"busy"}"#),
                },
                ("PATCH", "/configs") => FakeResponse::new(204, ""),
                (_, _) => FakeResponse::new(404, ""),
            }
        })
        .await;
        let client = Client::new(Endpoint::Http {
            base: server.url("").parse().unwrap(),
            secret: None,
        })
        .unwrap();
        let previous = CoreSettings::default();
        let next = CoreSettings {
            mixed_port: 7891,
            tun: TunSettings {
                enable: true,
                ..TunSettings::default()
            },
            ..CoreSettings::default()
        };
        let outcome = apply(&client, &previous, &next)
            .await
            .map_err(|error| error.to_string());
        let asked: Vec<(String, Option<Value>)> = server
            .requests()
            .into_iter()
            .map(|request| {
                (
                    format!("{} {}", request.method, request.target),
                    serde_json::from_slice(&request.body).ok(),
                )
            })
            .collect();
        assert_eq!(
            (outcome, asked),
            (
                Err("the core did not accept the change: controller answered 500: busy".into()),
                vec![
                    ("GET /configs".into(), None),
                    (
                        "PATCH /configs".into(),
                        Some(json!({"mixed-port": 7891, "tun": {"enable": true}}))
                    ),
                    ("GET /configs".into(), None),
                    (
                        "PATCH /configs".into(),
                        Some(json!({"mixed-port": 7890, "tun": {"enable": false}}))
                    ),
                ]
            )
        );
    }

    /// mihomo sorts `tun.dns-hijack` as it applies it: a list it took in another order counts as
    /// applied, not as one to put back.
    #[tokio::test]
    async fn a_dns_hijack_list_the_core_sorts_counts_as_applied() {
        let hijack = std::sync::Mutex::new(vec!["any:53".to_owned()]);
        let server = FakeServer::start(move |request| {
            let mut hijack = hijack.lock().unwrap();
            match (request.method.as_str(), request.target.as_str()) {
                ("PATCH", "/configs") => {
                    let patch: Value = serde_json::from_slice(&request.body).unwrap();
                    *hijack = serde_json::from_value(patch["tun"]["dns-hijack"].clone()).unwrap();
                    hijack.sort();
                    FakeResponse::new(204, "")
                }
                ("GET", "/configs") => FakeResponse::new(
                    200,
                    json!({
                        "mixed-port": 7890,
                        "mode": "rule",
                        "log-level": "info",
                        "tun": {"enable": false, "stack": "System", "dns-hijack": *hijack}
                    })
                    .to_string(),
                ),
                (_, _) => FakeResponse::new(404, ""),
            }
        })
        .await;
        let client = Client::new(Endpoint::Http {
            base: server.url("").parse().unwrap(),
            secret: None,
        })
        .unwrap();
        let next = CoreSettings {
            tun: TunSettings {
                dns_hijack: vec!["tcp://any:53".into(), "any:53".into()],
                ..TunSettings::default()
            },
            ..CoreSettings::default()
        };
        let outcome = apply(&client, &CoreSettings::default(), &next)
            .await
            .map_err(|error| error.to_string());
        let patches = server
            .requests()
            .into_iter()
            .filter(|request| request.method == "PATCH")
            .count();
        assert_eq!((outcome, patches), (Ok(()), 1));
    }

    #[test]
    fn sends_only_what_changed_and_names_what_a_patch_cannot_change() {
        let previous = CoreSettings::default();
        let tun_and_mode = CoreSettings {
            mode: Mode::Global,
            tun: TunSettings {
                enable: true,
                dns_hijack: vec!["tcp://any:53".into()],
                ..TunSettings::default()
            },
            ..CoreSettings::default()
        };
        let log_level = CoreSettings {
            log_level: LogLevel::Debug,
            ..CoreSettings::default()
        };
        let listeners = CoreSettings {
            log_level: LogLevel::Debug,
            unlock_port: 17889,
            ..CoreSettings::default()
        };
        assert_eq!(
            [tun_and_mode, log_level, listeners].map(|next| changes(&previous, &next)),
            [
                Ok(ConfigPatch {
                    mode: Some(Mode::Global),
                    tun: Some(TunPatch {
                        enable: Some(true),
                        dns_hijack: Some(vec!["tcp://any:53".into()]),
                        ..TunPatch::default()
                    }),
                    ..ConfigPatch::default()
                }),
                Ok(ConfigPatch {
                    log_level: Some(LogLevel::Debug),
                    ..ConfigPatch::default()
                }),
                Err(vec!["the unlock check port"]),
            ]
        );
    }

    #[test]
    fn reads_back_the_keys_a_patch_set_in_its_spelling() {
        let configs = |stack: &str| Configs {
            port: 0,
            socks_port: 0,
            redir_port: 0,
            tproxy_port: 0,
            mixed_port: 7890,
            allow_lan: false,
            bind_address: "*".into(),
            mode: Mode::Rule,
            log_level: LogLevel::Warning,
            ipv6: true,
            tun: Tun {
                stack: stack.into(),
                ..Tun::default()
            },
        };
        let patch = ConfigPatch {
            log_level: Some(LogLevel::Debug),
            tun: Some(TunPatch {
                enable: Some(true),
                stack: Some("system".into()),
                ..TunPatch::default()
            }),
            ..ConfigPatch::default()
        };
        let expected = |stack: Option<&str>| ConfigPatch {
            log_level: Some(LogLevel::Warning),
            tun: Some(TunPatch {
                enable: Some(false),
                stack: stack.map(str::to_owned),
                ..TunPatch::default()
            }),
            ..ConfigPatch::default()
        };
        assert_eq!(
            ["gVisor", "Mips"].map(|stack| reported(&configs(stack), &patch)),
            [expected(Some("gvisor")), expected(None)]
        );
    }
}
