//! Typed views of mihomo's controller responses.
//!
//! Every struct tolerates fields it does not model, so newer mihomo releases keep deserializing.

mod basic;
mod config;
mod connection;
mod provider;
mod proxy;
mod realtime;
mod rule;

pub use basic::{LogLevel, Mode, Version};
pub use config::{ConfigPatch, Configs, ReloadSource, Tun, TunPatch};
pub use connection::{Connection, Connections, Metadata};
pub use provider::{ProxyProvider, RuleProvider, SubscriptionInfo, Vehicle};
pub use proxy::{Delay, DelayRecord, DelayTest, Proxy, ProxyKind, UrlHistory};
pub use realtime::{LogLine, Memory, Traffic};
pub use rule::{Rule, RuleStats};
