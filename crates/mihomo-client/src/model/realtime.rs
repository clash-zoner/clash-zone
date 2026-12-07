use serde::Deserialize;

use super::LogLevel;

/// One `/traffic` sample: rates in bytes per second, totals in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Traffic {
    pub up: u64,
    pub down: u64,
    #[serde(default)]
    pub up_total: u64,
    #[serde(default)]
    pub down_total: u64,
}

/// One `/memory` sample, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
pub struct Memory {
    pub inuse: u64,
    #[serde(default)]
    pub oslimit: u64,
}

/// One `/logs` line.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct LogLine {
    #[serde(rename = "type")]
    pub level: LogLevel,
    pub payload: String,
}
