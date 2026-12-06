//! An enable and disable cycle over every kind of saved proxy, against the fake `networksetup`.

use super::*;

/// The three kinds a saved proxy can be: never configured, configured and off, and on.
fn kinds() -> [MacosProxyEntry; 3] {
    [off("", 0), off("proxy.corp", 3128), on("proxy.corp", 3128)]
}

/// The automatic proxy settings a service can have: none, a PAC file and discovery in use, and a
/// PAC URL set but not used.
fn autos() -> [MacosAutoProxy; 3] {
    let set_aside = MacosAutoProxy {
        url_enabled: false,
        discovery: false,
        ..corp_auto()
    };
    [no_auto(), corp_auto(), set_aside]
}

/// Every service the kinds make: each of its three proxies of any kind, with and without a
/// bypass list, with any automatic proxy settings. Services are written one by one, so one at a time covers them all.
fn services() -> Vec<MacosServiceSnapshot> {
    kinds()
        .into_iter()
        .flat_map(|web| {
            kinds().into_iter().flat_map(move |secure_web| {
                let web = web.clone();
                kinds().into_iter().flat_map(move |socks| {
                    let (web, secure_web) = (web.clone(), secure_web.clone());
                    [vec![], vec!["*.local".to_owned()]]
                        .into_iter()
                        .flat_map(move |bypass| {
                            let (web, secure_web, socks) =
                                (web.clone(), secure_web.clone(), socks.clone());
                            autos().map(move |auto| MacosServiceSnapshot {
                                service: "Wi-Fi".to_owned(),
                                web: web.clone(),
                                secure_web: secure_web.clone(),
                                socks: socks.clone(),
                                bypass: bypass.clone(),
                                auto: Some(auto),
                            })
                        })
                })
            })
        })
        .collect()
}

#[tokio::test]
async fn an_enable_and_disable_cycle_restores_every_kind_of_proxy() {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(dir.path());
    let proxy = ManualProxy {
        address: ProxyAddress::loopback(7890),
        bypass: vec!["localhost".to_owned()],
    };
    let services = services();
    let mut outcomes = Vec::new();
    let mut expected = Vec::new();
    for empty_server in [EmptyServer::Stored, EmptyServer::Refused] {
        for service in &services {
            let saved = MacosSnapshot {
                services: vec![service.clone()],
            };
            let backend = MacosProxy::new(Networksetup::new(&saved, empty_server));
            enable_system_proxy(&paths, &backend, &proxy).await.unwrap();
            let restoration = disable_system_proxy(&paths, &backend).await.unwrap();
            outcomes.push((empty_server, restoration, backend.snapshot().await.unwrap()));
            // A `networksetup` that refuses an empty server leaves the core's behind, turned off.
            let back = |saved: &MacosProxyEntry| match (empty_server, saved.host.as_str()) {
                (EmptyServer::Refused, "") => off(proxy.address.host(), proxy.address.port()),
                (EmptyServer::Stored, _) | (EmptyServer::Refused, _) => saved.clone(),
            };
            expected.push((
                empty_server,
                Restoration::Restored,
                MacosSnapshot {
                    services: vec![MacosServiceSnapshot {
                        web: back(&service.web),
                        secure_web: back(&service.secure_web),
                        socks: back(&service.socks),
                        ..service.clone()
                    }],
                },
            ));
        }
    }
    assert_eq!((services.len(), outcomes), (162, expected));
}
