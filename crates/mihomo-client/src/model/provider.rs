use serde::Deserialize;

use super::{Proxy, basic::empty_as_none};

/// A proxy provider, as in `GET /providers/proxies`.
///
/// mihomo also lists every policy group here as a `Compatible` provider.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ProxyProvider {
    pub name: String,
    #[serde(rename = "vehicleType")]
    pub vehicle: Vehicle,
    #[serde(default, rename = "testUrl", deserialize_with = "empty_as_none")]
    pub test_url: Option<String>,
    #[serde(default, rename = "updatedAt")]
    pub updated_at: String,
    #[serde(default)]
    pub proxies: Vec<Proxy>,
    #[serde(default, rename = "subscriptionInfo")]
    pub subscription: Option<SubscriptionInfo>,
}

/// Where a provider's content comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
pub enum Vehicle {
    #[serde(rename = "HTTP")]
    Http,
    File,
    Inline,
    Compatible,
    #[serde(other)]
    Other,
}

/// Traffic and expiry reported by a subscription's `subscription-userinfo` header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct SubscriptionInfo {
    pub upload: u64,
    pub download: u64,
    pub total: u64,
    /// Unix seconds; 0 when the subscription does not expire.
    pub expire: i64,
}

/// A rule provider, as in `GET /providers/rules`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleProvider {
    pub name: String,
    #[serde(default)]
    pub behavior: String,
    #[serde(default)]
    pub format: String,
    #[serde(default)]
    pub rule_count: u64,
    #[serde(rename = "vehicleType")]
    pub vehicle: Vehicle,
    #[serde(default)]
    pub updated_at: String,
}
