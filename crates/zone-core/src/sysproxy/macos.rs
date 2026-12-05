//! macOS's system proxy, driven through `networksetup`, one network service at a time.
//!
//! Only enabled services are touched. For each, the web (HTTP), secure web (HTTPS) and SOCKS
//! firewall proxies are read and written with `-get…`, `-set…` and `-set…state`, and the bypass
//! list with `-getproxybypassdomains` and `-setproxybypassdomains`. Only services in the saved
//! snapshot are pointed at the core, so one enabled after the snapshot was read keeps its own
//! settings while the proxy is on; it is read and saved with the rest, and then pointed at the
//! core too, the next time the proxy is.
//!
//! Assumptions, written from `networksetup`'s documented output and checked against fakes only
//! (this crate's tests run on Linux):
//!
//! - `-listallnetworkservices` prints a notice line starting with "An asterisk", then one service
//!   per line; a leading `*` marks a disabled service.
//! - `-getwebproxy` and its siblings print `Enabled: Yes|No`, `Server: <host>` and `Port: <n>`.
//! - `-getproxybypassdomains` prints one domain per line, or a sentence starting "There aren't
//!   any" when the list is empty; `-setproxybypassdomains <service> Empty` clears it.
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
        let services = self
            .services()
            .await?
            .into_iter()
            .filter(|service| saved.iter().any(|known| known.service == *service));
        for service in services {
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
    use std::{
        collections::BTreeMap,
        sync::{Arc, Mutex},
    };

    use super::super::{
        Restoration, disable_system_proxy, enable_system_proxy, runner::fake::FakeRunner,
    };
    use crate::{ProxyAddress, paths::AppPaths};

    use super::*;

    mod new_services;
    mod properties;

    /// What the fake `networksetup` does with an empty server, which its manual does not cover.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum EmptyServer {
        Stored,
        Refused,
    }

    /// A `networksetup` that keeps its settings as its manual describes them: `-set…proxy` stores
    /// the server and port and turns the proxy on, `-set…proxystate` turns it on or off, and
    /// `-setproxybypassdomains … Empty` clears the bypass list. A disabled service is listed too.
    #[derive(Debug, Clone)]
    struct Networksetup {
        proxies: Arc<Mutex<BTreeMap<(String, String), MacosProxyEntry>>>,
        bypass: Arc<Mutex<BTreeMap<String, Vec<String>>>>,
        empty_server: EmptyServer,
    }

    impl Networksetup {
        fn new(state: &MacosSnapshot, empty_server: EmptyServer) -> Self {
            let proxies = state.services.iter().flat_map(|service| {
                [
                    (Protocol::Web, &service.web),
                    (Protocol::SecureWeb, &service.secure_web),
                    (Protocol::Socks, &service.socks),
                ]
                .map(|(protocol, entry)| {
                    let key = (service.service.clone(), protocol.option().to_owned());
                    (key, entry.clone())
                })
            });
            let bypass = state
                .services
                .iter()
                .map(|service| (service.service.clone(), service.bypass.clone()));
            Self {
                proxies: Arc::new(Mutex::new(proxies.collect())),
                bypass: Arc::new(Mutex::new(bypass.collect())),
                empty_server,
            }
        }
    }

    impl CommandRunner for Networksetup {
        async fn run(&self, command: &Command) -> Result<String, SysProxyError> {
            let failed = |stderr: &str| SysProxyError::CommandFailed {
                command: command.to_string(),
                status: "exit status: 4".to_owned(),
                stderr: stderr.to_owned(),
            };
            let mut proxies = self.proxies.lock().unwrap();
            let mut bypass = self.bypass.lock().unwrap();
            let args: Vec<&str> = command.args.iter().map(String::as_str).collect();
            let key = |verb: &str, service: &str| {
                let option = verb.trim_start_matches("-get").trim_start_matches("-set");
                (
                    service.to_owned(),
                    option.trim_end_matches("state").to_owned(),
                )
            };
            match args.as_slice() {
                ["-listallnetworkservices"] => {
                    let services: Vec<_> = bypass.keys().map(String::as_str).collect();
                    Ok(format!(
                        "An asterisk (*) denotes that a network service is disabled.\n{}\n\
                         *Thunderbolt Bridge\n",
                        services.join("\n")
                    ))
                }
                ["-getproxybypassdomains", service] => match bypass.get(*service) {
                    Some(domains) if !domains.is_empty() => Ok(format!("{}\n", domains.join("\n"))),
                    Some(_) | None => Ok(format!(
                        "There aren't any bypass domains set on {service}.\n"
                    )),
                },
                ["-setproxybypassdomains", service, "Empty"] => {
                    bypass.insert((*service).to_owned(), Vec::new());
                    Ok(String::new())
                }
                ["-setproxybypassdomains", service, domains @ ..] => {
                    let domains = domains.iter().map(|domain| (*domain).to_owned()).collect();
                    bypass.insert((*service).to_owned(), domains);
                    Ok(String::new())
                }
                [get, service] => proxies
                    .get(&key(get, service))
                    .map(|entry| {
                        let enabled = match entry.enabled {
                            true => "Yes",
                            false => "No",
                        };
                        format!(
                            "Enabled: {enabled}\nServer: {}\nPort: {}\n\
                             Authenticated Proxy Enabled: 0\n",
                            entry.host, entry.port
                        )
                    })
                    .ok_or_else(|| failed("unknown proxy")),
                [set, service, state] => {
                    let entry = proxies
                        .get_mut(&key(set, service))
                        .ok_or_else(|| failed("unknown proxy"))?;
                    entry.enabled = *state == "on";
                    Ok(String::new())
                }
                [set, service, host, port] => match (*host, self.empty_server) {
                    ("", EmptyServer::Refused) => {
                        Err(failed("** Error: The parameters were not valid."))
                    }
                    (host, EmptyServer::Stored | EmptyServer::Refused) => {
                        let entry = MacosProxyEntry {
                            enabled: true,
                            host: host.to_owned(),
                            port: port.parse().map_err(|_| failed("bad port"))?,
                        };
                        proxies.insert(key(set, service), entry);
                        Ok(String::new())
                    }
                },
                _ => Err(failed("unknown command")),
            }
        }
    }

    fn run<'a>(args: impl IntoIterator<Item = &'a str>) -> Command {
        networksetup(args)
    }

    /// A proxy turned on, at `host:port`.
    fn on(host: &str, port: u16) -> MacosProxyEntry {
        MacosProxyEntry {
            enabled: true,
            host: host.to_owned(),
            port,
        }
    }

    /// A proxy turned off, keeping `host:port`; `("", 0)` when it was never set.
    fn off(host: &str, port: u16) -> MacosProxyEntry {
        MacosProxyEntry {
            enabled: false,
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
            web: off("", 0),
            secure_web: on("proxy.corp", 3128),
            socks: off("", 0),
            bypass: vec!["*.local".to_owned(), "169.254/16".to_owned()],
        };
        let usb = MacosServiceSnapshot {
            service: "USB LAN".to_owned(),
            web: off("", 0),
            secure_web: off("", 0),
            socks: off("", 0),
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
            address: ProxyAddress::loopback(7890),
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
                    run(["-setwebproxy", "Wi-Fi", "", "0"]),
                    run(["-setwebproxystate", "Wi-Fi", "off"]),
                    run(["-setsecurewebproxy", "Wi-Fi", "proxy.corp", "3128"]),
                    run(["-setsecurewebproxystate", "Wi-Fi", "on"]),
                    run(["-setsocksfirewallproxy", "Wi-Fi", "", "0"]),
                    run(["-setsocksfirewallproxystate", "Wi-Fi", "off"]),
                    run(["-setproxybypassdomains", "Wi-Fi", "*.local", "169.254/16"]),
                    run(["-setwebproxy", "USB LAN", "", "0"]),
                    run(["-setwebproxystate", "USB LAN", "off"]),
                    run(["-setsecurewebproxy", "USB LAN", "", "0"]),
                    run(["-setsecurewebproxystate", "USB LAN", "off"]),
                    run(["-setsocksfirewallproxy", "USB LAN", "", "0"]),
                    run(["-setsocksfirewallproxystate", "USB LAN", "off"]),
                    run(["-setproxybypassdomains", "USB LAN", "Empty"]),
                ]
            )
        );
    }

    /// `networksetup` takes the server as a bare host, so an IPv6 address has no brackets.
    #[tokio::test]
    async fn an_ipv6_host_is_passed_without_brackets() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::at(dir.path());
        let runner = desktop();
        let backend = MacosProxy::new(runner.clone());
        let proxy = ManualProxy {
            address: ProxyAddress::new("fd00::1", 7890),
            bypass: vec![],
        };

        enable_system_proxy(&paths, &backend, &proxy).await.unwrap();

        assert_eq!(
            runner
                .take_calls()
                .into_iter()
                .filter(|command| command
                    .args
                    .first()
                    .is_some_and(|arg| arg == "-setwebproxy"))
                .collect::<Vec<_>>(),
            vec![
                run(["-setwebproxy", "Wi-Fi", "fd00::1", "7890"]),
                run(["-setwebproxy", "USB LAN", "fd00::1", "7890"]),
            ]
        );
    }

    /// Wi-Fi with a corporate HTTPS proxy and a bypass list, and a USB LAN that never had a proxy.
    fn office() -> MacosSnapshot {
        let never_set = || off("", 0);
        MacosSnapshot {
            services: vec![
                MacosServiceSnapshot {
                    service: "USB LAN".to_owned(),
                    web: never_set(),
                    secure_web: never_set(),
                    socks: never_set(),
                    bypass: vec![],
                },
                MacosServiceSnapshot {
                    service: "Wi-Fi".to_owned(),
                    web: never_set(),
                    secure_web: on("proxy.corp", 3128),
                    socks: never_set(),
                    bypass: vec!["*.local".to_owned(), "169.254/16".to_owned()],
                },
            ],
        }
    }

    #[tokio::test]
    async fn an_enable_and_disable_cycle_leaves_every_proxy_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::at(dir.path());
        let backend = MacosProxy::new(Networksetup::new(&office(), EmptyServer::Stored));
        let proxy = ManualProxy {
            address: ProxyAddress::loopback(7890),
            bypass: vec!["localhost".to_owned()],
        };

        enable_system_proxy(&paths, &backend, &proxy).await.unwrap();
        let enabled = backend.snapshot().await.unwrap();
        disable_system_proxy(&paths, &backend).await.unwrap();

        let core = || on("127.0.0.1", 7890);
        let pointed_at_the_core = |service: &str| MacosServiceSnapshot {
            service: service.to_owned(),
            web: core(),
            secure_web: core(),
            socks: core(),
            bypass: vec!["localhost".to_owned()],
        };
        assert_eq!(
            (enabled, backend.snapshot().await.unwrap()),
            (
                MacosSnapshot {
                    services: vec![pointed_at_the_core("USB LAN"), pointed_at_the_core("Wi-Fi")]
                },
                office()
            )
        );
    }

    #[tokio::test]
    async fn a_refused_empty_server_still_turns_the_proxy_off_and_finishes_the_restore() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::at(dir.path());
        let backend = MacosProxy::new(Networksetup::new(&office(), EmptyServer::Refused));
        let proxy = ManualProxy {
            address: ProxyAddress::loopback(7890),
            bypass: vec![],
        };

        enable_system_proxy(&paths, &backend, &proxy).await.unwrap();
        let restoration = disable_system_proxy(&paths, &backend).await.unwrap();

        // The proxies that had no server keep the core's, unused.
        let left_over = || off("127.0.0.1", 7890);
        let mut office = office();
        let [usb, wifi] = &mut office.services[..] else {
            unreachable!("office() has two services");
        };
        (usb.web, usb.secure_web, usb.socks) = (left_over(), left_over(), left_over());
        (wifi.web, wifi.socks) = (left_over(), left_over());
        assert_eq!(
            (restoration, backend.snapshot().await.unwrap()),
            (Restoration::Restored, office)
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
