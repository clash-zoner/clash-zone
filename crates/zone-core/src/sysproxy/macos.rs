//! macOS's system proxy, driven through `networksetup`, one network service at a time.
//!
//! Only enabled services are touched. For each, the web (HTTP), secure web (HTTPS) and SOCKS
//! firewall proxies are read and written with `-get…`, `-set…` and `-set…state`, and the bypass
//! list with `-getproxybypassdomains` and `-setproxybypassdomains`.
//!
//! Assumptions, written from `networksetup`'s documented output and checked against fakes only
//! (this crate's tests run on Linux):
//!
//! - `-listallnetworkservices` prints a notice line starting with "An asterisk", then one service
//!   per line; a leading `*` marks a disabled service.
//! - `-getwebproxy` and its siblings print `Enabled: Yes|No`, `Server: <host>` and `Port: <n>`.
//! - `-getproxybypassdomains` prints one domain per line, or a sentence starting "There aren't
//!   any" when the list is empty; `-setproxybypassdomains <service> Empty` clears it.
//! - Setting a proxy needs the user to be allowed to change network settings, which is the case
//!   for administrators; the backend does not ask for elevation.
//!
//! This backend compiles on every platform because it only runs a program; it is selected by
//! detection, never by conditional compilation.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::{
    Command, CommandRunner, ManualProxy, PROXY_HOST, SnapshotSaved, SysProxyError, SystemProxy,
};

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
        let fields: HashMap<&str, &str> = output
            .lines()
            .filter_map(|line| line.split_once(':'))
            .map(|(key, value)| (key.trim(), value.trim()))
            .collect();
        let unparsable = || SysProxyError::Parse {
            command: command.to_string(),
            output: output.clone(),
        };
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

    /// Writes one proxy and its on/off state; a never-configured proxy only gets its state.
    async fn write_entry(
        &self,
        service: &str,
        protocol: Protocol,
        entry: &MacosProxyEntry,
    ) -> Result<(), SysProxyError> {
        let option = protocol.option();
        match entry.host.as_str() {
            "" => {}
            host => {
                let port = entry.port.to_string();
                let set = networksetup([format!("-set{option}").as_str(), service, host, &port]);
                self.runner.run(&set).await?;
            }
        }
        let state = match entry.enabled {
            true => "on",
            false => "off",
        };
        let command = networksetup([format!("-set{option}state").as_str(), service, state]);
        self.runner.run(&command).await.map(drop)
    }
}

impl<R: CommandRunner> SystemProxy for MacosProxy<R> {
    type Snapshot = MacosSnapshot;

