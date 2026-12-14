//! Traffic statistics: what moved through the core, by program, host, device, proxy and rule.
//!
//! mihomo reports only the connections open now, each with the bytes it moved so far, and the
//! core's running totals. A [`Collector`] folds one snapshot after another into what moved since
//! the one before, and the connections that closed in between.
//!
//! The totals are exact: they are the difference of the core's own. What is told apart by
//! program, host and so on is only what open connections show, so a connection that opened and
//! closed between two snapshots, and the last bytes of one that closed, count in the totals
//! but in no breakdown.

mod collector;
mod files;
mod ledger;
#[cfg(test)]
mod properties;
mod report;
mod settings;
#[cfg(test)]
mod tests;

use std::io;

use mihomo_client::Connection;
use serde::{Deserialize, Serialize};

pub use collector::Collector;
pub use ledger::{BREAKDOWN_KEYS, Breakdown, CLOSED_KEPT, DayTotals, Ledger, Tallying};
pub use report::{History, Range, Ranked, Report};
pub use settings::{Keep, StatsSettings};

/// A calendar day where the app runs, which the daily totals are kept by.
pub type Day = jiff::civil::Date;

/// Why the daily totals could not be written or deleted.
#[derive(Debug, thiserror::Error)]
pub enum StatsError {
    #[error("traffic statistics I/O failed: {0}")]
    Io(#[from] io::Error),
    #[error("traffic statistics could not be encoded: {0}")]
    Encode(#[from] serde_json::Error),
}

/// What traffic is told apart by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Dimension {
    /// The program that opened the connection, where the core could find it.
    Process,
    /// The domain the connection is for, or its address where the core knows no domain.
    Host,
    /// The device the connection came from, by its address.
    Source,
    /// The node the connection leaves by, such as `DIRECT`.
    Proxy,
    /// The rule that picked the connection's route.
    Rule,
}

impl Dimension {
    pub const ALL: [Self; 5] = [
        Self::Process,
        Self::Host,
        Self::Source,
        Self::Proxy,
        Self::Rule,
    ];
}

/// Bytes moved each way, and how many connections opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Tally {
    pub upload: u64,
    pub download: u64,
    pub connections: u64,
}

impl Tally {
    /// Both added up, saturating rather than wrapping.
    pub const fn plus(self, other: Self) -> Self {
        Self {
            upload: self.upload.saturating_add(other.upload),
            download: self.download.saturating_add(other.download),
            connections: self.connections.saturating_add(other.connections),
        }
    }
}

/// Where a connection falls in each [`Dimension`]. A key the core does not know is empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keys {
    pub process: String,
    pub host: String,
    pub source: String,
    pub proxy: String,
    pub rule: String,
}

impl Keys {
    pub fn of(connection: &Connection) -> Self {
        let metadata = &connection.metadata;
        let host = [
            &metadata.host,
            &metadata.sniff_host,
            &metadata.destination_ip,
        ]
        .into_iter()
        .find(|name| !name.is_empty())
        .cloned()
        .unwrap_or_default();
        Self {
            process: metadata.process.clone(),
            host,
            source: metadata.source_ip.clone(),
            // Innermost first: the node the connection leaves by.
            proxy: connection.chains.first().cloned().unwrap_or_default(),
            rule: connection.rule_label(),
        }
    }

    pub fn get(&self, dimension: Dimension) -> &str {
        match dimension {
            Dimension::Process => &self.process,
            Dimension::Host => &self.host,
            Dimension::Source => &self.source,
            Dimension::Proxy => &self.proxy,
            Dimension::Rule => &self.rule,
        }
    }
}

/// What one snapshot added to the one before.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Folded {
    /// Everything the core moved, from its own totals, and the connections that opened.
    pub total: Tally,
    /// What each open connection moved; only connections that moved something or are new.
    pub moved: Vec<Moved>,
    /// The connections gone since, as they were last seen, by id.
    pub closed: Vec<Closed>,
}

/// What one connection moved since the snapshot before. `bytes.connections` is 1 for a
/// connection that is new.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Moved {
    pub keys: Keys,
    pub bytes: Tally,
}

/// A connection that closed, as last seen, and when its closing was noticed, in seconds since
/// the epoch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Closed {
    pub connection: Connection,
    pub closed_at: i64,
}
