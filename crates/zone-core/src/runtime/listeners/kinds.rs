//! The transports each `type` of the `listeners` list binds its port on.
//!
//! The types are the ones mihomo 1.19.34's `listener.ParseListener` accepts, and each mapping was
//! read from the packaged mihomo's source and then checked against `/proc/net/{tcp,udp}{,6}` with
//! the real binary. A listener `type` mihomo does not know makes it refuse the whole config
//! (`unsupport proxy type`), so it never gets as far as binding anything.

use serde_yaml_ng::Value;

use super::{TCP, TCP_AND_UDP, Transport, UDP};

/// What a listener that opens no port binds.
const NONE: &[Transport] = &[];

/// A listener `type` of mihomo 1.19.34.
enum Kind {
    Socks,
    Http,
    Tproxy,
    Redir,
    Mixed,
    Tunnel,
    /// The TUN device: it takes no port.
    Tun,
    Shadowsocks,
    Snell,
    Vmess,
    Vless,
    Trojan,
    Hysteria2,
    Hysteria2Realm,
    Tuic,
    ShadowQuic,
    AnyTls,
    Mieru,
    Sudoku,
    TrustTunnel,
}

impl Kind {
    /// The kind `name` spells; mihomo matches the names exactly, in lower case.
    fn named(name: &str) -> Option<Self> {
        match name {
            "socks" => Some(Self::Socks),
            "http" => Some(Self::Http),
            "tproxy" => Some(Self::Tproxy),
            "redir" => Some(Self::Redir),
            "mixed" => Some(Self::Mixed),
            "tunnel" => Some(Self::Tunnel),
            "tun" => Some(Self::Tun),
            "shadowsocks" => Some(Self::Shadowsocks),
            "snell" => Some(Self::Snell),
            "vmess" => Some(Self::Vmess),
            "vless" => Some(Self::Vless),
            "trojan" => Some(Self::Trojan),
            "hysteria2" => Some(Self::Hysteria2),
            "hysteria2-realm" => Some(Self::Hysteria2Realm),
            "tuic" => Some(Self::Tuic),
            "shadowquic" => Some(Self::ShadowQuic),
            "anytls" => Some(Self::AnyTls),
            "mieru" => Some(Self::Mieru),
            "sudoku" => Some(Self::Sudoku),
            "trusttunnel" => Some(Self::TrustTunnel),
            _ => None,
        }
    }
}

/// The transports the `listeners` entry `entry` binds its port on, or `None` for a `type` that is
/// missing or that mihomo does not know, which opens nothing the app could check.
///
/// - TCP only: `http`, `redir`, `snell` (its UDP relay runs inside the TCP stream), `vless`,
///   `trojan`, `anytls`, `sudoku` and `hysteria2-realm` (an HTTP server), and `vmess` unless its
///   `mkcp-config` is enabled, which moves it to UDP.
/// - UDP only: `hysteria2`, `tuic` and `shadowquic`, which are QUIC.
/// - TCP and UDP unless `udp: false`: `socks`, `mixed`, `tproxy` and `shadowsocks`; a
///   `shadowsocks` with an enabled `kcp-tun` takes UDP only.
/// - `tunnel`: the transports its `network` names. `mieru`: its `transport`. `trusttunnel`: its
///   `network`, TCP when it names none.
/// - `tun` opens a device, not a port.
pub(super) fn transports(entry: &Value) -> Option<&'static [Transport]> {
    let udp_unless_off = || match entry.get("udp").and_then(Value::as_bool) {
        Some(false) => TCP,
        Some(true) | None => TCP_AND_UDP,
    };
    let enabled = |section: &str| {
        entry
            .get(section)
            .and_then(|section| section.get("enable"))
            .and_then(Value::as_bool)
            == Some(true)
    };
    let networks = entry
        .get("network")
        .and_then(Value::as_sequence)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_lowercase)
        .collect::<Vec<_>>();
    Kind::named(entry.get("type")?.as_str()?).map(|kind| match kind {
        Kind::Http
        | Kind::Redir
        | Kind::Snell
        | Kind::Vless
        | Kind::Trojan
        | Kind::AnyTls
        | Kind::Sudoku
        | Kind::Hysteria2Realm => TCP,
        Kind::Hysteria2 | Kind::Tuic | Kind::ShadowQuic => UDP,
        Kind::Socks | Kind::Mixed | Kind::Tproxy => udp_unless_off(),
        Kind::Shadowsocks => match enabled("kcp-tun") {
            true => UDP,
            false => udp_unless_off(),
        },
        Kind::Vmess => match enabled("mkcp-config") {
            true => UDP,
            false => TCP,
        },
        Kind::Tunnel => {
            let names = |network: &str| networks.iter().any(|name| name == network);
            match (names("tcp"), names("udp")) {
                (true, true) => TCP_AND_UDP,
                (true, false) => TCP,
                (false, true) => UDP,
                (false, false) => NONE,
            }
        }
        Kind::Mieru => match entry.get("transport").and_then(Value::as_str) {
            Some("UDP") => UDP,
            Some("TCP") => TCP,
            Some(_) | None => NONE,
        },
        Kind::TrustTunnel => {
            let names = |prefix: &str| networks.iter().any(|name| name.starts_with(prefix));
            match (networks.is_empty() || names("tcp"), names("udp")) {
                (true, true) => TCP_AND_UDP,
                (true, false) => TCP,
                (false, true) => UDP,
                (false, false) => NONE,
            }
        }
        Kind::Tun => NONE,
    })
}

