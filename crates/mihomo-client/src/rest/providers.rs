use std::collections::BTreeMap;

use reqwest::Method;
use serde::Deserialize;

use crate::{
    Delay, DelayTest, ProxyProvider, Result, Rule, RuleProvider,
    client::{Client, Payload, Wait},
};

#[derive(Deserialize)]
struct ProviderMap<T> {
    providers: BTreeMap<String, T>,
}

#[derive(Deserialize)]
struct RuleList {
    rules: Vec<Rule>,
}

impl Client {
    /// Proxy providers keyed by name; policy groups appear as `Compatible` providers too.
    pub async fn proxy_providers(&self) -> Result<BTreeMap<String, ProxyProvider>> {
        self.get::<ProviderMap<ProxyProvider>>(&["providers", "proxies"], &[], Wait::Quick)
            .await
            .map(|map| map.providers)
    }

    /// Re-fetch a provider from its source.
    pub async fn update_proxy_provider(&self, name: &str) -> Result<()> {
        self.act(
            Method::PUT,
            &["providers", "proxies", name],
            Payload::Empty,
            Wait::Slow,
        )
        .await
    }

    /// Run the provider's own health check over all its proxies.
    pub async fn healthcheck_proxy_provider(&self, name: &str) -> Result<()> {
        self.act(
            Method::GET,
            &["providers", "proxies", name, "healthcheck"],
            Payload::Empty,
            Wait::Slow,
        )
        .await
    }

    /// Test one proxy of a provider.
    pub async fn provider_proxy_delay(
        &self,
        provider: &str,
        proxy: &str,
        test: &DelayTest,
    ) -> Result<Delay> {
        self.get(
            &["providers", "proxies", provider, proxy, "healthcheck"],
            &test.query(),
            Wait::Probe(test.timeout),
        )
        .await
    }

    pub async fn rule_providers(&self) -> Result<BTreeMap<String, RuleProvider>> {
        self.get::<ProviderMap<RuleProvider>>(&["providers", "rules"], &[], Wait::Quick)
            .await
            .map(|map| map.providers)
    }

    pub async fn update_rule_provider(&self, name: &str) -> Result<()> {
        self.act(
            Method::PUT,
            &["providers", "rules", name],
            Payload::Empty,
            Wait::Slow,
        )
        .await
    }

    /// The routing rules in match order.
    pub async fn rules(&self) -> Result<Vec<Rule>> {
        self.get::<RuleList>(&["rules"], &[], Wait::Quick)
            .await
            .map(|list| list.rules)
    }
}
