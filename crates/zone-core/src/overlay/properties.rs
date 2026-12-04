//! Properties of [`compose`] over generated profiles and overlays.

use std::collections::HashSet;

use proptest::{collection::vec, prelude::*};
use serde_yaml_ng::{Mapping, Value};

use super::*;

fn scalar() -> impl Strategy<Value = Value> {
    prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::from),
        any::<i32>().prop_map(Value::from),
        "[a-z0-9 ]{0,6}".prop_map(Value::from),
    ]
}

fn value() -> impl Strategy<Value = Value> {
    scalar().prop_recursive(3, 24, 4, |inner| {
        prop_oneof![
            vec(inner.clone(), 0..4).prop_map(Value::Sequence),
            vec(("[a-z]{1,3}", inner), 0..4).prop_map(|pairs| Value::Mapping(
                pairs
                    .into_iter()
                    .map(|(key, value)| (Value::from(key), value))
                    .collect()
            )),
        ]
    })
}

fn key() -> impl Strategy<Value = String> {
    "rules|proxies|proxy-groups|dns|[a-z]{1,3}"
}

fn mapping() -> impl Strategy<Value = Mapping> {
    vec((key(), value()), 0..6).prop_map(|pairs| {
        pairs
            .into_iter()
            .map(|(key, value)| (Value::from(key), value))
            .collect()
    })
}

/// A rule. Most come from a handful of short strings, so that the profile and the overlay often
/// share one; the rest are any value a hand-edited file might hold.
fn rule() -> impl Strategy<Value = Value> {
    prop_oneof![
        3 => "(DOMAIN|MATCH),[ab]".prop_map(Value::from),
        1 => value(),
    ]
}

/// A proxy or group. Few names and values, so that entries often share a name, and an entry
/// sometimes equals another one exactly.
fn named() -> impl Strategy<Value = Value> {
    ("[a-c]", 0..2_u8).prop_map(|(name, version)| {
        Value::Mapping(Mapping::from_iter([
            (Value::from("name"), Value::from(name)),
            (Value::from("v"), Value::from(version)),
        ]))
    })
}

/// A profile with the three lists an overlay adds to, next to arbitrary other keys. Its proxies
/// and groups may include unnamed entries, as a broken subscription might.
fn listed_profile() -> impl Strategy<Value = Mapping> {
    let entry = || prop_oneof![3 => named(), 1 => value()];
    (
        mapping(),
        vec(rule(), 0..6),
        vec(entry(), 0..5),
        vec(entry(), 0..5),
    )
        .prop_map(|(mut profile, rules, proxies, groups)| {
            [
                ("rules", rules),
                ("proxies", proxies),
                ("proxy-groups", groups),
            ]
            .into_iter()
            .for_each(|(key, entries)| {
                profile.insert(Value::from(key), Value::Sequence(entries));
            });
            profile
        })
}

/// What an overlay adds. Every proxy and group in it has a name, as mihomo requires.
fn insertions() -> impl Strategy<Value = Insertions> {
    (vec(rule(), 0..4), vec(named(), 0..4), vec(named(), 0..4)).prop_map(
        |(rules, proxies, proxy_groups)| Insertions {
            rules,
            proxies,
            proxy_groups,
        },
    )
}

fn overlay() -> impl Strategy<Value = Overlay> {
    (insertions(), insertions(), mapping(), vec(key(), 0..3)).prop_map(
        |(prepend, append, overrides, remove)| Overlay {
            prepend,
            append,
            overrides,
            remove,
        },
    )
}

/// `result`'s values at the keys `patch` sets, descending into the mappings that both have.
fn project(patch: &Mapping, result: &Mapping) -> Mapping {
    patch
        .iter()
        .filter_map(|(key, wanted)| {
            result.get(key).map(|found| {
                let found = match (wanted, found) {
                    (Value::Mapping(wanted), Value::Mapping(found)) => {
                        Value::Mapping(project(wanted, found))
                    }
                    (_, found) => found.clone(),
                };
                (key.clone(), found)
            })
        })
        .collect()
}

fn names() -> impl Strategy<Value = Vec<String>> {
    // Three letters keep collisions, within and across the lists, likely.
    vec("[a-c]", 0..6)
}

