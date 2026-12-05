//! The way unlock checks reach the node the user picks for them.
//!
//! mihomo sends everything that arrives on a listener with a `proxy:` field through that proxy or
//! group, before it looks at the mode or the rules. So every runtime config gets a hidden select
//! group of every node, [`UNLOCK_GROUP`], and a mixed listener on `127.0.0.1` at the
//! `unlock_port` that sends everything through it. Selecting a node in that group over the
//! controller takes effect without a reload, points the checks at it whatever the rules say, and
//! leaves the user's own groups and traffic alone. `include-all` takes the nodes of the profile's
//! proxy providers too; a profile without any nodes leaves the group with mihomo's `COMPATIBLE`,
//! which goes direct.

use serde_yaml_ng::{Mapping, Value};

use super::RuntimeError;
use crate::{
    overlay::{Insertions, Overlay, OverlayError, compose},
    settings::CoreSettings,
};

/// The hidden group whose selected node unlock checks go through.
pub const UNLOCK_GROUP: &str = "clash-zone-unlock";
/// The listener that sends everything through [`UNLOCK_GROUP`]; listeners have their own names.
const LISTENER: &str = "clash-zone-unlock";

/// Add [`UNLOCK_GROUP`] and its listener to `config`, replacing a group or listener of the same
/// name and keeping every other one.
pub(super) fn route_checks(config: &Mapping, core: &CoreSettings) -> Result<Mapping, RuntimeError> {
    let entry = |pairs: Vec<(&str, Value)>| {
        Value::Mapping(
            pairs
                .into_iter()
                .map(|(key, value)| (Value::from(key), value))
                .collect(),
        )
    };
    let group = entry(vec![
        ("name", Value::from(UNLOCK_GROUP)),
        ("type", Value::from("select")),
        ("include-all", Value::from(true)),
        ("hidden", Value::from(true)),
    ]);
    let listener = entry(vec![
        ("name", Value::from(LISTENER)),
        ("type", Value::from("mixed")),
        ("listen", Value::from("127.0.0.1")),
        ("port", Value::from(core.unlock_port)),
        ("proxy", Value::from(UNLOCK_GROUP)),
        // A listener without `users` takes the profile's global `authentication`, which the
        // checks do not send; an empty list is mihomo's "no authentication" for this listener
        // alone (`listener/inbound/auth.go`), and it only listens on 127.0.0.1.
        ("users", Value::Sequence(Vec::new())),
    ]);
    let mut config = compose(
        config,
        &Overlay {
            append: Insertions {
                proxy_groups: vec![group],
                ..Insertions::default()
            },
            ..Overlay::default()
        },
    )?;
    let others = match config.get("listeners") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Sequence(listeners)) => listeners
            .iter()
            .filter(|other| other.get("name") != Some(&Value::from(LISTENER)))
            .cloned()
            .collect(),
        Some(Value::Bool(_) | Value::Number(_) | Value::String(_))
        | Some(Value::Mapping(_) | Value::Tagged(_)) => {
            return Err(OverlayError::NotASequence { key: "listeners" }.into());
        }
    };
    config.insert(
        Value::from("listeners"),
        Value::Sequence(others.into_iter().chain([listener]).collect()),
    );
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mapping(text: &str) -> Mapping {
        serde_yaml_ng::from_str(text).unwrap()
    }

    #[test]
    fn keeps_the_profiles_own_groups_and_listeners_and_replaces_its_namesakes() {
        let core = CoreSettings {
            unlock_port: 17889,
            ..CoreSettings::default()
        };
        let profile = mapping(
            "proxy-groups:\n  \
               - {name: Pick, type: select, proxies: [a]}\n  \
               - {name: clash-zone-unlock, type: select, proxies: [a]}\n\
             listeners:\n  \
               - {name: own, type: socks, port: 1080}\n  \
               - {name: clash-zone-unlock, type: http, port: 1}\n",
        );
        assert_eq!(
            [
                route_checks(&profile, &core).unwrap(),
                route_checks(&mapping("rules: ['MATCH,DIRECT']\n"), &core).unwrap(),
            ],
            [
                mapping(
                    "proxy-groups:\n  \
                       - {name: Pick, type: select, proxies: [a]}\n  \
                       - {name: clash-zone-unlock, type: select, include-all: true, hidden: true}\n\
                     listeners:\n  \
                       - {name: own, type: socks, port: 1080}\n  \
                       - {name: clash-zone-unlock, type: mixed, listen: 127.0.0.1, port: 17889, \
                          proxy: clash-zone-unlock, users: []}\n",
                ),
                mapping(
                    "rules: ['MATCH,DIRECT']\n\
                     proxy-groups:\n  \
                       - {name: clash-zone-unlock, type: select, include-all: true, hidden: true}\n\
                     listeners:\n  \
                       - {name: clash-zone-unlock, type: mixed, listen: 127.0.0.1, port: 17889, \
                          proxy: clash-zone-unlock, users: []}\n",
                ),
            ]
        );
    }

    #[test]
    fn listeners_that_are_not_a_list_are_reported() {
        let error = route_checks(&mapping("listeners: {a: 1}\n"), &CoreSettings::default())
            .unwrap_err()
            .to_string();
        assert_eq!(error, "listeners is not a sequence");
    }
}
