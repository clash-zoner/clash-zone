use std::collections::BTreeMap;

use reqwest::Method;
use serde::Deserialize;

use crate::{
    Delay, DelayTest, Proxy, Result,
    client::{Client, Payload, Wait},
};

#[derive(Deserialize)]
struct ProxyMap {
    proxies: BTreeMap<String, Proxy>,
}

#[derive(Deserialize)]
struct GroupList {
    proxies: Vec<Proxy>,
}

impl Client {
    /// Every proxy and group, keyed by name. The `GLOBAL` group's `all` gives the config order.
    pub async fn proxies(&self) -> Result<BTreeMap<String, Proxy>> {
        self.get::<ProxyMap>(&["proxies"], &[], Wait::Quick)
            .await
            .map(|map| map.proxies)
    }

    pub async fn proxy(&self, name: &str) -> Result<Proxy> {
        self.get(&["proxies", name], &[], Wait::Quick).await
    }

    /// Only the policy groups, including the built-in `GLOBAL`. mihomo does not keep config order
    /// here; `GLOBAL`'s `all` lists the groups in config order.
    pub async fn groups(&self) -> Result<Vec<Proxy>> {
        self.get::<GroupList>(&["group"], &[], Wait::Quick)
            .await
            .map(|list| list.proxies)
    }

    /// Make `group` (a selector) use `member`.
    pub async fn select(&self, group: &str, member: &str) -> Result<()> {
        self.act(
            Method::PUT,
            &["proxies", group],
            Payload::Json(serde_json::json!({ "name": member })),
            Wait::Quick,
        )
        .await
    }

    /// Clear the manually fixed member of an automatic group (url-test, fallback).
    pub async fn unfix(&self, group: &str) -> Result<()> {
        self.act(
            Method::DELETE,
            &["proxies", group],
            Payload::Empty,
            Wait::Quick,
        )
        .await
    }

    pub async fn proxy_delay(&self, name: &str, test: &DelayTest) -> Result<Delay> {
        self.get(
            &["proxies", name, "delay"],
            &test.query(),
            Wait::Probe(test.timeout),
        )
        .await
    }

    /// Test every member of `group` at once; failed members are missing from the result.
    pub async fn group_delay(
        &self,
        group: &str,
        test: &DelayTest,
    ) -> Result<BTreeMap<String, u16>> {
        self.get(
            &["group", group, "delay"],
            &test.query(),
            Wait::Probe(test.timeout),
        )
        .await
    }
}
