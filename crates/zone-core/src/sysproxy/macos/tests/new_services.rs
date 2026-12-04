//! A network service enabled while the proxy is on, against the fake `networksetup`.

use super::*;

#[tokio::test]
async fn a_service_enabled_while_the_proxy_is_on_gets_its_own_settings_back() {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(dir.path());
    let networksetup = Networksetup::new(&office(), EmptyServer::Stored);
    let backend = MacosProxy::new(networksetup.clone());
    let proxy = |port| ManualProxy {
        port,
        bypass: vec!["localhost".to_owned()],
    };
    let ethernet = MacosServiceSnapshot {
        service: "Ethernet".to_owned(),
        web: on("proxy.home", 8080),
        secure_web: off("proxy.home", 8443),
        socks: off("", 0),
        bypass: vec!["*.home".to_owned()],
    };

    enable_system_proxy(&paths, &backend, &proxy(7890))
        .await
        .unwrap();
    // The user plugs in a cable; the proxy is pointed again, at another port.
    let added = Networksetup::new(
        &MacosSnapshot {
            services: vec![ethernet.clone()],
        },
        EmptyServer::Stored,
    );
    networksetup
        .proxies
        .lock()
        .unwrap()
        .extend(added.proxies.lock().unwrap().clone());
    networksetup
        .bypass
        .lock()
        .unwrap()
        .extend(added.bypass.lock().unwrap().clone());
    enable_system_proxy(&paths, &backend, &proxy(7891))
        .await
        .unwrap();
    // What a start after a crash here would put back.
    let saved: MacosSnapshot =
        serde_json::from_slice(&std::fs::read(paths.sysproxy_restore_file()).unwrap()).unwrap();
    let restoration = disable_system_proxy(&paths, &backend).await.unwrap();

    let mut office = office().services;
    office.push(ethernet);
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
