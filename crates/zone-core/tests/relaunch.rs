//! Going back to the previous core when a change of core source fails, against a real mihomo
//! (`MIHOMO_BIN`, set by the devshell); skipped without it. Desktop integration is always disabled
//! here.
#![allow(clippy::unwrap_used)]

mod support;

use std::{net::TcpListener, path::Path};

use zone_core::{
    AttachEndpoint, ConfigDelivery, CoreSettings, CoreSource, DesktopIntegration, Session, Settings,
};

use support::{attach_with, home, own_config_core};

const PROFILE: &str = "proxies:\n  - { name: local, type: direct }\nrules:\n  - DOMAIN,example.org,local\n  - MATCH,DIRECT\n";

/// A controller nothing answers on, in `dir`.
fn unreachable(dir: &Path) -> CoreSource {
    CoreSource::Attach {
        endpoint: AttachEndpoint::Unix {
            path: dir.join("nobody.sock"),
        },
        delivery: ConfigDelivery::Payload,
    }
}

#[tokio::test]
async fn a_failed_source_change_keeps_the_payload_an_attached_core_is_put_back_on() {
    let Some((dir, paths)) = home() else { return };
    let (mut process, source, core) = own_config_core(dir.path()).await;
    attach_with(&paths, source);
    let mut session = Session::start(paths, DesktopIntegration::Disabled)
        .await
        .unwrap();
    let profile = session.profiles().add_local("Local", PROFILE).unwrap();
    session.activate_profile(&profile.id).await.unwrap();
    let before = session.settings().clone();
    let switched = session
        .save_settings(Settings {
            core: CoreSettings {
                source: unreachable(dir.path()),
                ..before.core.clone()
            },
            ..before.clone()
        })
        .await
        .map_err(|error| error.to_string());
    // The core the switch went back to takes a mixed port another program holds, and does not
    // open it; the payload it ran before has to put it back.
    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port();
    let moved = session
        .save_settings(Settings {
            core: CoreSettings {
                mixed_port: port,
                ..before.core.clone()
            },
            ..before.clone()
        })
        .await
        .map_err(|error| error.to_string());
    let running = core.configs().await.unwrap().mixed_port;
    let kept = session.settings().clone();
    session.shutdown().await;
    process.kill().await.unwrap();
    assert_eq!(
        (switched, moved, running, kept),
        (
            Err("controller request failed: error sending request for url \
                 (http://localhost/version)"
                .to_owned()),
            Err(format!(
                "the core did not open mixed-port {port}; its log says why"
            )),
            before.core.mixed_port,
            before
        )
    );
}
