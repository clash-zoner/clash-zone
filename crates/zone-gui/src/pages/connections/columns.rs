//! The connections table's columns: which there are, in what order, how wide and whether shown,
//! and what each sorts by.

use std::cmp::Ordering;

use gpui_kit::{Pixels, px};
use zone_core::ColumnPreference;

use super::rows::Row;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Col {
    Host,
    Network,
    Kind,
    Chains,
    Rule,
    Upload,
    Download,
    UploadSpeed,
    DownloadSpeed,
    Age,
}

impl Col {
    /// In the order a fresh table shows them.
    pub const ALL: [Self; 10] = [
        Self::Host,
        Self::Network,
        Self::Kind,
        Self::Chains,
        Self::Rule,
        Self::Upload,
        Self::Download,
        Self::UploadSpeed,
        Self::DownloadSpeed,
        Self::Age,
    ];

    /// The column's id in settings, in the translation keys (`connections.col.<key>`) and in the
    /// tests.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Host => "host",
            Self::Network => "network",
            Self::Kind => "type",
            Self::Chains => "chains",
            Self::Rule => "rule",
            Self::Upload => "upload",
            Self::Download => "download",
            Self::UploadSpeed => "upload_speed",
            Self::DownloadSpeed => "download_speed",
            Self::Age => "age",
        }
    }

    const fn default_width(self) -> f32 {
        match self {
            Self::Host => 200.,
            Self::Network => 64.,
            Self::Kind => 70.,
            Self::Chains => 170.,
            Self::Rule => 170.,
            Self::Upload | Self::Download => 80.,
            Self::UploadSpeed | Self::DownloadSpeed => 92.,
            Self::Age => 72.,
        }
    }

    /// Numbers line up on their right edge.
    pub const fn numeric(self) -> bool {
        match self {
            Self::Upload | Self::Download | Self::UploadSpeed | Self::DownloadSpeed | Self::Age => {
                true
            }
            Self::Host | Self::Network | Self::Kind | Self::Chains | Self::Rule => false,
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|col| col.key() == key)
    }

    fn compare(self, a: &Row, b: &Row) -> Ordering {
        let text = |a: &str, b: &str| a.to_lowercase().cmp(&b.to_lowercase());
        match self {
            Self::Host => text(&a.host, &b.host),
            Self::Network => text(&a.network, &b.network),
            Self::Kind => text(&a.kind, &b.kind),
            Self::Chains => text(&a.chains, &b.chains),
            Self::Rule => text(&a.rule, &b.rule),
            Self::Upload => a.upload.cmp(&b.upload),
            Self::Download => a.download.cmp(&b.download),
            Self::UploadSpeed => a.upload_speed.cmp(&b.upload_speed),
            Self::DownloadSpeed => a.download_speed.cmp(&b.download_speed),
            Self::Age => a.age.cmp(&b.age),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Ascending,
    Descending,
}

/// The column the rows are sorted by, and which way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sort {
    pub col: Col,
    pub direction: Direction,
}

/// Order rows by `sort`; with none, newest first, so the table does not shuffle between
/// snapshots (mihomo sends them in no particular order).
pub fn sort_rows(rows: &mut [Row], sort: Option<Sort>) {
    match sort {
        Some(Sort {
            col,
            direction: Direction::Ascending,
        }) => rows.sort_by(|a, b| col.compare(a, b)),
        Some(Sort {
            col,
            direction: Direction::Descending,
        }) => rows.sort_by(|a, b| col.compare(b, a)),
        None => rows.sort_by_key(|row| row.age),
    }
}

/// One column as the table has it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Slot {
    pub col: Col,
    pub width: Pixels,
    pub visible: bool,
}

/// Every column in the user's order, with the width and visibility each has.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout(Vec<Slot>);

impl Layout {
    pub fn standard() -> Self {
        Self(
            Col::ALL
                .map(|col| Slot {
                    col,
                    width: px(col.default_width()),
                    visible: true,
                })
                .to_vec(),
        )
    }

    /// The layout saved in settings: its columns in its order, then any column it does not know
    /// (added since it was saved) at the end; keys no longer columns are dropped.
    /// The columns of closed connections, which have no speed any more.
    pub fn closed() -> Self {
        Self(
            Self::standard()
                .0
                .into_iter()
                .map(|slot| Slot {
                    visible: !matches!(slot.col, Col::UploadSpeed | Col::DownloadSpeed),
                    ..slot
                })
                .collect(),
        )
    }

