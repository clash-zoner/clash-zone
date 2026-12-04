//! The page as one flat list of rows, so a single virtual list can scroll thousands of members.
//!
//! [`rows`] is pure: it turns the store and the toolbar's choices into [`Row`]s, and each row kind
//! has one fixed height, which the virtual list needs up front.

use std::collections::HashMap;

use gpui_kit::{Pixels, px};
use jiff::Timestamp;

use crate::store::{DelayState, Store};

/// The space between cards, across and down.
pub const GAP: f32 = 8.;
/// A member card's height.
pub const CARD_HEIGHT: f32 = 52.;
/// A group header with a gap above and below it.
pub const GROUP_ROW: f32 = 64.;
/// A row of member cards with the gap below it.
const MEMBER_ROW: f32 = CARD_HEIGHT + GAP;

/// The order members are listed in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sort {
    /// As the profile lists them.
    #[default]
    Config,
    Name,
    /// Fastest first, then those not measured, then those that timed out.
    Delay,
}

impl Sort {
    pub const ALL: [Self; 3] = [Self::Config, Self::Name, Self::Delay];
}

/// Whether a group shows its members under its header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fold {
    Expanded,
    Collapsed,
}

impl Fold {
    pub const fn flipped(self) -> Self {
        match self {
            Self::Expanded => Self::Collapsed,
            Self::Collapsed => Self::Expanded,
        }
    }
}

/// One line of the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    /// A group's header; `shown` is how many of its members the filter keeps.
    Group {
        name: String,
        shown: usize,
        fold: Fold,
    },
    /// Up to one row of cards of an expanded group, in the order they are shown.
    Members { group: String, members: Vec<String> },
}

impl Row {
    pub fn height(&self) -> Pixels {
        px(match self {
            Self::Group { .. } => GROUP_ROW,
            Self::Members { .. } => MEMBER_ROW,
        })
    }
}

/// What the toolbar and the group headers decide about the rows.
pub struct Query<'a> {
    /// The filter text; members whose name contains it, ignoring case, are kept.
    pub filter: &'a str,
    pub sort: Sort,
    /// The groups the user folded or unfolded; the first group starts open and the rest closed.
    pub folds: &'a HashMap<String, Fold>,
    /// How many member cards fit in a row.
    pub columns: usize,
    /// The time the delays are sorted at, which decides whether a measurement still counts.
    pub now: Timestamp,
}

