use serde::Deserialize;

use super::basic::null_as_empty;

/// Snapshot of `GET /connections`, also pushed by the `/connections` WebSocket.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Connections {
    #[serde(default)]
    pub download_total: u64,
    #[serde(default)]
    pub upload_total: u64,
    #[serde(default, deserialize_with = "null_as_empty")]
    pub connections: Vec<Connection>,
    #[serde(default)]
    pub memory: u64,
}

/// One tracked connection.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Connection {
    pub id: String,
    pub metadata: Metadata,
    #[serde(default)]
    pub upload: u64,
    #[serde(default)]
    pub download: u64,
    /// RFC 3339 start time.
    #[serde(default)]
    pub start: String,
    /// The proxy chain, innermost node first and the matched group last.
    #[serde(default)]
    pub chains: Vec<String>,
    #[serde(default)]
    pub rule: String,
    #[serde(default)]
    pub rule_payload: String,
}

impl Connection {
    /// The chain from the matched group out to the node the connection leaves by: `Proxy → hk-01`.
    pub fn chain_label(&self) -> String {
        self.chains
            .iter()
            .rev()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(" → ")
    }

    /// The rule that matched, with its payload where it has one: `DOMAIN-SUFFIX(example.com)`.
    pub fn rule_label(&self) -> String {
        match self.rule_payload.is_empty() {
            true => self.rule.clone(),
            false => format!("{}({})", self.rule, self.rule_payload),
        }
    }
}

/// Addressing and process details of a [`Connection`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Metadata {
    #[serde(default)]
    pub network: String,
    #[serde(default, rename = "type")]
    pub kind: String,
    #[serde(default, rename = "sourceIP")]
    pub source_ip: String,
    #[serde(default)]
    pub source_port: String,
    #[serde(default, rename = "destinationIP")]
    pub destination_ip: String,
    #[serde(default)]
    pub destination_port: String,
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub sniff_host: String,
    #[serde(default)]
    pub remote_destination: String,
    #[serde(default)]
    pub inbound_name: String,
    #[serde(default)]
    pub dns_mode: String,
    #[serde(default)]
    pub process: String,
    #[serde(default)]
    pub process_path: String,
}
