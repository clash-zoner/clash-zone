//! A core attached over HTTP at a loopback address other than `127.0.0.1`: where the system proxy
//! and the checks connect to. The core binds `127.0.0.2` when it accepts the LAN and `127.0.0.1`
//! when it does not. The desktop is GNOME's backend on a throwaway keyfile, never the user's own
//! settings; the tests need `MIHOMO_BIN`, set by the devshell, and are skipped without it.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used)]

mod desktop;
#[allow(
    dead_code,
    reason = "this test binary uses only some of what the tests share"
)]
mod support;

use std::{path::Path, time::Duration};

use mihomo_client::{Client, Endpoint};
use zone_core::{
    AttachEndpoint, ConfigDelivery, CoreSettings, CoreSource, DesktopIntegration, ProxyAddress,
    Session, Settings, SystemProxy as _, UnlockRoute,
};

use desktop::{keyfile_desktop, pointed_at, proxy_on};
use support::{attach_with, free_port, home};

/// Whether a core opens its listeners to the LAN.
enum Lan {
    /// `allow-lan: true`, on `bind-address: 127.0.0.2`.
    Allowed,
    /// `allow-lan: false`: the listeners are on `127.0.0.1` only.
    Refused,
}

/// A mihomo whose controller is at `127.0.0.2` and whose mixed listener follows `lan`.
/// Returns once its `/configs` shows the config, with the process, the
/// source that attaches to it and its mixed port.
async fn remote_core(dir: &Path, lan: Lan) -> (tokio::process::Child, CoreSource, u16) {
    let binary = std::env::var_os("MIHOMO_BIN").unwrap();
    let (port, controller) = (free_port(), free_port());
    let access = match lan {
        Lan::Allowed => "allow-lan: true\nbind-address: 127.0.0.2\n",
        Lan::Refused => "allow-lan: false\n",
    };
    let config = dir.join("remote.yaml");
    std::fs::write(
        &config,
        format!(
            "mixed-port: {port}\n{access}external-controller: 127.0.0.2:{controller}\n\
             log-level: warning\ngeo-auto-update: false\nrules:\n  - MATCH,DIRECT\n"
        ),
    )
    .unwrap();
    std::fs::create_dir_all(dir.join("remote")).unwrap();
    let process = tokio::process::Command::new(binary)
        .arg("-d")
        .arg(dir.join("remote"))
        .arg("-f")
        .arg(&config)
        .stdout(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let url = format!("http://127.0.0.2:{controller}");
    let client = Client::new(Endpoint::Http {
        base: url.parse().unwrap(),
        secret: None,
    })
    .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while !client
            .configs()
            .await
            .is_ok_and(|configs| configs.mixed_port == port)
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    let source = CoreSource::Attach {
        endpoint: AttachEndpoint::Http { url, secret: None },
        delivery: ConfigDelivery::Payload,
    };
    (process, source, port)
}

#[tokio::test]
async fn the_system_proxy_points_at_the_host_of_a_core_that_accepts_the_lan() {
    let Some((dir, paths)) = home() else { return };
    let (mut process, source, port) = remote_core(dir.path(), Lan::Allowed).await;
    attach_with(&paths, source);
    proxy_on(&paths);
    let config_home = tempfile::tempdir().unwrap();
    let desktop = keyfile_desktop(config_home.path());
    let session = Session::start(paths, DesktopIntegration::Backend(desktop.clone()))
        .await
        .unwrap();
    let address = ProxyAddress::new("127.0.0.2", port);
    let shown = (
        desktop.snapshot().await.unwrap(),
        session
            .mixed_address()
            .await
            .map_err(|error| error.to_string()),
        session
            .probe_address(UnlockRoute::CoreRouting)
            .await
            .map_err(|error| error.to_string()),
        tokio::net::TcpStream::connect((address.host(), address.port()))
            .await
            .is_ok(),
    );
    session.shutdown().await;
    process.kill().await.unwrap();
    assert_eq!(
        shown,
        (
            pointed_at("127.0.0.2", port),
            Ok(address.clone()),
            Ok(address),
            true,
        )
    );
}

#[tokio::test]
async fn a_core_attached_at_a_loopback_address_is_reached_on_127_0_0_1_when_it_refuses_the_lan() {
    let Some((dir, paths)) = home() else { return };
    let (mut process, source, port) = remote_core(dir.path(), Lan::Refused).await;
    attach_with(&paths, source);
    proxy_on(&paths);
    let config_home = tempfile::tempdir().unwrap();
    let desktop = keyfile_desktop(config_home.path());
    let session = Session::start(paths, DesktopIntegration::Backend(desktop.clone()))
        .await
        .unwrap();
    let address = ProxyAddress::loopback(port);
    let shown = (
        desktop.snapshot().await.unwrap(),
        session
            .mixed_address()
            .await
            .map_err(|error| error.to_string()),
        tokio::net::TcpStream::connect((address.host(), address.port()))
            .await
            .is_ok(),
    );
    session.shutdown().await;
    process.kill().await.unwrap();
    assert_eq!(shown, (pointed_at("127.0.0.1", port), Ok(address), true));
}

#[tokio::test]
async fn the_system_proxy_follows_a_core_that_stops_accepting_the_lan() {
    let Some((dir, paths)) = home() else { return };
    let (mut process, source, port) = remote_core(dir.path(), Lan::Allowed).await;
    attach_with(&paths, source);
    proxy_on(&paths);
    let settings = Settings::load(&paths.settings_file()).unwrap();
    Settings {
        core: CoreSettings {
            allow_lan: true,
            ..settings.core.clone()
        },
        ..settings
    }
    .save(&paths.settings_file())
    .unwrap();
    let config_home = tempfile::tempdir().unwrap();
    let desktop = keyfile_desktop(config_home.path());
    let mut session = Session::start(paths, DesktopIntegration::Backend(desktop.clone()))
        .await
        .unwrap();
    let before = desktop.snapshot().await.unwrap();
    let turned_off = Settings {
        core: CoreSettings {
            allow_lan: false,
            ..session.settings().core.clone()
        },
        ..session.settings().clone()
    };
    // No profile is active, so the attached core runs its own config and gets the change as a
    // `PATCH /configs`, which closes the listener on `127.0.0.2`.
    let saved = session.save_settings(turned_off).await;
    let after = (
        saved.map_err(|error| error.to_string()),
        desktop.snapshot().await.unwrap(),
        session
            .mixed_address()
            .await
            .map_err(|error| error.to_string()),
        tokio::net::TcpStream::connect(("127.0.0.2", port))
            .await
            .is_ok(),
        tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_ok(),
    );
    session.shutdown().await;
    process.kill().await.unwrap();
    assert_eq!(
        (before, after),
        (
            pointed_at("127.0.0.2", port),
            (
                Ok(()),
                pointed_at("127.0.0.1", port),
                Ok(ProxyAddress::loopback(port)),
                false,
                true,
            )
        )
    );
}
