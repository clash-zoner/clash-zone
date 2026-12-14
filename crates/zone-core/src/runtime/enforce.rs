use mihomo_client::Mode;
use serde_yaml_ng::{Mapping, Value};

use crate::{
    overlay::Overlay,
    paths::AppPaths,
    platform::{Platform, TunSupport},
    settings::{AttachEndpoint, CoreSettings, CoreSource},
};

/// The keys the app owns, as an overlay applied after the user's so that it always wins.
///
/// - The controller keys follow the core the app talks to; see [`controller_keys`].
/// - `external-controller` is the optional TCP controller for dashboards: set from the settings,
///   removed otherwise, and `secret` likewise. A profile must not be able to open a network
///   controller by itself, so `external-controller-tls` is always removed.
/// - `mixed-port`, `allow-lan`, `mode`, `log-level` and `ipv6` come straight from the settings.
/// - `find-process-mode` is `always` while statistics are on, so they can tell programs apart, and
///   the profile's otherwise.
/// - `tun` merges the settings' keys over whatever else the profile configures there (`device`,
///   `mtu`, `strict-route`, ...). `enable` stays off where [`TunSupport::of`] says TUN is not
///   available for this core, whatever the settings say. `dns-hijack` is the settings' list only
///   while `config`, the profile with its overlay, enables `dns`: mihomo answers what the hijack
///   catches from its DNS service, and without one it answers every intercepted query with
///   SERVFAIL, which would break name resolution through TUN. With no DNS service the list is
///   empty, so DNS packets travel through TUN as ordinary UDP and follow the rules.
pub(super) fn enforced(
    core: &CoreSettings,
    paths: &AppPaths,
    platform: Platform,
    config: &Mapping,
) -> Overlay {
    let tun = &core.tun;
    let controller = controller_keys(core, paths);
    let removed = controller
        .iter()
        .filter_map(|(key, directive)| match directive {
            Directive::Remove => Some(*key),
            Directive::Set(_) | Directive::Keep => None,
        });
    let set = [
        ("mixed-port", Value::from(core.mixed_port)),
        ("allow-lan", Value::from(core.allow_lan)),
        ("mode", Value::from(mode_name(core.mode))),
        ("log-level", Value::from(core.log_level.as_str())),
        ("ipv6", Value::from(core.ipv6)),
        (
            "tun",
            Value::Mapping(
                [
                    (
                        "enable",
                        Value::from(match TunSupport::of(&core.source, platform) {
                            TunSupport::Available => tun.enable,
                            TunSupport::AttachOnly => false,
                        }),
                    ),
                    ("stack", Value::from(tun.stack.as_str())),
                    ("auto-route", Value::from(tun.auto_route)),
                    (
                        "auto-detect-interface",
                        Value::from(tun.auto_detect_interface),
                    ),
                    (
                        "dns-hijack",
                        Value::Sequence(
                            match config
                                .get("dns")
                                .and_then(|dns| dns.get("enable"))
                                .and_then(Value::as_bool)
                            {
                                Some(true) => {
                                    tun.dns_hijack.iter().cloned().map(Value::from).collect()
                                }
                                Some(false) | None => Vec::new(),
                            },
                        ),
                    ),
                ]
                .into_iter()
                .map(|(key, value)| (Value::from(key), value))
                .collect::<Mapping>(),
            ),
        ),
    ];
    Overlay {
        overrides: set
            .into_iter()
            .chain(
                controller
                    .iter()
                    .filter_map(|(key, directive)| match directive {
                        Directive::Set(value) => Some((*key, value.clone())),
                        Directive::Remove | Directive::Keep => None,
                    }),
            )
            // Statistics break traffic down by program, which mihomo looks up only when asked to.
            // Without them the profile says, as before.
            .chain(
                core.stats
                    .enable
                    .then(|| ("find-process-mode", Value::from("always"))),
            )
            .map(|(key, value)| (Value::from(key), value))
            .collect(),
        remove: ["external-controller-tls"]
            .into_iter()
            .chain(removed)
            .map(String::from)
            .collect(),
        ..Overlay::default()
    }
}

/// `mode` as mihomo's config spells it.
pub(super) const fn mode_name(mode: Mode) -> &'static str {
    match mode {
        Mode::Rule => "rule",
        Mode::Global => "global",
        Mode::Direct => "direct",
    }
}

/// What the runtime config does with one controller key.
enum Directive {
    Set(Value),
    Remove,
    /// Leave the profile's value alone.
    Keep,
}

/// The controller keys follow whoever the app talks to, so that reloading a config never moves
/// the controller out from under the app:
///
/// - a managed core listens on the app's socket, plus the optional TCP controller from settings;
/// - an attached core keeps the endpoint the app reaches it on. An HTTP endpoint whose URL has no
///   usable `host:port` leaves the profile's `external-controller` as it is.
fn controller_keys(core: &CoreSettings, paths: &AppPaths) -> [(&'static str, Directive); 3] {
    let optional = |value: Option<Value>| value.map_or(Directive::Remove, Directive::Set);
    let tcp = optional(
        core.controller
            .tcp
            .map(|addr| Value::from(addr.to_string())),
    );
    let secret = |secret: Option<&str>| {
        optional(secret.filter(|secret| !secret.is_empty()).map(Value::from))
    };
    let socket =
        |path: &std::path::Path| Directive::Set(Value::from(path.to_string_lossy().into_owned()));
    match &core.source {
        CoreSource::Managed { .. } => [
            (
                "external-controller-unix",
                socket(&paths.controller_socket()),
            ),
            ("external-controller", tcp),
            ("secret", secret(core.controller.secret.as_deref())),
        ],
        CoreSource::Attach {
            endpoint: AttachEndpoint::Unix { path },
            ..
        } => [
            ("external-controller-unix", socket(path)),
            ("external-controller", tcp),
            ("secret", secret(core.controller.secret.as_deref())),
        ],
        CoreSource::Attach {
            endpoint: AttachEndpoint::Http { url, secret: key },
            ..
        } => [
            ("external-controller-unix", Directive::Remove),
            (
                "external-controller",
                url.parse::<url::Url>()
                    .ok()
                    .and_then(|url| {
                        Some(format!(
                            "{}:{}",
                            url.host_str()?,
                            url.port_or_known_default()?
                        ))
                    })
                    .map_or(Directive::Keep, |address| {
                        Directive::Set(Value::from(address))
                    }),
            ),
            ("secret", secret(key.as_deref())),
        ],
    }
}
