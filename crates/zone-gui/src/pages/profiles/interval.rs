//! How often a remote profile updates itself, as the interval picker offers it and the cards say it.

use gpui_kit::{SharedString, component::searchable_list::SearchableListItem};
use rust_i18n::t;
use zone_core::UpdatePolicy;

/// The intervals the picker offers: manual, then one, six, twelve, twenty-four and seventy-two
/// hours.
pub const CHOICES: [UpdatePolicy; 6] = [
    UpdatePolicy::Manual,
    UpdatePolicy::Every { minutes: 60 },
    UpdatePolicy::Every { minutes: 360 },
    UpdatePolicy::Every { minutes: 720 },
    UpdatePolicy::Every { minutes: 1_440 },
    UpdatePolicy::Every { minutes: 4_320 },
];

/// An interval choice in the picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Interval(pub UpdatePolicy);

impl SearchableListItem for Interval {
    type Value = Self;

    fn title(&self) -> SharedString {
        label(self.0).into()
    }

    fn value(&self) -> &Self::Value {
        self
    }
}

/// The policy as the picker lists it: an `Every` of no minutes never updates, as `Manual`
/// does.
pub fn listed(policy: UpdatePolicy) -> Interval {
    match policy {
        UpdatePolicy::Every { minutes: 0 } => Interval(UpdatePolicy::Manual),
        UpdatePolicy::Every { .. } | UpdatePolicy::Manual => Interval(policy),
    }
}

/// `Manual`, `6 h`, or, for a period that is not a whole number of hours, `90 min`.
pub fn label(policy: UpdatePolicy) -> String {
    match listed(policy).0 {
        UpdatePolicy::Manual => t!("profiles.interval.manual").to_string(),
        UpdatePolicy::Every { minutes } => match minutes % 60 {
            0 => t!("profiles.interval.hours", hours = minutes / 60).to_string(),
            _ => t!("profiles.interval.minutes", minutes = minutes).to_string(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_policy_is_listed_and_named_by_its_period() {
        crate::locale::Locale::En.initialize();
        assert_eq!(
            [
                UpdatePolicy::Manual,
                UpdatePolicy::Every { minutes: 0 },
                UpdatePolicy::Every { minutes: 1_440 },
                UpdatePolicy::Every { minutes: 90 },
            ]
            .map(|policy| (listed(policy), label(policy))),
            [
                (Interval(UpdatePolicy::Manual), "Manual".to_owned()),
                (Interval(UpdatePolicy::Manual), "Manual".to_owned()),
                (
                    Interval(UpdatePolicy::Every { minutes: 1_440 }),
                    "24 h".to_owned()
                ),
                (
                    Interval(UpdatePolicy::Every { minutes: 90 }),
                    "90 min".to_owned()
                ),
            ]
        );
    }
}
