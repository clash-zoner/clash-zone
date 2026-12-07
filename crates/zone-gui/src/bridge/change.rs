//! A settings change from the window, applied onto the settings in effect.
//!
//! The window sends whole settings: the ones it asks for, and the ones its change was built on.
//! By the time the worker takes them it may have changed the settings itself: the tray or a
//! hotkey switched the mode, the system proxy or TUN, or a backup was restored. Saving what the
//! window asked for as it is would put those back. So the worker applies what the window changed,
//! every value that differs between the two, onto the settings in effect, and keeps the rest.
//!
//! Values are compared as serde writes them to the settings file. A table (a struct) is merged
//! key by key; anything else, a number, a string or a list such as the connection columns, is
//! replaced whole. A table with a `kind` is one variant of an enum (`CoreSource`,
//! `AttachEndpoint`, `ConfigDelivery`), merged key by key only while all three have the same
//! variant; otherwise the window's replaces it whole. Where both changed the same value, the
//! window's change, which the worker takes last, wins.

use serde_json::{Map, Value};
use zone_core::Settings;

/// Settings the window asks for, and the settings it built them on.
#[derive(Debug, Clone, PartialEq)]
pub struct SettingsChange {
    pub base: Settings,
    pub next: Settings,
}

impl SettingsChange {
    /// `current` with every value this change changes set as it asks.
    pub fn onto(&self, current: &Settings) -> Settings {
        let value = serde_json::to_value::<&Settings>;
        match (
            current == &self.base,
            value(current),
            value(&self.base),
            value(&self.next),
        ) {
            (true, ..) => self.next.clone(),
            (false, Ok(current), Ok(base), Ok(next)) => {
                serde_json::from_value(merge(current, &base, &next))
                    .unwrap_or_else(|_| self.next.clone())
            }
            (false, Err(_), _, _) | (false, _, Err(_), _) | (false, _, _, Err(_)) => {
                self.next.clone()
            }
        }
    }
}

/// `current` with what changed from `base` to `next`.
fn merge(current: Value, base: &Value, next: &Value) -> Value {
    match (current, base, next) {
        (current, base, next) if base == next => current,
        (Value::Object(current), Value::Object(base), Value::Object(next))
            if current.get("kind") == base.get("kind") && base.get("kind") == next.get("kind") =>
        {
            Value::Object(merge_tables(current, base, next))
        }
        (_, _, next) => next.clone(),
    }
}

fn merge_tables(
    mut current: Map<String, Value>,
    base: &Map<String, Value>,
    next: &Map<String, Value>,
) -> Map<String, Value> {
    next.iter()
        .filter(|(key, value)| base.get(*key) != Some(*value))
        .for_each(|(key, value)| {
            let merged = match (current.remove(key), base.get(key)) {
                (Some(current), Some(base)) => merge(current, base, value),
                (Some(_) | None, None) | (None, Some(_)) => value.clone(),
            };
            current.insert(key.clone(), merged);
        });
    base.keys()
        .filter(|key| !next.contains_key(*key))
        .for_each(|key| {
            current.remove(key);
        });
    current
}

#[cfg(test)]
mod tests {
    use mihomo_client::Mode;
    use proptest::prelude::*;
    use zone_core::{AttachEndpoint, ColumnPreference, ConfigDelivery, CoreSource};

    use super::*;

    /// One value a change may set, across tables, lists, options and enum variants.
    #[derive(Debug, Clone)]
    enum Edit {
        Mode(Mode),
        MixedPort(u16),
        AllowLan(bool),
        SystemProxy(bool),
        Bypass(Vec<String>),
        Accent(Option<String>),
        Columns(Vec<u16>),
        Managed(Option<String>),
        Attached(String),
        AttachedUrl(String),
    }

    impl Edit {
        fn apply(&self, settings: &mut Settings) {
            match self {
                Self::Mode(mode) => settings.core.mode = *mode,
                Self::MixedPort(port) => settings.core.mixed_port = *port,
                Self::AllowLan(on) => settings.core.allow_lan = *on,
                Self::SystemProxy(on) => settings.system_proxy.enable = *on,
                Self::Bypass(hosts) => settings.system_proxy.bypass = hosts.clone(),
                Self::Accent(accent) => settings.ui.accent = accent.clone(),
                Self::Columns(widths) => {
                    settings.ui.connection_columns = widths
                        .iter()
                        .map(|width| ColumnPreference {
                            key: format!("column-{width}"),
                            width: *width,
                            visible: true,
                        })
                        .collect()
                }
                Self::Managed(binary) => {
                    settings.core.source = CoreSource::Managed {
                        binary: binary.as_ref().map(Into::into),
                    }
                }
                Self::Attached(url) => {
                    settings.core.source = CoreSource::Attach {
                        endpoint: AttachEndpoint::Http {
                            url: url.clone(),
                            secret: None,
                        },
                        delivery: ConfigDelivery::Payload,
                    }
                }
                // A new URL for an attached core; a managed one is left alone.
                Self::AttachedUrl(new) => match &mut settings.core.source {
                    CoreSource::Attach {
                        endpoint: AttachEndpoint::Http { url, .. },
                        ..
                    } => *url = new.clone(),
                    CoreSource::Attach {
                        endpoint: AttachEndpoint::Unix { .. },
                        ..
                    }
                    | CoreSource::Managed { .. } => {}
                },
            }
        }
    }