/// The rows to draw: each group that has a match for the filter, with the members of the
/// unfolded ones in rows of `columns`.
pub fn rows(store: &Store, query: &Query) -> Vec<Row> {
    let needle = query.filter.trim().to_lowercase();
    let columns = query.columns.max(1);
    store
        .groups()
        .into_iter()
        .enumerate()
        .filter_map(|(index, group)| {
            let mut members: Vec<&String> = group
                .all
                .iter()
                .filter(|member| {
                    // A hidden group, such as the one unlock checks use, is no member to pick.
                    store.proxies.get(*member).is_none_or(|proxy| !proxy.hidden)
                        && (needle.is_empty() || member.to_lowercase().contains(needle.as_str()))
                })
                .collect();
            let fold = query
                .folds
                .get(&group.name)
                .copied()
                .unwrap_or(match index {
                    0 => Fold::Expanded,
                    _ => Fold::Collapsed,
                });
            // A filter leaves out the groups it has nothing to show of.
            let listed = !members.is_empty() || needle.is_empty();
            listed.then(|| {
                let header = Row::Group {
                    name: group.name.clone(),
                    shown: members.len(),
                    fold,
                };
                let body = match fold {
                    Fold::Collapsed => Vec::new(),
                    Fold::Expanded => {
                        match query.sort {
                            Sort::Config => {}
                            Sort::Name => {
                                members.sort_by_cached_key(|member| member.to_lowercase())
                            }
                            Sort::Delay => members.sort_by_cached_key(|member| {
                                match store.delay(member, query.now) {
                                    Some(DelayState::Measured(delay)) => (0, delay),
                                    Some(DelayState::Testing) | None => (1, 0),
                                    Some(DelayState::Failed) => (2, 0),
                                }
                            }),
                        }
                        members
                            .chunks(columns)
                            .map(|chunk| Row::Members {
                                group: group.name.clone(),
                                members: chunk.iter().map(|member| (*member).clone()).collect(),
                            })
                            .collect()
                    }
                };
                std::iter::once(header).chain(body).collect::<Vec<_>>()
            })
        })
        .flatten()
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use mihomo_client::{DelayRecord, Proxy, ProxyKind};

    use super::*;
    use crate::bridge::Event;

    /// When the history below was measured; the rows are laid out at the same moment.
    const MEASURED: &str = "2026-12-03T20:17:22.147477694+08:00";

    fn proxy(name: &str, kind: ProxyKind, all: &[&str], history: &[u16]) -> Proxy {
        Proxy {
            name: name.into(),
            kind,
            alive: true,
            udp: true,
            history: history
                .iter()
                .map(|delay| DelayRecord {
                    time: MEASURED.into(),
                    delay: *delay,
                })
                .collect(),
            extra: BTreeMap::new(),
            provider_name: None,
            now: None,
            all: all.iter().map(|member| (*member).into()).collect(),
            fixed: None,
            test_url: None,
            hidden: false,
            icon: None,
        }
    }

    /// Two groups, `Auto` and `Pick`, over nodes with delays 120, none, and a timeout.
    fn store() -> Store {
        let mut store = Store::default();
        store.apply(Event::Proxies(BTreeMap::from([
            (
                "GLOBAL".into(),
                proxy("GLOBAL", ProxyKind::Selector, &["Auto", "Pick"], &[]),
            ),
            (
                "Auto".into(),
                proxy("Auto", ProxyKind::UrlTest, &["hk", "Jp", "us", "sg"], &[]),
            ),
            (
                "Pick".into(),
                proxy("Pick", ProxyKind::Selector, &["hk", "us"], &[]),
            ),
            ("hk".into(), proxy("hk", ProxyKind::Vmess, &[], &[120])),
            ("Jp".into(), proxy("Jp", ProxyKind::Trojan, &[], &[])),
            ("us".into(), proxy("us", ProxyKind::Vmess, &[], &[0])),
            ("sg".into(), proxy("sg", ProxyKind::Vmess, &[], &[40])),
        ])));
        store
    }

    fn row_names(rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|row| match row {
                Row::Group { name, shown, fold } => format!("{name}:{shown}:{fold:?}"),
                Row::Members { members, .. } => members.join(","),
            })
            .collect()
    }

    fn query<'a>(
        filter: &'a str,
        sort: Sort,
        folds: &'a HashMap<String, Fold>,
        columns: usize,
    ) -> Query<'a> {
        Query {
            filter,
            sort,
            folds,
            columns,
            now: MEASURED.parse().unwrap(),
        }
    }

    #[test]
    fn only_the_first_group_starts_open_and_members_fill_rows_of_the_columns() {
        let store = store();
        let folds = HashMap::new();
        assert_eq!(
            row_names(&rows(&store, &query("", Sort::Config, &folds, 3))),
            ["Auto:4:Expanded", "hk,Jp,us", "sg", "Pick:2:Collapsed"]
        );
    }

    #[test]
    fn hidden_groups_are_not_listed_as_members() {
        let mut store = Store::default();
        store.apply(Event::Proxies(BTreeMap::from([
            (
                "GLOBAL".into(),
                proxy("GLOBAL", ProxyKind::Selector, &["Pick", "Unlock"], &[]),
            ),
            (
                "Pick".into(),
                proxy("Pick", ProxyKind::Selector, &["hk", "Unlock"], &[]),
            ),
            (
                "Unlock".into(),
                Proxy {
                    hidden: true,
                    ..proxy("Unlock", ProxyKind::Selector, &["hk"], &[])
                },
            ),
            ("hk".into(), proxy("hk", ProxyKind::Vmess, &[], &[])),
        ])));
        let folds = HashMap::new();
        assert_eq!(
            row_names(&rows(&store, &query("", Sort::Config, &folds, 4))),
            ["Pick:1:Expanded", "hk"]
        );
    }

    #[test]
    fn the_filter_ignores_case_and_hides_groups_without_a_match() {
        let store = store();
        let folds = HashMap::from([("Pick".to_owned(), Fold::Expanded)]);
        assert_eq!(
            row_names(&rows(&store, &query("JP", Sort::Config, &folds, 4))),
            ["Auto:1:Expanded", "Jp"]
        );
        assert_eq!(
            row_names(&rows(&store, &query("hk", Sort::Config, &folds, 4))),
            ["Auto:1:Expanded", "hk", "Pick:1:Expanded", "hk"]
        );
    }

    #[test]
    fn members_sort_by_name_or_by_delay_with_timeouts_last() {
        let store = store();
        let folds = HashMap::new();
        assert_eq!(
            [Sort::Name, Sort::Delay]
                .map(|sort| row_names(&rows(&store, &query("", sort, &folds, 4)))),
            [
                vec!["Auto:4:Expanded", "hk,Jp,sg,us", "Pick:2:Collapsed"],
                vec!["Auto:4:Expanded", "sg,hk,Jp,us", "Pick:2:Collapsed"],
            ]
            .map(|rows| rows.into_iter().map(String::from).collect::<Vec<_>>())
        );
    }
}
