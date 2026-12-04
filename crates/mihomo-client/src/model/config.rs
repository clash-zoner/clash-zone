use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::{LogLevel, Mode};

/// The running configuration as reported by `GET /configs`.
///
/// Only the fields an app edits or shows are modelled; mihomo sends many more, which are ignored.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct Configs {
    #[serde(default)]
    pub port: u16,
    #[serde(default)]
    pub socks_port: u16,
    #[serde(default)]
    pub redir_port: u16,
    #[serde(default)]
    pub tproxy_port: u16,
    #[serde(default)]
    pub mixed_port: u16,
    #[serde(default)]
    pub allow_lan: bool,
    #[serde(default)]
    pub bind_address: String,
    pub mode: Mode,
    pub log_level: LogLevel,
    #[serde(default)]
    pub ipv6: bool,
    #[serde(default)]
    pub tun: Tun,
}

/// The `tun` section of [`Configs`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "kebab-case", default)]
pub struct Tun {
    pub enable: bool,
    pub device: String,
    pub stack: String,
    pub auto_route: bool,
    pub auto_detect_interface: bool,
    pub dns_hijack: Vec<String>,
}

/// A partial update for `PATCH /configs`; unset fields are left unchanged by mihomo.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct ConfigPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<Mode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub log_level: Option<LogLevel>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mixed_port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_lan: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ipv6: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tun: Option<TunPatch>,
}

/// A partial update of the `tun` section inside a [`ConfigPatch`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct TunPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enable: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stack: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_route: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_detect_interface: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dns_hijack: Option<Vec<String>>,
}

/// What `PUT /configs?force=true` should load.
///
/// A `Path` must lie inside the core's home directory or one of its `SAFE_PATHS`; mihomo answers
/// 400 otherwise. A `Payload` is applied in memory and is lost when the core restarts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ReloadSource {
    Path(PathBuf),
    Payload(String),
}