    pub fn from_preferences(preferences: &[ColumnPreference]) -> Self {
        let mut saved: Vec<Slot> = preferences
            .iter()
            .filter_map(|saved| {
                Col::from_key(&saved.key).map(|col| Slot {
                    col,
                    width: px(f32::from(saved.width)),
                    visible: saved.visible,
                })
            })
            .collect();
        let missing: Vec<Slot> = Self::standard()
            .0
            .into_iter()
            .filter(|slot| saved.iter().all(|kept| kept.col != slot.col))
            .collect();
        saved.extend(missing);
        Self(saved)
    }

    pub fn preferences(&self) -> Vec<ColumnPreference> {
        self.0
            .iter()
            .map(|slot| ColumnPreference {
                key: slot.col.key().to_owned(),
                width: f32::from(slot.width).round() as u16,
                visible: slot.visible,
            })
            .collect()
    }

    pub fn slots(&self) -> &[Slot] {
        &self.0
    }

    /// The shown columns, in order: the ones the table's own column numbers count.
    pub fn visible(&self) -> Vec<Slot> {
        self.0.iter().filter(|slot| slot.visible).copied().collect()
    }

    /// Take the widths the table reports for the shown columns.
    pub fn resize(&mut self, widths: &[Pixels]) {
        self.0
            .iter_mut()
            .filter(|slot| slot.visible)
            .zip(widths)
            .for_each(|(slot, width)| slot.width = *width);
    }

    /// Move the shown column `from` to where the shown column `to` is.
    pub fn shift(&mut self, from: usize, to: usize) {
        let shown: Vec<usize> = (0..self.0.len()).filter(|ix| self.0[*ix].visible).collect();
        if let (Some(from), Some(to)) = (shown.get(from), shown.get(to)) {
            let slot = self.0.remove(*from);
            self.0.insert(*to, slot);
        }
    }

    /// Show or hide a column; the last shown column stays.
    pub fn toggle(&mut self, col: Col) {
        let shown = self.0.iter().filter(|slot| slot.visible).count();
        if let Some(slot) = self.0.iter_mut().find(|slot| slot.col == col) {
            match (slot.visible, shown) {
                (true, 1) => {}
                (visible, _) => slot.visible = !visible,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_layouts_keep_their_order_and_pick_up_new_columns() {
        let saved = [
            ColumnPreference {
                key: "age".into(),
                width: 120,
                visible: true,
            },
            ColumnPreference {
                key: "gone".into(),
                width: 50,
                visible: true,
            },
            ColumnPreference {
                key: "host".into(),
                width: 300,
                visible: false,
            },
        ];
        let layout = Layout::from_preferences(&saved);
        assert_eq!(
            (
                layout
                    .slots()
                    .iter()
                    .map(|slot| (slot.col.key(), f32::from(slot.width), slot.visible))
                    .collect::<Vec<_>>(),
                Layout::from_preferences(&layout.preferences()),
                Layout::from_preferences(&[]),
            ),
            (
                vec![
                    ("age", 120., true),
                    ("host", 300., false),
                    ("network", 64., true),
                    ("type", 70., true),
                    ("chains", 170., true),
                    ("rule", 170., true),
                    ("upload", 80., true),
                    ("download", 80., true),
                    ("upload_speed", 92., true),
                    ("download_speed", 92., true),
                ],
                layout,
                Layout::standard(),
            )
        );
    }

    #[test]
    fn the_table_edits_reach_the_shown_columns_only() {
        let mut layout = Layout::standard();
        layout.toggle(Col::Network);
        layout.resize(&[px(300.), px(95.)]);
        layout.shift(3, 0);
        let order: Vec<_> = layout.visible().iter().map(|slot| slot.col.key()).collect();
        let widths: Vec<_> = layout
            .slots()
            .iter()
            .take(3)
            .map(|slot| f32::from(slot.width))
            .collect();
        assert_eq!(
            (order, widths),
            (
                vec![
                    "rule",
                    "host",
                    "type",
                    "chains",
                    "upload",
                    "download",
                    "upload_speed",
                    "download_speed",
                    "age",
                ],
                vec![170., 300., 64.],
            )
        );
    }

    #[test]
    fn the_last_shown_column_stays() {
        let mut layout = Layout::standard();
        Col::ALL.into_iter().for_each(|col| layout.toggle(col));
        assert_eq!(
            layout
                .visible()
                .iter()
                .map(|slot| slot.col)
                .collect::<Vec<_>>(),
            vec![Col::Age]
        );
    }
}
