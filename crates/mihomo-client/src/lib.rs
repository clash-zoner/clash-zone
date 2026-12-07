//! A thin async client for mihomo's external controller.
//!
//! It speaks the REST API and the realtime WebSocket streams over a unix socket or HTTP(S), holds
//! no global state, and leaves process management and config files to its caller.

mod client;
mod endpoint;
mod error;
mod model;
mod rest;
mod stream;

pub use client::Client;
pub use endpoint::{Endpoint, Secret};
pub use error::{Error, Result};
pub use model::{
    ConfigPatch, Configs, Connection, Connections, Delay, DelayRecord, DelayTest, LogLevel,
    LogLine, Memory, Metadata, Mode, Proxy, ProxyKind, ProxyProvider, ReloadSource, Rule,
    RuleProvider, RuleStats, SubscriptionInfo, Traffic, Tun, TunPatch, UrlHistory, Vehicle,
    Version,
};
