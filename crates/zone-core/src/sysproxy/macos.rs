//! macOS's system proxy, driven through `networksetup`, one network service at a time.
//!
//! Only enabled services are touched. For each, the web (HTTP), secure web (HTTPS) and SOCKS
//! firewall proxies are read and written with `-get…`, `-set…` and `-set…state`, and the bypass
//! list with `-getproxybypassdomains` and `-setproxybypassdomains`. The automatic proxy, a PAC URL
//! (`-getautoproxyurl`, `-setautoproxyurl`, `-setautoproxystate`) and auto proxy discovery
//! (`-getproxyautodiscovery`, `-setproxyautodiscovery`), is saved too and turned off while the
//! proxy is on: clients that honour it would otherwise take their proxy, or DIRECT, from it.
//! Only services in the saved snapshot are pointed at the core, so one enabled after the snapshot
//! was read keeps its own settings while the proxy is on; it is read and saved with the rest, and
//! then pointed at the core too, the next time the proxy is.
//!
//! Assumptions, written from `networksetup`'s documented output and checked against fakes only
//! (this crate's tests run on Linux):
//!
//! - `-listallnetworkservices` prints a notice line starting with "An asterisk", then one service
//!   per line; a leading `*` marks a disabled service.
//! - `-getwebproxy` and its siblings print `Enabled: Yes|No`, `Server: <host>` and `Port: <n>`.
//!   They also print `Authenticated Proxy Enabled: 1` for a proxy with a username and password,
//!   which are not shown and which `-set…proxy` without them clears: such a proxy is refused
//!   before anything changes. Without that line a proxy is taken to have none.
//! - `-getproxybypassdomains` prints one domain per line, or a sentence starting "There aren't
//!   any" when the list is empty; `-setproxybypassdomains <service> Empty` clears it.
//! - `-getautoproxyurl` prints `URL: <url>`, or `URL: (null)` when none was set, and
//!   `Enabled: Yes|No`; `-setautoproxyurl` turns it on, so a restore sets the URL before the state.
//! - `-getproxyautodiscovery` prints `Auto Proxy Discovery: On|Off`.
//! - `-setwebproxy` and its siblings turn the proxy on. The manual gives no way to clear a
//!   proxy's server: an empty server, which a never-configured proxy reads back as, is passed
//!   unconfirmed, and its refusal is tolerated.
//! - Setting a proxy needs the user to be allowed to change network settings, which is the case
//!   for administrators; the backend does not ask for elevation.
//!
//! This backend compiles on every platform because it only runs a program; it is selected by
//! detection, never by conditional compilation.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::{Command, CommandRunner, ManualProxy, SnapshotSaved, SysProxyError, SystemProxy};

/// The three proxies `networksetup` configures per service.
#[derive(Debug, Clone, Copy)]
enum Protocol {
    Web,
    SecureWeb,
    Socks,
}

impl Protocol {
    const ALL: [Self; 3] = [Self::Web, Self::SecureWeb, Self::Socks];

    /// The part of the `-get…`, `-set…` and `-set…state` options after the verb.
    const fn option(self) -> &'static str {
        match self {
            Self::Web => "webproxy",
            Self::SecureWeb => "securewebproxy",
            Self::Socks => "socksfirewallproxy",
        }
    }

    /// What the System Settings call it.
    const fn name(self) -> &'static str {
        match self {
            Self::Web => "web",
            Self::SecureWeb => "secure web",
            Self::Socks => "SOCKS",
        }
    }
}

/// One proxy of one network service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacosProxyEntry {
    pub enabled: bool,
    /// Empty when the proxy was never configured.
    pub host: String,
    pub port: u16,
}

/// One enabled network service's proxy settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacosServiceSnapshot {
    pub service: String,
    pub web: MacosProxyEntry,
    pub secure_web: MacosProxyEntry,
    pub socks: MacosProxyEntry,
    pub bypass: Vec<String>,
    /// The automatic proxy settings, which the app turns off while its own proxy is on; `None` in
    /// a snapshot an earlier build saved, which left them as they were, and so does this one.
    #[serde(default)]
    pub auto: Option<MacosAutoProxy>,
}

/// One network service's automatic proxy settings. Either one would have clients that honour it
/// take their proxy, or DIRECT, from somewhere other than the app's manual proxy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacosAutoProxy {
    /// The automatic proxy configuration (PAC) URL; empty when none was ever set.
    pub url: String,
    /// Whether the PAC URL is used.
    pub url_enabled: bool,
    /// Auto proxy discovery (WPAD).
    pub discovery: bool,
}

/// The proxy settings of every enabled network service, as they were before the app changed them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacosSnapshot {
    pub services: Vec<MacosServiceSnapshot>,
}

/// The macOS backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacosProxy<R> {
    runner: R,
}

fn networksetup<'a>(args: impl IntoIterator<Item = &'a str>) -> Command {
    Command::new("networksetup", args)
}

