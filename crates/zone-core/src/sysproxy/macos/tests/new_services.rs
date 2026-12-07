//! A network service enabled while the proxy is on, against the fake `networksetup`.

use super::*;

impl Networksetup {
    /// Enables `service` with the settings it holds.
    fn enable(&self, service: &MacosServiceSnapshot) {
        let added = Self::new(
            &MacosSnapshot {
                services: vec![service.clone()],
            },
            self.empty_server,
        );
        self.proxies
            .lock()
            .unwrap()
            .extend(added.proxies.lock().unwrap().clone());
        self.bypass
            .lock()
            .unwrap()
            .extend(added.bypass.lock().unwrap().clone());
        self.auto
            .lock()
            .unwrap()
            .extend(added.auto.lock().unwrap().clone());
    }
}

/// An Ethernet service with a proxy of its own and a bypass list.
fn ethernet() -> MacosServiceSnapshot {
    MacosServiceSnapshot {
        service: "Ethernet".to_owned(),
        web: on("proxy.home", 8080),
        secure_web: off("proxy.home", 8443),
        socks: off("", 0),
        bypass: vec!["*.home".to_owned()],
        auto: Some(MacosAutoProxy {
            discovery: true,
            ..no_auto()
        }),
    }
}

fn proxy(port: u16) -> ManualProxy {
    ManualProxy {
        address: ProxyAddress::loopback(port),
        bypass: vec!["localhost".to_owned()],
    }
}

/// What a start after a crash would put back.
fn saved(paths: &AppPaths) -> MacosSnapshot {
    serde_json::from_slice(&std::fs::read(paths.sysproxy_restore_file()).unwrap()).unwrap()
}

#[tokio::test]
async fn a_service_enabled_while_the_proxy_is_on_gets_its_own_settings_back() {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(dir.path());
    let networksetup = Networksetup::new(&office(), EmptyServer::Stored);
    let backend = MacosProxy::new(networksetup.clone());

    enable_system_proxy(&paths, &backend, &proxy(7890))
        .await
        .unwrap();
    // The user plugs in a cable; the proxy is pointed again, at another port.
    networksetup.enable(&ethernet());
    enable_system_proxy(&paths, &backend, &proxy(7891))
        .await
        .unwrap();
    let saved = saved(&paths);
    let restoration = disable_system_proxy(&paths, &backend).await.unwrap();

    let mut office = office().services;
    office.push(ethernet());
    let mut every_service = office.clone();
    every_service.sort_by(|a, b| a.service.cmp(&b.service));
    assert_eq!(
        (saved, restoration, backend.snapshot().await.unwrap()),
        (
            MacosSnapshot { services: office },
            Restoration::Restored,
            MacosSnapshot {
                services: every_service
            }
        )
    );
}

/// The fake `networksetup`, where a service waiting in `next` is enabled right after the list of
/// network services is next printed: after the guard has read that list to save it, but before
/// anything is applied.
#[derive(Debug, Clone)]
struct EnabledAfterListing {
    networksetup: Networksetup,
    next: Arc<Mutex<Option<MacosServiceSnapshot>>>,
}

impl CommandRunner for EnabledAfterListing {
    async fn run(&self, command: &Command) -> Result<String, SysProxyError> {
        let output = self.networksetup.run(command).await?;
        let listed = *command == networksetup(["-listallnetworkservices"]);
        let next = self.next.lock().unwrap().take_if(|_| listed);
        next.iter()
            .for_each(|service| self.networksetup.enable(service));
        Ok(output)
    }
}

/// Which enable the service shows up during.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShowsUp {
    /// After the first enable has read the desktop to save it.
    WhileSaving,
    /// After the re-point has read the desktop to add to the saved state.
    WhileWidening,
}

#[tokio::test]
async fn a_service_enabled_between_saving_and_applying_keeps_its_settings() {
    let mut outcomes = Vec::new();
    for shows_up in [ShowsUp::WhileSaving, ShowsUp::WhileWidening] {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::at(dir.path());
        let runner = EnabledAfterListing {
            networksetup: Networksetup::new(&office(), EmptyServer::Stored),
            next: Arc::default(),
        };
        let backend = MacosProxy::new(runner.clone());
        for (port, during) in [(7890, ShowsUp::WhileSaving), (7891, ShowsUp::WhileWidening)] {
            *runner.next.lock().unwrap() = (during == shows_up).then_some(ethernet());
            enable_system_proxy(&paths, &backend, &proxy(port))
                .await
                .unwrap();
        }
        let saved = saved(&paths);
        disable_system_proxy(&paths, &backend).await.unwrap();
        outcomes.push((shows_up, saved, backend.snapshot().await.unwrap()));
    }

    // Shown up while saving, Ethernet is left alone by that enable and saved by the re-point;
    // shown up while widening, it is left alone until a later re-point saves it.
    let mut office_and_ethernet = office().services;
    office_and_ethernet.push(ethernet());
    let mut every_service = office_and_ethernet.clone();
    every_service.sort_by(|a, b| a.service.cmp(&b.service));
    let every_service = MacosSnapshot {
        services: every_service,
    };
    assert_eq!(
        outcomes,
        [
            (
                ShowsUp::WhileSaving,
                MacosSnapshot {
                    services: office_and_ethernet
                },
                every_service.clone()
            ),
            (ShowsUp::WhileWidening, office(), every_service),
        ]
    );
}

/// A service enabled while the proxy is on, whose proxy has a username and password: the re-point
/// refuses before it saves or sets anything, so the saved state and that proxy stay as they were.
#[tokio::test]
async fn a_service_enabled_with_an_authenticated_proxy_is_refused_when_re_pointing() {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(dir.path());
    let networksetup = Networksetup::new(&office(), EmptyServer::Stored);
    let backend = MacosProxy::new(networksetup.clone());

    enable_system_proxy(&paths, &backend, &proxy(7890))
        .await
        .unwrap();
    networksetup.enable(&ethernet());
    networksetup.authenticate("Ethernet", Protocol::Web);
    let re_pointed = enable_system_proxy(&paths, &backend, &proxy(7891))
        .await
        .map_err(|error| error.to_string());
    let web = networksetup
        .run(&run(["-getwebproxy", "Ethernet"]))
        .await
        .unwrap();

    assert_eq!(
        (re_pointed, saved(&paths), web),
        (
            Err(
                "the web proxy of network service Ethernet has a username and password, which \
                 the app could not put back"
                    .to_owned()
            ),
            office(),
            "Enabled: Yes\nServer: proxy.home\nPort: 8080\nAuthenticated Proxy Enabled: 1\n"
                .to_owned()
        )
    );
}
