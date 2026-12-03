use serde::Deserialize;

/// One routing rule, as in `GET /rules`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Rule {
    #[serde(default)]
    pub index: u32,
    /// mihomo's own spelling of the rule type, such as `DomainSuffix` or `RuleSet`.
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub payload: String,
    pub proxy: String,
    /// Entry count for GEOIP/GEOSITE rules, `-1` for every other type.
    #[serde(default)]
    pub size: i64,
    #[serde(default)]
    pub extra: Option<RuleStats>,
}

/// Hit statistics mihomo keeps per rule.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleStats {
    #[serde(default)]
    pub disabled: bool,
    #[serde(default)]
    pub hit_count: u64,
    #[serde(default)]
    pub hit_at: String,
    #[serde(default)]
    pub miss_count: u64,
    #[serde(default)]
    pub miss_at: String,
}
