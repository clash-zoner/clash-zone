//! Unlock checks through a chosen node, against a real mihomo (`MIHOMO_BIN`, set by the devshell);
//! skipped without it. It pins the mihomo behaviour the unlock listener relies on: a listener's
//! `proxy:` group takes all of its traffic whatever the mode and rules say, and selecting a member
//! of that group over the controller takes effect at once. Everything stays on `127.0.0.1`: the
//! nodes are a `direct` one and a SOCKS server on a port nobody listens on.
#![allow(clippy::unwrap_used)]

use std::{net::TcpListener, path::PathBuf, time::Duration};

use mihomo_client::Mode;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use zone_core::{
    AppPaths, CoreSettings, CoreSource, DesktopIntegration, Session, Settings, UNLOCK_GROUP,
    UnlockRoute,
};

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// A local server that answers every request with `200 OK`; returns its port.
async fn target() -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut request = [0_u8; 1024];
                let _ = stream.read(&mut request).await;
                let _ = stream
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .await;
            });
        }
    });
    port
}

/// The status a request to the target gets through the core's listener at `port`; mihomo
/// answers `502` when it rejects the request or cannot reach the target.
async fn status_through(port: u16, target: u16) -> u16 {
    reqwest::Client::builder()
        .proxy(reqwest::Proxy::all(format!("http://127.0.0.1:{port}")).unwrap())
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap()
        .get(format!("http://127.0.0.1:{target}/"))
        .send()
        .await
        .map_or(0, |response| response.status().as_u16())
}

#[tokio::test]
async fn a_chosen_node_takes_the_checks_whatever_the_mode_and_rules_say() {
    let Some(binary) = std::env::var_os("MIHOMO_BIN").map(PathBuf::from) else {
        eprintln!("MIHOMO_BIN is unset; skipping unlock route test");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(dir.path());
    Settings {
        core: CoreSettings {
            source: CoreSource::Managed {
                binary: Some(binary),
            },
            mixed_port: free_port(),
            unlock_port: free_port(),
            ..CoreSettings::default()
        },
        ..Settings::default()
    }
    .save(&paths.settings_file())
    .unwrap();
    let target = target().await;
    let profile = format!(
        "proxies:\n  \
           - {{ name: open, type: direct }}\n  \
           - {{ name: closed, type: socks5, server: 127.0.0.1, port: {} }}\n\
         proxy-groups:\n  \
           - {{ name: Pick, type: select, proxies: [closed, open] }}\n\
         rules:\n  \
           - MATCH,REJECT\n",
        free_port()
    );
    let mut session = Session::start(paths, DesktopIntegration::Disabled)
        .await
        .unwrap();
    let id = session.profiles().add_local("Local", &profile).unwrap().id;
    session.activate_profile(&id).await.unwrap();
    let (mixed, unlock) = (
        session
            .probe_address(UnlockRoute::CoreRouting)
            .await
            .unwrap()
            .port(),
        session
            .probe_address(UnlockRoute::ChosenNode)
            .await
            .unwrap()
            .port(),
    );
    let mut members = session.client().proxy(UNLOCK_GROUP).await.unwrap().all;
    members.sort();
    let by_the_rules = status_through(mixed, target).await;
    let mut through = Vec::new();
    for (mode, node) in [
        (Mode::Rule, "open"),
        (Mode::Rule, "closed"),
        (Mode::Direct, "closed"),
        (Mode::Direct, "open"),
    ] {
        session.set_mode(mode).await.unwrap();
        session.client().select(UNLOCK_GROUP, node).await.unwrap();
        through.push((node, status_through(unlock, target).await));
    }
    let pick = session.client().proxy("Pick").await.unwrap().now;
    session.shutdown().await;
    assert_eq!(
        (members, by_the_rules, through, pick),
        (
            vec!["closed".to_owned(), "open".to_owned()],
            502,
            vec![
                ("open", 200),
                ("closed", 502),
                ("closed", 502),
                ("open", 200)
            ],
            Some("closed".to_owned())
        )
    );
}

/// A profile's `authentication` does not shut this machine out of the mixed port or the unlock
/// listener: the app's own requests through them (the system proxy, the exit-IP lookup, the
/// subscription fallback, unlock checks) send no credentials, and would otherwise all fail.
#[tokio::test]
async fn a_profiles_authentication_leaves_this_machine_its_own_listeners() {
    let Some(binary) = std::env::var_os("MIHOMO_BIN").map(PathBuf::from) else {
        eprintln!("MIHOMO_BIN is unset; skipping unlock route test");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(dir.path());
    Settings {
        core: CoreSettings {
            source: CoreSource::Managed {
                binary: Some(binary),
            },
            mixed_port: free_port(),
            unlock_port: free_port(),
            ..CoreSettings::default()
        },
        ..Settings::default()
    }
    .save(&paths.settings_file())
    .unwrap();
    let target = target().await;
    let profile = "authentication:\n  - \"user:secret\"\n\
         proxies:\n  - { name: open, type: direct }\n\
         rules:\n  - MATCH,open\n";
    let mut session = Session::start(paths, DesktopIntegration::Disabled)
        .await
        .unwrap();
    let id = session.profiles().add_local("Guarded", profile).unwrap().id;
    session.activate_profile(&id).await.unwrap();
    let port = |route| {
        let session = &session;
        async move { session.probe_address(route).await.unwrap().port() }
    };
    let (mixed, unlock) = (
        port(UnlockRoute::CoreRouting).await,
        port(UnlockRoute::ChosenNode).await,
    );
    session.client().select(UNLOCK_GROUP, "open").await.unwrap();
    let statuses = (
        status_through(mixed, target).await,
        status_through(unlock, target).await,
    );
    session.shutdown().await;
    assert_eq!(statuses, (200, 200));
}