#[cfg(test)]
mod tests {
    use super::{NONE, TCP, TCP_AND_UDP, Transport, UDP, transports};

    /// Each row is one `listeners` entry as mihomo 1.19.34 opens it, seen in `/proc/net`: every
    /// type, and each option that changes what it binds.
    #[test]
    fn every_type_takes_the_transports_mihomo_binds_for_it() {
        let cases: &[(&str, &[Transport])] = &[
            ("{type: socks}", TCP_AND_UDP),
            ("{type: socks, udp: false}", TCP),
            ("{type: mixed}", TCP_AND_UDP),
            ("{type: mixed, udp: false}", TCP),
            ("{type: tproxy}", TCP_AND_UDP),
            ("{type: tproxy, udp: false}", TCP),
            ("{type: http}", TCP),
            ("{type: redir}", TCP),
            ("{type: tunnel, network: [tcp]}", TCP),
            ("{type: tunnel, network: [udp]}", UDP),
            ("{type: tunnel, network: [tcp, udp]}", TCP_AND_UDP),
            ("{type: tunnel, network: [bogus]}", NONE),
            ("{type: tun}", NONE),
            ("{type: shadowsocks}", TCP_AND_UDP),
            ("{type: shadowsocks, udp: false}", TCP),
            ("{type: shadowsocks, kcp-tun: {enable: true}}", UDP),
            ("{type: shadowsocks, kcp-tun: {enable: false}}", TCP_AND_UDP),
            ("{type: snell}", TCP),
            ("{type: vmess}", TCP),
            ("{type: vmess, mkcp-config: {enable: true}}", UDP),
            ("{type: vless}", TCP),
            ("{type: trojan}", TCP),
            ("{type: hysteria2}", UDP),
            ("{type: hysteria2-realm}", TCP),
            ("{type: tuic}", UDP),
            ("{type: shadowquic}", UDP),
            ("{type: anytls}", TCP),
            ("{type: mieru, transport: TCP}", TCP),
            ("{type: mieru, transport: UDP}", UDP),
            ("{type: sudoku}", TCP),
            ("{type: trusttunnel}", TCP),
            ("{type: trusttunnel, network: [UDP]}", UDP),
            ("{type: trusttunnel, network: [tcp, udp]}", TCP_AND_UDP),
        ];
        assert_eq!(
            cases
                .iter()
                .map(|(entry, _)| (*entry, transports(&serde_yaml_ng::from_str(entry).unwrap())))
                .collect::<Vec<_>>(),
            cases
                .iter()
                .map(|(entry, expected)| (*entry, Some(*expected)))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_type_mihomo_does_not_know_binds_nothing_to_check() {
        assert_eq!(
            ["{type: bogus}", "{type: Hysteria2}", "{name: untyped}"]
                .map(|entry| transports(&serde_yaml_ng::from_str(entry).unwrap())),
            [None, None, None]
        );
    }
}
