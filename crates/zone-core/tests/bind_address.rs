//! A core on this machine whose `allow-lan` is on and whose `bind-address` is one address, which
//! its listeners then accept connections on and `127.0.0.1` does not reach: where the session
//! says the mixed listener is. Against a real mihomo (`MIHOMO_BIN`, set by the devshell);
//! skipped without it. Desktop integration is always disabled here.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used)]

#[allow(
    dead_code,
    reason = "this test binary uses only some of what the tests share"
)]
mod support;

use zone_core::{
    AttachEndpoint, ConfigDelivery, CoreSettings, CoreSource, DesktopIntegration, Overlay,
    ProxyAddress, Session, Settings,
};

use support::{attach_with, free_port, home, run_core};

/// Whether something accepts connections at `address`.
async fn accepts(address: &ProxyAddress) -> bool {
    tokio::net::TcpStream::connect((address.host(), address.port()))
        .await
        .is_ok()
}

/// What the session reports for the mixed listener, and which of `127.0.0.1` and `127.0.0.2`
/// accept a connection on that port.
async fn shown(session: &Session, port: u16) -> (Result<ProxyAddress, String>, [bool; 2]) {
    (
        session
            .mixed_address()
            .await
            .map_err(|error| error.to_string()),
        [
            accepts(&ProxyAddress::new("127.0.0.1", port)).await,
            accepts(&ProxyAddress::new("127.0.0.2", port)).await,
        ],
    )
}

#[tokio::test]
async fn a_managed_core_is_reached_at_the_bind_address_its_overlay_sets() {
    let Some((_dir, paths)) = home() else { return };
    let settings = Settings::load(&paths.settings_file()).unwrap();
    let port = settings.core.mixed_port;
    Settings {
        core: CoreSettings {
            allow_lan: true,
            ..settings.core
        },
        ..settings
    }
    .save(&paths.settings_file())
    .unwrap();
    let mut session = Session::start(paths.clone(), DesktopIntegration::Disabled)
        .await
        .unwrap();
    let profile = session
        .profiles()
        .add_local(
            "Local",
            "proxies:\n  - { name: local, type: direct }\nrules:\n  - MATCH,DIRECT\n",
        )
        .unwrap();
    Overlay {
        overrides: [("bind-address".into(), "127.0.0.2".into())]
            .into_iter()
            .collect(),
        ..Overlay::default()
    }
    .save(&paths, profile.id.as_str())
    .unwrap();
    session.activate_profile(&profile.id).await.unwrap();
    let shown = shown(&session, port).await;
    session.shutdown().await;
    assert_eq!(
        shown,
        (Ok(ProxyAddress::new("127.0.0.2", port)), [false, true])
    );
}

#[tokio::test]
async fn a_core_attached_over_a_socket_is_reached_at_the_bind_address_it_reports() {
    let Some((dir, paths)) = home() else { return };
    let port = free_port();
    let config = dir.path().join("own.yaml");
    std::fs::write(
        &config,
        format!(
            "mixed-port: {port}\nallow-lan: true\nbind-address: 127.0.0.2\nlog-level: warning\n\
             geo-auto-update: false\nrules:\n  - MATCH,DIRECT\n"
        ),
    )
    .unwrap();
    let (mut process, socket) = run_core(dir.path(), &config, dir.path(), |configs| {
        configs.mixed_port == port
    })
    .await;
    attach_with(
        &paths,
        CoreSource::Attach {
            endpoint: AttachEndpoint::Unix { path: socket },
            delivery: ConfigDelivery::Payload,
        },
    );
    let session = Session::start(paths, DesktopIntegration::Disabled)
        .await
        .unwrap();
    let shown = shown(&session, port).await;
    session.shutdown().await;
    process.kill().await.unwrap();
    assert_eq!(
        shown,
        (Ok(ProxyAddress::new("127.0.0.2", port)), [false, true])
    );
}
