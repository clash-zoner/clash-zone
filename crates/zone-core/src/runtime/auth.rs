//! A profile's `authentication`, and the requests the app itself sends through the core.
//!
//! mihomo applies the global `authentication` to every listener without `users` of its own, the
//! mixed port included. The app sends no credentials through it: the system proxy it points the
//! desktop at, the exit-IP lookup, the subscription fallback and the core-routing unlock check
//! would all be refused (407) under a profile that sets it, and the desktop would lose its
//! connection. So the connections from the core's own machine skip it, through
//! `skip-auth-prefixes`, while the LAN still has to log in.

use std::net::IpAddr;

use serde_yaml_ng::{Mapping, Value};

/// `config` with the core's own machine added to `skip-auth-prefixes` when it sets
/// `authentication`: loopback, and the address its listeners are bound to, when `allow-lan`
/// binds them to one (a connection from this machine to it comes from it). The profile's own
/// prefixes stay. A config without `authentication` is returned as it is.
pub(super) fn exempt_own_machine(config: &Mapping) -> Mapping {
    let guarded = config
        .get("authentication")
        .and_then(Value::as_sequence)
        .is_some_and(|users| !users.is_empty());
    let bound = match config.get("allow-lan").and_then(Value::as_bool) {
        Some(true) => config
            .get("bind-address")
            .and_then(Value::as_str)
            .and_then(|address| address.parse::<IpAddr>().ok())
            .filter(|address| !address.is_unspecified() && !address.is_loopback())
            .map(|address| match address {
                IpAddr::V4(_) => format!("{address}/32"),
                IpAddr::V6(_) => format!("{address}/128"),
            }),
        Some(false) | None => None,
    };
    let own = ["127.0.0.0/8".to_owned(), "::1/128".to_owned()]
        .into_iter()
        .chain(bound)
        .map(Value::from);
    let mut config = config.clone();
    if guarded {
        let mut prefixes = config
            .get("skip-auth-prefixes")
            .and_then(Value::as_sequence)
            .cloned()
            .unwrap_or_default();
        own.for_each(|prefix| {
            if !prefixes.contains(&prefix) {
                prefixes.push(prefix);
            }
        });
        config.insert(Value::from("skip-auth-prefixes"), Value::Sequence(prefixes));
    }
    config
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mapping(yaml: &str) -> Mapping {
        serde_yaml_ng::from_str(yaml).unwrap()
    }

    #[test]
    fn the_cores_own_machine_skips_a_profiles_authentication() {
        let exempted = |yaml: &str| exempt_own_machine(&mapping(yaml));
        assert_eq!(
            [
                exempted("allow-lan: true\nbind-address: 192.168.1.20\n"),
                exempted("authentication: []\n"),
                exempted("authentication: ['u:p']\nallow-lan: false\nbind-address: 10.0.0.7\n"),
                exempted(
                    "authentication: ['u:p']\nskip-auth-prefixes: [10.0.0.0/8, 127.0.0.0/8]\n"
                ),
                exempted("authentication: ['u:p']\nallow-lan: true\nbind-address: '*'\n"),
                exempted("authentication: ['u:p']\nallow-lan: true\nbind-address: 192.168.1.20\n"),
                exempted("authentication: ['u:p']\nallow-lan: true\nbind-address: 'fd00::1'\n"),
            ],
            [
                mapping("allow-lan: true\nbind-address: 192.168.1.20\n"),
                mapping("authentication: []\n"),
                mapping(
                    "authentication: ['u:p']\nallow-lan: false\nbind-address: 10.0.0.7\n\
                     skip-auth-prefixes: [127.0.0.0/8, '::1/128']\n"
                ),
                mapping(
                    "authentication: ['u:p']\n\
                     skip-auth-prefixes: [10.0.0.0/8, 127.0.0.0/8, '::1/128']\n"
                ),
                mapping(
                    "authentication: ['u:p']\nallow-lan: true\nbind-address: '*'\n\
                     skip-auth-prefixes: [127.0.0.0/8, '::1/128']\n"
                ),
                mapping(
                    "authentication: ['u:p']\nallow-lan: true\nbind-address: 192.168.1.20\n\
                     skip-auth-prefixes: [127.0.0.0/8, '::1/128', 192.168.1.20/32]\n"
                ),
                mapping(
                    "authentication: ['u:p']\nallow-lan: true\nbind-address: 'fd00::1'\n\
                     skip-auth-prefixes: [127.0.0.0/8, '::1/128', 'fd00::1/128']\n"
                ),
            ]
        );
    }
}