fn entries(names: &[String], from: &str) -> Vec<(String, Value)> {
    names
        .iter()
        .enumerate()
        .map(|(at, name)| {
            (
                name.clone(),
                serde_yaml_ng::from_str(&format!("{{name: {name}, from: {from}, at: {at}}}"))
                    .unwrap(),
            )
        })
        .collect()
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, cases: 256, ..ProptestConfig::default() })]

    /// The profile's lists may hold anything here, so this also covers a `rules` that is not a
    /// sequence.
    #[test]
    fn an_empty_overlay_leaves_the_profile_unchanged(profile in mapping()) {
        prop_assert_eq!(compose(&profile, &Overlay::default()).unwrap(), profile);
    }

    /// Mapping equality ignores key order, as mihomo does; list order is compared.
    #[test]
    fn applying_an_overlay_again_changes_nothing(
        profile in listed_profile(),
        overlay in overlay(),
    ) {
        match compose(&profile, &overlay) {
            Ok(once) => prop_assert_eq!(compose(&once, &overlay).unwrap(), once),
            Err(error) => prop_assert!(
                matches!(error, OverlayError::NotASequence { .. }),
                "{error}"
            ),
        }
    }

    /// The runtime config applies the app's keys as a last overlay of only `override` and
    /// `remove`: whatever the user's overlay added, set or removed, those keys end as it says.
    #[test]
    fn keys_a_later_overlay_sets_or_removes_always_win(
        profile in listed_profile(),
        user in overlay(),
        overrides in mapping(),
        remove in vec(key(), 0..3),
    ) {
        let enforced = Overlay { overrides, remove, ..Overlay::default() };
        match compose(&profile, &user) {
            Ok(composed) => {
                let config = compose(&composed, &enforced).unwrap();
                let removed = enforced
                    .remove
                    .iter()
                    .filter(|key| !enforced.overrides.contains_key(key.as_str()))
                    .map(|key| (key.clone(), config.get(key.as_str()).cloned()))
                    .collect::<Vec<_>>();
                prop_assert_eq!(
                    (project(&enforced.overrides, &config), removed.clone()),
                    (
                        enforced.overrides.clone(),
                        removed.into_iter().map(|(key, _)| (key, None)).collect()
                    )
                );
            }
            Err(error) => prop_assert!(
                matches!(error, OverlayError::NotASequence { .. }),
                "{error}"
            ),
        }
    }

    #[test]
    fn an_overlay_name_appears_once_and_other_entries_keep_their_order(
        existing in names(),
        prepend in names(),
        append in names(),
    ) {
        let (existing, prepend, append) = (
            entries(&existing, "profile"),
            entries(&prepend, "prepend"),
            entries(&append, "append"),
        );
        let values = |entries: &[(String, Value)]| entries.iter().map(|(_, entry)| entry.clone()).collect::<Vec<_>>();
        let profile = Mapping::from_iter([(Value::from("proxies"), Value::Sequence(values(&existing)))]);
        let overlay = Overlay {
            prepend: Insertions { proxies: values(&prepend), ..Insertions::default() },
            append: Insertions { proxies: values(&append), ..Insertions::default() },
            ..Overlay::default()
        };

        // Reference model: an overlay entry survives unless a later overlay entry has its name,
        // and a profile entry survives unless any overlay entry has its name.
        let added = prepend.iter().chain(&append).collect::<Vec<_>>();
        let survivors = |range: std::ops::Range<usize>| {
            range
                .filter(|&at| !added[at + 1..].iter().any(|(name, _)| *name == added[at].0))
                .map(|at| added[at].1.clone())
                .collect::<Vec<_>>()
        };
        let overlay_names = added.iter().map(|(name, _)| name.clone()).collect::<HashSet<_>>();
        let expected = [
            survivors(0..prepend.len()),
            existing
                .iter()
                .filter(|(name, _)| !overlay_names.contains(name))
                .map(|(_, entry)| entry.clone())
                .collect(),
            survivors(prepend.len()..added.len()),
        ]
        .concat();

        let composed = compose(&profile, &overlay).unwrap();
        let result = composed["proxies"].as_sequence().cloned().unwrap_or_default();
        let appearances = overlay_names
            .iter()
            .map(|name| result.iter().filter(|entry| entry["name"] == name.as_str()).count())
            .collect::<Vec<_>>();
        prop_assert_eq!(appearances, vec![1; overlay_names.len()]);
        prop_assert_eq!(
            composed,
            Mapping::from_iter([(Value::from("proxies"), Value::Sequence(expected))])
        );
    }
}
