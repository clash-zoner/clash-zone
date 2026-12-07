use std::{
    collections::{BTreeMap, BTreeSet},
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
    auto: Arc<Mutex<BTreeMap<String, MacosAutoProxy>>>,
    /// The proxies set up with a username and password, which `-set…proxy` without them clears.
    authenticated: Arc<Mutex<BTreeSet<(String, String)>>>,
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
        let auto = state.services.iter().map(|service| {
            let auto = service.auto.clone().unwrap_or_else(no_auto);
            (service.service.clone(), auto)
        });
        Self {
            proxies: Arc::new(Mutex::new(proxies.collect())),
            bypass: Arc::new(Mutex::new(bypass.collect())),
            auto: Arc::new(Mutex::new(auto.collect())),
            authenticated: Arc::default(),
            empty_server,
        }
    }

    /// Gives `service`'s `protocol` proxy a username and password, as the System Settings do.
    fn authenticate(&self, service: &str, protocol: Protocol) {
        let key = (service.to_owned(), protocol.option().to_owned());
        self.authenticated.lock().unwrap().insert(key);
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
        let mut auto = self.auto.lock().unwrap();
        let mut authenticated = self.authenticated.lock().unwrap();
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
            ["-getautoproxyurl", service] => auto
                .get(*service)
                .map(|auto| {
                    let url = match auto.url.as_str() {
                        "" => "(null)",
                        url => url,
                    };
                    let enabled = match auto.url_enabled {
                        true => "Yes",
                        false => "No",
                    };
                    format!("URL: {url}\nEnabled: {enabled}\n")
                })
                .ok_or_else(|| failed("unknown service")),
            ["-getproxyautodiscovery", service] => auto
                .get(*service)
                .map(|auto| match auto.discovery {
                    true => "Auto Proxy Discovery: On\n".to_owned(),
                    false => "Auto Proxy Discovery: Off\n".to_owned(),
                })
                .ok_or_else(|| failed("unknown service")),
            ["-setautoproxyurl", service, url] => {
                let auto = auto
                    .get_mut(*service)
                    .ok_or_else(|| failed("unknown service"))?;
                (auto.url, auto.url_enabled) = ((*url).to_owned(), true);
                Ok(String::new())
            }
            ["-setautoproxystate", service, state] => {
                let auto = auto
                    .get_mut(*service)
                    .ok_or_else(|| failed("unknown service"))?;
                auto.url_enabled = *state == "on";
                Ok(String::new())
            }
            ["-setproxyautodiscovery", service, state] => {
                let auto = auto
                    .get_mut(*service)
                    .ok_or_else(|| failed("unknown service"))?;
                auto.discovery = *state == "on";
                Ok(String::new())
            }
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
                    let authenticated = u8::from(authenticated.contains(&key(get, service)));
                    format!(
                        "Enabled: {enabled}\nServer: {}\nPort: {}\n\
                         Authenticated Proxy Enabled: {authenticated}\n",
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
                    authenticated.remove(&key(set, service));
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

/// No automatic proxy: no PAC URL ever set, and no discovery.
fn no_auto() -> MacosAutoProxy {
    MacosAutoProxy {
        url: String::new(),
        url_enabled: false,
        discovery: false,
    }
}

/// A corporate PAC file in use, and discovery on.
fn corp_auto() -> MacosAutoProxy {
    MacosAutoProxy {
        url: "http://wpad.corp/proxy.pac".to_owned(),
        url_enabled: true,
        discovery: true,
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
        (
            run(["-getautoproxyurl", "Wi-Fi"]),
            "URL: http://wpad.corp/proxy.pac\nEnabled: Yes\n",
        ),
        (
            run(["-getproxyautodiscovery", "Wi-Fi"]),
            "Auto Proxy Discovery: On\n",
        ),
        (run(["-getwebproxy", "USB LAN"]), NEVER_SET),
        (run(["-getsecurewebproxy", "USB LAN"]), NEVER_SET),
        (run(["-getsocksfirewallproxy", "USB LAN"]), NEVER_SET),
        (
            run(["-getproxybypassdomains", "USB LAN"]),
            "There aren't any bypass domains set on USB LAN.\n",
        ),
        (
            run(["-getautoproxyurl", "USB LAN"]),
            "URL: (null)\nEnabled: No\n",
        ),
        (
            run(["-getproxyautodiscovery", "USB LAN"]),
            "Auto Proxy Discovery: Off\n",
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
        auto: Some(corp_auto()),
    };
    let usb = MacosServiceSnapshot {
        service: "USB LAN".to_owned(),
        web: off("", 0),
        secure_web: off("", 0),
        socks: off("", 0),
        bypass: vec![],
        auto: Some(no_auto()),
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
        expected_enable.push(run(["-setautoproxystate", service, "off"]));
        expected_enable.push(run(["-setproxyautodiscovery", service, "off"]));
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
                run(["-setautoproxyurl", "Wi-Fi", "http://wpad.corp/proxy.pac"]),
                run(["-setautoproxystate", "Wi-Fi", "on"]),
                run(["-setproxyautodiscovery", "Wi-Fi", "on"]),
                run(["-setwebproxy", "USB LAN", "", "0"]),
                run(["-setwebproxystate", "USB LAN", "off"]),
                run(["-setsecurewebproxy", "USB LAN", "", "0"]),
                run(["-setsecurewebproxystate", "USB LAN", "off"]),
                run(["-setsocksfirewallproxy", "USB LAN", "", "0"]),
                run(["-setsocksfirewallproxystate", "USB LAN", "off"]),
                run(["-setproxybypassdomains", "USB LAN", "Empty"]),
                run(["-setautoproxystate", "USB LAN", "off"]),
                run(["-setproxyautodiscovery", "USB LAN", "off"]),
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
                auto: Some(no_auto()),
            },
            MacosServiceSnapshot {
                service: "Wi-Fi".to_owned(),
                web: never_set(),
                secure_web: on("proxy.corp", 3128),
                socks: never_set(),
                bypass: vec!["*.local".to_owned(), "169.254/16".to_owned()],
                auto: Some(corp_auto()),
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
    // The automatic proxy is off, its URL kept for the restore.
    let pointed_at_the_core = |saved: MacosServiceSnapshot| MacosServiceSnapshot {
        web: core(),
        secure_web: core(),
        socks: core(),
        bypass: vec!["localhost".to_owned()],
        auto: saved.auto.clone().map(|auto| MacosAutoProxy {
            url_enabled: false,
            discovery: false,
            ..auto
        }),
        ..saved
    };
    assert_eq!(
        (enabled, backend.snapshot().await.unwrap()),
        (
            MacosSnapshot {
                services: office()
                    .services
                    .into_iter()
                    .map(pointed_at_the_core)
                    .collect()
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

/// A snapshot an earlier build saved, before the automatic proxy was read, still loads after a
/// crash, and its restore leaves the automatic proxy as it finds it.
#[tokio::test]
async fn a_snapshot_saved_without_the_automatic_proxy_restores_the_rest() {
    let mut earlier = serde_json::to_value(office()).unwrap();
    earlier["services"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .for_each(|service| {
            service.as_object_mut().unwrap().remove("auto");
        });
    // The app was on when it crashed, or is re-pointed after an upgrade: the file is there.
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(dir.path());
    std::fs::write(paths.sysproxy_restore_file(), earlier.to_string()).unwrap();
    let earlier: MacosSnapshot = serde_json::from_value(earlier).unwrap();
    let backend = MacosProxy::new(Networksetup::new(&office(), EmptyServer::Stored));
    let proxy = ManualProxy {
        address: ProxyAddress::loopback(7890),
        bypass: vec![],
    };
    enable_system_proxy(&paths, &backend, &proxy).await.unwrap();
    let while_on = backend.snapshot().await.unwrap();
    let restoration = disable_system_proxy(&paths, &backend).await.unwrap();
    let auto = |snapshot: &MacosSnapshot| {
        snapshot
            .services
            .iter()
            .map(|service| service.auto.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        (
            auto(&earlier),
            auto(&while_on),
            restoration,
            backend.snapshot().await.unwrap()
        ),
        (
            vec![None, None],
            auto(&office()),
            Restoration::Restored,
            office()
        )
    );
}

/// A proxy set up with a username and password cannot be put back: `networksetup` shows only that
/// it has them. Enabling refuses before anything is saved or changed, and the proxy keeps them.
#[tokio::test]
async fn an_authenticated_proxy_is_refused_and_left_as_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(dir.path());
    let networksetup = Networksetup::new(&office(), EmptyServer::Stored);
    networksetup.authenticate("Wi-Fi", Protocol::SecureWeb);
    let backend = MacosProxy::new(networksetup.clone());
    let proxy = ManualProxy {
        address: ProxyAddress::loopback(7890),
        bypass: vec![],
    };

    let enabled = enable_system_proxy(&paths, &backend, &proxy)
        .await
        .map_err(|error| error.to_string());
    if enabled.is_ok() {
        disable_system_proxy(&paths, &backend).await.unwrap();
    }
    let secure_web = networksetup
        .run(&run(["-getsecurewebproxy", "Wi-Fi"]))
        .await
        .unwrap();

    assert_eq!(
        (enabled, paths.sysproxy_restore_file().exists(), secure_web),
        (
            Err(
                "the secure web proxy of network service Wi-Fi has a username and password, \
                 which the app could not put back"
                    .to_owned()
            ),
            false,
            "Enabled: Yes\nServer: proxy.corp\nPort: 3128\nAuthenticated Proxy Enabled: 1\n"
                .to_owned()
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