/// The `Key: value` lines of `networksetup`'s output, split at the first colon, so a URL value
/// keeps its own.
fn fields(output: &str) -> HashMap<&str, &str> {
    output
        .lines()
        .filter_map(|line| line.split_once(':'))
        .map(|(key, value)| (key.trim(), value.trim()))
        .collect()
}

/// `networksetup`'s word for a setting turned on or off.
const fn switch(on: bool) -> &'static str {
    match on {
        true => "on",
        false => "off",
    }
}

/// Sets a service's bypass list; `networksetup` clears it when given the word `Empty`.
fn set_bypass(service: &str, domains: &[String]) -> Command {
    let list = match domains {
        [] => vec!["Empty"],
        domains => domains.iter().map(String::as_str).collect(),
    };
    networksetup(["-setproxybypassdomains", service].into_iter().chain(list))
}

impl<R: CommandRunner> MacosProxy<R> {
    pub fn new(runner: R) -> Self {
        Self { runner }
    }

    /// The names of the enabled network services.
    async fn services(&self) -> Result<Vec<String>, SysProxyError> {
        let output = self
            .runner
            .run(&networksetup(["-listallnetworkservices"]))
            .await?;
        Ok(output
            .lines()
            .filter(|line| {
                !line.is_empty() && !line.starts_with("An asterisk") && !line.starts_with('*')
            })
            .map(str::to_owned)
            .collect())
    }

    async fn entry(
        &self,
        service: &str,
        protocol: Protocol,
    ) -> Result<MacosProxyEntry, SysProxyError> {
        let command = networksetup([format!("-get{}", protocol.option()).as_str(), service]);
        let output = self.runner.run(&command).await?;
        let fields = fields(&output);
        let unparsable = || SysProxyError::Parse {
            command: command.to_string(),
            output: output.clone(),
        };
        // Its username and password could not be put back: the password is in the keychain, and
        // `-set…proxy` without them clears them. Refused here, before anything is saved or set.
        if fields.get("Authenticated Proxy Enabled") == Some(&"1") {
            return Err(SysProxyError::AuthenticatedProxy {
                service: service.to_owned(),
                proxy: protocol.name(),
            });
        }
        Ok(MacosProxyEntry {
            enabled: match fields.get("Enabled").copied() {
                Some("Yes") => true,
                Some("No") => false,
                Some(_) | None => return Err(unparsable()),
            },
            host: fields.get("Server").ok_or_else(unparsable)?.to_string(),
            port: fields
                .get("Port")
                .and_then(|port| port.parse().ok())
                .ok_or_else(unparsable)?,
        })
    }

    /// The automatic proxy settings of one network service.
    async fn auto_proxy(&self, service: &str) -> Result<MacosAutoProxy, SysProxyError> {
        let url_command = networksetup(["-getautoproxyurl", service]);
        let url_output = self.runner.run(&url_command).await?;
        let discovery_command = networksetup(["-getproxyautodiscovery", service]);
        let discovery_output = self.runner.run(&discovery_command).await?;
        let (url_fields, discovery_fields) = (fields(&url_output), fields(&discovery_output));
        let unparsable = |command: &Command, output: &str| SysProxyError::Parse {
            command: command.to_string(),
            output: output.to_owned(),
        };
        Ok(MacosAutoProxy {
            url: match url_fields.get("URL").copied() {
                Some("(null)") => String::new(),
                Some(url) => url.to_owned(),
                None => return Err(unparsable(&url_command, &url_output)),
            },
            url_enabled: match url_fields.get("Enabled").copied() {
                Some("Yes") => true,
                Some("No") => false,
                Some(_) | None => return Err(unparsable(&url_command, &url_output)),
            },
            discovery: match discovery_fields.get("Auto Proxy Discovery").copied() {
                Some("On") => true,
                Some("Off") => false,
                Some(_) | None => return Err(unparsable(&discovery_command, &discovery_output)),
            },
        })
    }