    fn edit() -> impl Strategy<Value = Edit> {
        let word = "[a-z]{1,3}";
        prop_oneof![
            prop_oneof![Just(Mode::Rule), Just(Mode::Global), Just(Mode::Direct)]
                .prop_map(Edit::Mode),
            (1024..1030u16).prop_map(Edit::MixedPort),
            any::<bool>().prop_map(Edit::AllowLan),
            any::<bool>().prop_map(Edit::SystemProxy),
            proptest::collection::vec(word, 0..3).prop_map(Edit::Bypass),
            proptest::option::of(word).prop_map(Edit::Accent),
            proptest::collection::vec(1..4u16, 0..3).prop_map(Edit::Columns),
            proptest::option::of(word).prop_map(Edit::Managed),
            word.prop_map(Edit::Attached),
            word.prop_map(Edit::AttachedUrl),
        ]
    }

    fn settings() -> impl Strategy<Value = Settings> {
        proptest::collection::vec(edit(), 0..4).prop_map(|edits| {
            let mut settings = Settings::default();
            edits.iter().for_each(|edit| edit.apply(&mut settings));
            settings
        })
    }

    proptest! {
        #![proptest_config(ProptestConfig {
            failure_persistence: None,
            cases: 256,
            ..ProptestConfig::default()
        })]

        /// Every value the window changed is set as it asks, every other one stays as the
        /// worker has it; and with nothing changed meanwhile, the window gets what it asked for.
        #[test]
        fn a_change_sets_what_the_window_changed_and_keeps_the_rest(
            base in settings(),
            worker in proptest::collection::vec(edit(), 0..3),
            window in proptest::collection::vec(edit(), 0..3),
        ) {
            let with = |edits: &[Edit]| {
                let mut settings = base.clone();
                edits.iter().for_each(|edit| edit.apply(&mut settings));
                settings
            };
            let (current, change) = (
                with(&worker),
                SettingsChange { base: base.clone(), next: with(&window) },
            );
            prop_assert_eq!(
                (change.onto(&current), change.onto(&base)),
                (expected(&current, &change.base, &change.next), change.next.clone())
            );
        }
    }

    /// The value in effect, unless the change changed it.
    fn pick<T: PartialEq + Clone>(current: &T, base: &T, next: &T) -> T {
        match base == next {
            true => current.clone(),
            false => next.clone(),
        }
    }

    /// What the module promises, value by value, for the values [`Edit`] sets.
    fn expected(current: &Settings, base: &Settings, next: &Settings) -> Settings {
        let source = match (&current.core.source, &base.core.source, &next.core.source) {
            (
                CoreSource::Managed { binary: current },
                CoreSource::Managed { binary: base },
                CoreSource::Managed { binary: next },
            ) => CoreSource::Managed {
                binary: pick(current, base, next),
            },
            (
                CoreSource::Attach {
                    endpoint:
                        AttachEndpoint::Http {
                            url: current,
                            secret,
                        },
                    delivery,
                },
                CoreSource::Attach {
                    endpoint: AttachEndpoint::Http { url: base, .. },
                    ..
                },
                CoreSource::Attach {
                    endpoint: AttachEndpoint::Http { url: next, .. },
                    ..
                },
            ) => CoreSource::Attach {
                endpoint: AttachEndpoint::Http {
                    url: pick(current, base, next),
                    secret: secret.clone(),
                },
                delivery: delivery.clone(),
            },
            (current, base, next) => pick(current, base, next),
        };
        let mut expected = current.clone();
        expected.core.source = source;
        expected.core.mode = pick(&current.core.mode, &base.core.mode, &next.core.mode);
        expected.core.mixed_port = pick(
            &current.core.mixed_port,
            &base.core.mixed_port,
            &next.core.mixed_port,
        );
        expected.core.allow_lan = pick(
            &current.core.allow_lan,
            &base.core.allow_lan,
            &next.core.allow_lan,
        );
        expected.system_proxy = zone_core::SystemProxySettings {
            enable: pick(
                &current.system_proxy.enable,
                &base.system_proxy.enable,
                &next.system_proxy.enable,
            ),
            bypass: pick(
                &current.system_proxy.bypass,
                &base.system_proxy.bypass,
                &next.system_proxy.bypass,
            ),
        };
        expected.ui.accent = pick(&current.ui.accent, &base.ui.accent, &next.ui.accent);
        expected.ui.connection_columns = pick(
            &current.ui.connection_columns,
            &base.ui.connection_columns,
            &next.ui.connection_columns,
        );
        expected
    }
}
