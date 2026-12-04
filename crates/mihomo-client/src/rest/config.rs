use reqwest::Method;

use crate::{
    ConfigPatch, Configs, ReloadSource, Result, Version,
    client::{Client, Payload, Wait},
};

impl Client {
    pub async fn version(&self) -> Result<Version> {
        self.get(&["version"], &[], Wait::Quick).await
    }

    pub async fn configs(&self) -> Result<Configs> {
        self.get(&["configs"], &[], Wait::Quick).await
    }

    /// Change individual settings of the running config, such as the mode or TUN.
    pub async fn patch_configs(&self, patch: &ConfigPatch) -> Result<()> {
        self.act(
            Method::PATCH,
            &["configs"],
            Payload::Json(serde_json::to_value(patch)?),
            Wait::Quick,
        )
        .await
    }

    /// Replace the running config (`PUT /configs?force=true`).
    pub async fn reload_config(&self, source: &ReloadSource) -> Result<()> {
        self.call(
            Method::PUT,
            &["configs"],
            &[("force", "true".to_owned())],
            Payload::Json(serde_json::to_value(source)?),
            Wait::Slow,
        )
        .await
        .map(drop)
    }

    /// Start re-downloading the GEO databases from the config's `geox-url`s. mihomo answers at
    /// once and downloads in the background, so a failed download shows only in its log.
    pub async fn update_geo(&self) -> Result<()> {
        self.act(
            Method::POST,
            &["configs", "geo"],
            Payload::Json(serde_json::json!({})),
            Wait::Slow,
        )
        .await
    }

    /// Restart the core process in place; the controller goes away briefly.
    pub async fn restart(&self) -> Result<()> {
        self.act(
            Method::POST,
            &["restart"],
            Payload::Json(serde_json::json!({})),
            Wait::Quick,
        )
        .await
    }

    pub async fn flush_dns_cache(&self) -> Result<()> {
        self.act(
            Method::POST,
            &["cache", "dns", "flush"],
            Payload::Empty,
            Wait::Quick,
        )
        .await
    }

    pub async fn flush_fakeip_cache(&self) -> Result<()> {
        self.act(
            Method::POST,
            &["cache", "fakeip", "flush"],
            Payload::Empty,
            Wait::Quick,
        )
        .await
    }
}