    /// The proxy settings and bypass list of one network service.
    async fn service_snapshot(
        &self,
        service: String,
    ) -> Result<MacosServiceSnapshot, SysProxyError> {
        let bypass = self
            .runner
            .run(&networksetup(["-getproxybypassdomains", &service]))
            .await?
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with("There aren't any"))
            .map(str::to_owned)
            .collect();
        Ok(MacosServiceSnapshot {
            web: self.entry(&service, Protocol::Web).await?,
            secure_web: self.entry(&service, Protocol::SecureWeb).await?,
            socks: self.entry(&service, Protocol::Socks).await?,
            bypass,
            auto: Some(self.auto_proxy(&service).await?),
            service,
        })
    }

    /// Writes one proxy's server and port, then its on/off state: setting a server turns the proxy
    /// on.
    ///
    /// A never-configured proxy was saved with an empty server. `networksetup` documents no way to
    /// clear one, so restoring it passes the empty server and port as saved. If `networksetup`
    /// refuses them, the proxy is still turned off and the restore goes on: the core's server and
    /// port stay behind, unused, rather than every later restore failing at the same step.
    /// Writes a service's automatic proxy settings: the PAC URL unless it is empty, then whether
    /// it is used, since setting a URL turns it on, then discovery.
    async fn write_auto(&self, service: &str, auto: &MacosAutoProxy) -> Result<(), SysProxyError> {
        match auto.url.as_str() {
            "" => {}
            url => {
                self.runner
                    .run(&networksetup(["-setautoproxyurl", service, url]))
                    .await?;
            }
        }
        let state = switch(auto.url_enabled);
        self.runner
            .run(&networksetup(["-setautoproxystate", service, state]))
            .await?;
        let discovery = switch(auto.discovery);
        self.runner
            .run(&networksetup([
                "-setproxyautodiscovery",
                service,
                discovery,
            ]))
            .await
            .map(drop)
    }

    async fn write_entry(
        &self,
        service: &str,
        protocol: Protocol,
        entry: &MacosProxyEntry,
    ) -> Result<(), SysProxyError> {
        let option = protocol.option();
        let port = entry.port.to_string();
        let set = networksetup([
            format!("-set{option}").as_str(),
            service,
            &entry.host,
            &port,
        ]);
        match (entry.host.as_str(), self.runner.run(&set).await) {
            (_, Ok(_)) => {}
            ("", Err(error)) => {
                tracing::warn!(%error, "could not clear the proxy server; turning the proxy off");
            }
            (_, Err(error)) => return Err(error),
        }
        let command = networksetup([
            format!("-set{option}state").as_str(),
            service,
            switch(entry.enabled),
        ]);
        self.runner.run(&command).await.map(drop)
    }
}

impl<R: CommandRunner> SystemProxy for MacosProxy<R> {
    type Snapshot = MacosSnapshot;

    #[tracing::instrument(skip_all)]
    async fn snapshot(&self) -> Result<MacosSnapshot, SysProxyError> {
        let mut services = Vec::new();
        for service in self.services().await? {
            services.push(self.service_snapshot(service).await?);
        }
        Ok(MacosSnapshot { services })
    }

    /// Any enabled service `saved` lacks, such as one enabled after it was taken, is read and
    /// added for `apply` to proxy, while the saved ones keep the settings from before.
    #[tracing::instrument(skip_all)]
    async fn widen(&self, saved: &MacosSnapshot) -> Result<MacosSnapshot, SysProxyError> {
        let mut services = saved.services.clone();
        for service in self.services().await? {
            match saved.services.iter().any(|known| known.service == service) {
                true => {}
                false => services.push(self.service_snapshot(service).await?),
            }
        }
        Ok(MacosSnapshot { services })
    }

    /// Changes the enabled services that `saved` holds. One enabled since `saved` was read keeps
    /// its own settings, unsaved, until the next enable widens the snapshot and proxies it; one
    /// saved but disabled since is left alone, like every disabled service.
    #[tracing::instrument(skip_all)]
    async fn apply(
        &self,
        proxy: &ManualProxy,
        saved: SnapshotSaved<'_, MacosSnapshot>,
    ) -> Result<(), SysProxyError> {
        let entry = MacosProxyEntry {
            enabled: true,
            host: proxy.address.host().to_owned(),
            port: proxy.address.port(),
        };
        let saved = &saved.snapshot().services;
        let enabled = self.services().await?;
        let services = saved
            .iter()
            .filter(|known| enabled.contains(&known.service));
        // The automatic proxy is turned off and its URL left as it is, for the restore.
        let no_auto = MacosAutoProxy {
            url: String::new(),
            url_enabled: false,
            discovery: false,
        };
        for service in services {
            let name = service.service.as_str();
            for protocol in Protocol::ALL {
                self.write_entry(name, protocol, &entry).await?;
            }
            self.runner.run(&set_bypass(name, &proxy.bypass)).await?;
            // One saved by a build that did not read it has nothing to be put back to: it stays.
            if service.auto.is_some() {
                self.write_auto(name, &no_auto).await?;
            }
        }
        Ok(())
    }

    #[tracing::instrument(skip_all)]
    async fn restore(&self, snapshot: &MacosSnapshot) -> Result<(), SysProxyError> {
        for service in &snapshot.services {
            let name = service.service.as_str();
            self.write_entry(name, Protocol::Web, &service.web).await?;
            self.write_entry(name, Protocol::SecureWeb, &service.secure_web)
                .await?;
            self.write_entry(name, Protocol::Socks, &service.socks)
                .await?;
            self.runner.run(&set_bypass(name, &service.bypass)).await?;
            if let Some(auto) = &service.auto {
                self.write_auto(name, auto).await?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
