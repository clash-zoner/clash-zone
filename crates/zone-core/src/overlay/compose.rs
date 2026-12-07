use std::collections::HashSet;

use serde_yaml_ng::{Mapping, Value};

use super::{Insertions, Overlay, OverlayError};

/// The top-level lists an overlay can add entries to.
#[derive(Debug, Clone, Copy)]
enum Section {
    Rules,
    Proxies,
    ProxyGroups,
}

impl Section {
    const ALL: [Self; 3] = [Self::Rules, Self::Proxies, Self::ProxyGroups];

    const fn key(self) -> &'static str {
        match self {
            Self::Rules => "rules",
            Self::Proxies => "proxies",
            Self::ProxyGroups => "proxy-groups",
        }
    }

    fn entries(self, insertions: &Insertions) -> &[Value] {
        match self {
            Self::Rules => &insertions.rules,
            Self::Proxies => &insertions.proxies,
            Self::ProxyGroups => &insertions.proxy_groups,
        }
    }

    /// What makes two entries "the same": the `name` of a proxy or group. Rules have no name, and
    /// neither do entries that carry no `name`; those are only ever the same as an exact copy.
    fn identity(self, entry: &Value) -> Option<&Value> {
        match self {
            Self::Rules => None,
            Self::Proxies | Self::ProxyGroups => entry.get("name"),
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Placement {
    Front,
    Back,
}

/// Apply `overlay` to a copy of `profile`.
///
/// In order: `remove` drops top-level keys, `override` deep-merges values (mappings merge
/// recursively, anything else replaces), then `prepend` / `append` add entries to `rules`,
/// `proxies` and `proxy-groups`.
///
/// A list is only touched when the overlay has entries for it, so an empty overlay returns the
/// profile unchanged, even one with an odd `rules` value. When it is touched, a missing or `null`
/// list starts empty and any other non-sequence is [`OverlayError::NotASequence`].
///
/// Entries of `proxies` and `proxy-groups` replace existing ones of the same `name`; the original
/// is dropped so names stay unique. When the overlay itself names one twice, the later entry wins:
/// within a list the one further down, and across lists `append` over `prepend`.
///
/// Rules, and entries without a `name`, are kept once where they first take effect:
///
/// - a prepended one goes first, and exact copies of it further down the list are dropped;
/// - an appended one is left out when the list already holds an exact copy.
///
/// mihomo tries rules in order and uses the first that matches. An exact copy of a rule matches
/// the same connections as the rule, so whichever copy comes second can never be reached, and
/// dropping it changes no routing. Keeping only the first copy is what makes applying an overlay
/// twice give the same config as applying it once.
///
/// Composing again with the same overlay therefore changes nothing, as long as every proxy and
/// group the overlay adds has a `name`, which mihomo requires anyway.
pub fn compose(profile: &Mapping, overlay: &Overlay) -> Result<Mapping, OverlayError> {
    let mut config = profile.clone();
    overlay.remove.iter().for_each(|key| {
        config.shift_remove(key.as_str());
    });
    deep_merge(&mut config, &overlay.overrides);
    Section::ALL
        .into_iter()
        .try_for_each(|section| splice(&mut config, section, overlay))?;
    Ok(config)
}

/// Merge `patch` into `base`: mappings on both sides merge recursively, every other value in
/// `patch` replaces what `base` has. Keys already in `base` keep their position.
fn deep_merge(base: &mut Mapping, patch: &Mapping) {
    patch
        .iter()
        .for_each(|(key, value)| match (base.get_mut(key), value) {
            (Some(Value::Mapping(existing)), Value::Mapping(incoming)) => {
                deep_merge(existing, incoming);
            }
            _ => {
                base.insert(key.clone(), value.clone());
            }
        });
}

/// Add the overlay's entries for `section` to `config`, creating the list when it is missing.
fn splice(config: &mut Mapping, section: Section, overlay: &Overlay) -> Result<(), OverlayError> {
    let prepend = section.entries(&overlay.prepend);
    let append = section.entries(&overlay.append);
    match (prepend.is_empty(), append.is_empty()) {
        (true, true) => Ok(()),
        (false, _) | (_, false) => {
            let existing = match config.get(section.key()) {
                None | Some(Value::Null) => Vec::new(),
                Some(Value::Sequence(items)) => items.clone(),
                Some(Value::Bool(_) | Value::Number(_) | Value::String(_))
                | Some(Value::Mapping(_) | Value::Tagged(_)) => {
                    return Err(OverlayError::NotASequence { key: section.key() });
                }
            };
            let existing = insert_entries(section, existing, prepend, Placement::Front);
            let merged = insert_entries(section, existing, append, Placement::Back);
            config.insert(Value::from(section.key()), Value::Sequence(merged));
            Ok(())
        }
    }
}

/// Put `entries` at the `placement` end of `existing`, dropping the existing entries they replace
/// and the exact copies of unnamed entries that could never take effect; see [`compose`].
fn insert_entries(
    section: Section,
    existing: Vec<Value>,
    entries: &[Value],
    placement: Placement,
) -> Vec<Value> {
    let mut seen = HashSet::new();
    let mut fresh = entries
        .iter()
        .rev()
        .filter(|entry| {
            section
                .identity(entry)
                .is_none_or(|identity| seen.insert(identity))
        })
        .collect::<Vec<_>>();
    fresh.reverse();
    let replaced = fresh
        .iter()
        .filter_map(|entry| section.identity(entry))
        .collect::<HashSet<_>>();
    let kept = existing
        .into_iter()
        .filter(|entry| {
            section
                .identity(entry)
                .is_none_or(|identity| !replaced.contains(identity))
        })
        .collect::<Vec<_>>();
    match placement {
        Placement::Front => {
            let mut placed = HashSet::new();
            let fresh = fresh
                .into_iter()
                .filter(|entry| section.identity(entry).is_some() || placed.insert(*entry))
                .collect::<Vec<_>>();
            let kept = kept
                .into_iter()
                .filter(|entry| section.identity(entry).is_some() || !placed.contains(entry));
            fresh.into_iter().cloned().chain(kept).collect()
        }
        Placement::Back => {
            let mut present = kept.iter().collect::<HashSet<_>>();
            let fresh = fresh
                .into_iter()
                .filter(|entry| section.identity(entry).is_some() || present.insert(*entry))
                .cloned()
                .collect::<Vec<_>>();
            kept.into_iter().chain(fresh).collect()
        }
    }
}
