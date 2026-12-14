use serde::{Deserialize, Serialize};

/// Whether traffic statistics are kept, and for how long.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct StatsSettings {
    /// Collect while the core runs, window open or not, and have the core look up the program
    /// behind each connection (`find-process-mode: always`).
    pub enable: bool,
    pub keep: Keep,
}

impl Default for StatsSettings {
    fn default() -> Self {
        Self {
            enable: true,
            keep: Keep::default(),
        }
    }
}

/// How long the daily totals are kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Keep {
    Week,
    #[default]
    Month,
    Quarter,
    Year,
}

impl Keep {
    /// The days kept, today among them.
    pub const fn days(self) -> i32 {
        match self {
            Self::Week => 7,
            Self::Month => 30,
            Self::Quarter => 90,
            Self::Year => 365,
        }
    }
}