    #[tracing::instrument(skip_all)]
    async fn snapshot(&self) -> Result<MacosSnapshot, SysProxyError> {
        let mut services = Vec::new();
        for service in self.services().await? {
            let bypass = self
                .runner
                .run(&networksetup(["-getproxybypassdomains", &service]))
                .await?
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty() && !line.starts_with("There aren't any"))
                .map(str::to_owned)
                .collect();
            services.push(MacosServiceSnapshot {
                web: self.entry(&service, Protocol::Web).await?,
                secure_web: self.entry(&service, Protocol::SecureWeb).await?,
                socks: self.entry(&service, Protocol::Socks).await?,
                bypass,
                service,
            });
        }
        Ok(MacosSnapshot { services })
    }

    #[tracing::instrument(skip_all)]
    async fn apply(&self, proxy: &ManualProxy, _saved: SnapshotSaved) -> Result<(), SysProxyError> {
        let entry = MacosProxyEntry {
            enabled: true,
            host: PROXY_HOST.to_owned(),
            port: proxy.port,
        };
        for service in self.services().await? {
            for protocol in Protocol::ALL {
                self.write_entry(&service, protocol, &entry).await?;
            }
            self.runner
                .run(&set_bypass(&service, &proxy.bypass))
                .await?;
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
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::{disable_system_proxy, enable_system_proxy, runner::fake::FakeRunner};
    use crate::paths::AppPaths;

    use super::*;

    fn run<'a>(args: impl IntoIterator<Item = &'a str>) -> Command {
        networksetup(args)
    }

    fn entry(enabled: bool, host: &str, port: u16) -> MacosProxyEntry {
        MacosProxyEntry {
            enabled,
            host: host.to_owned(),
            port,
        }
    }

    const NEVER_SET: &str = "Enabled: No\nServer: \nPort: 0\nAuthenticated Proxy Enabled: 0\n";
    const CORP_HTTPS: &str =
        "Enabled: Yes\nServer: proxy.corp\nPort: 3128\nAuthenticated Proxy Enabled: 0\n";

    fn desktop() -> FakeRunner {
        FakeRunner::new([
            (
                run(["-listallnetworkservices"]),
                "An asterisk (*) denotes that a network service is disabled.\nWi-Fi\n*Thunderbolt Bridge\nUSB LAN\n",
            ),
            (run(["-getwebproxy", "Wi-Fi"]), NEVER_SET),
            (run(["-getsecurewebproxy", "Wi-Fi"]), CORP_HTTPS),
            (run(["-getsocksfirewallproxy", "Wi-Fi"]), NEVER_SET),
            (
                run(["-getproxybypassdomains", "Wi-Fi"]),
                "*.local\n169.254/16\n",
            ),
            (run(["-getwebproxy", "USB LAN"]), NEVER_SET),
            (run(["-getsecurewebproxy", "USB LAN"]), NEVER_SET),
            (run(["-getsocksfirewallproxy", "USB LAN"]), NEVER_SET),
            (
                run(["-getproxybypassdomains", "USB LAN"]),
                "There aren't any bypass domains set on USB LAN.\n",
            ),
        ])
    }

    #[tokio::test]
    async fn snapshot_reads_enabled_services_only() {
        let backend = MacosProxy::new(desktop());
        let wifi = MacosServiceSnapshot {
            service: "Wi-Fi".to_owned(),
            web: entry(false, "", 0),
            secure_web: entry(true, "proxy.corp", 3128),
            socks: entry(false, "", 0),
            bypass: vec!["*.local".to_owned(), "169.254/16".to_owned()],
        };
        let usb = MacosServiceSnapshot {
            service: "USB LAN".to_owned(),
            web: entry(false, "", 0),
            secure_web: entry(false, "", 0),
            socks: entry(false, "", 0),
            bypass: vec![],
        };
        assert_eq!(
            backend.snapshot().await.unwrap(),
            MacosSnapshot {
                services: vec![wifi, usb]
            }
        );
    }

    #[tokio::test]
    async fn enable_points_every_proxy_at_the_core_and_disable_puts_the_snapshot_back() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::at(dir.path());
        let runner = desktop();
        let backend = MacosProxy::new(runner.clone());
        let proxy = ManualProxy {
            port: 7890,
            bypass: vec!["localhost".to_owned(), "127.0.0.0/8".to_owned()],
        };

        enable_system_proxy(&paths, &backend, &proxy).await.unwrap();
        let writes_on_enable: Vec<_> = runner
            .take_calls()
            .into_iter()
            .filter(|command| {
                command
                    .args
                    .first()
                    .is_some_and(|arg| arg.starts_with("-set"))
            })
            .collect();
        disable_system_proxy(&paths, &backend).await.unwrap();
        let on_disable = runner.take_calls();

        let mut expected_enable = Vec::new();
        for service in ["Wi-Fi", "USB LAN"] {
            for option in ["webproxy", "securewebproxy", "socksfirewallproxy"] {
                expected_enable.push(run([
                    format!("-set{option}").as_str(),
                    service,
                    "127.0.0.1",
                    "7890",
                ]));
                expected_enable.push(run([format!("-set{option}state").as_str(), service, "on"]));
            }
            expected_enable.push(run([
                "-setproxybypassdomains",
                service,
                "localhost",
                "127.0.0.0/8",
            ]));
        }
        assert_eq!(
            (writes_on_enable, on_disable),
            (
                expected_enable,
                vec![
                    run(["-setwebproxystate", "Wi-Fi", "off"]),
                    run(["-setsecurewebproxy", "Wi-Fi", "proxy.corp", "3128"]),
                    run(["-setsecurewebproxystate", "Wi-Fi", "on"]),
                    run(["-setsocksfirewallproxystate", "Wi-Fi", "off"]),
                    run(["-setproxybypassdomains", "Wi-Fi", "*.local", "169.254/16"]),
                    run(["-setwebproxystate", "USB LAN", "off"]),
                    run(["-setsecurewebproxystate", "USB LAN", "off"]),
                    run(["-setsocksfirewallproxystate", "USB LAN", "off"]),
                    run(["-setproxybypassdomains", "USB LAN", "Empty"]),
                ]
            )
        );
    }

    #[tokio::test]
    async fn unreadable_proxy_output_is_a_parse_error() {
        let runner = FakeRunner::new([
            (run(["-listallnetworkservices"]), "Wi-Fi\n"),
            (run(["-getwebproxy", "Wi-Fi"]), "unexpected\n"),
        ]);
        let error = MacosProxy::new(runner).snapshot().await.unwrap_err();
        assert_eq!(
            error.to_string(),
            "cannot understand the output of `networksetup -getwebproxy Wi-Fi`: \"unexpected\\n\""
        );
    }
}
