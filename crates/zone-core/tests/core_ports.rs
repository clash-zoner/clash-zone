//! The ports the core listens on: reloads that move them, and the mixed port the session reports,
//! against a real mihomo (`MIHOMO_BIN`, set by the devshell); skipped without it. Desktop
//! integration is always disabled here.
#![allow(clippy::unwrap_used)]

mod support;

use zone_core::{DesktopIntegration, ProfileStore, Session};

use support::{attach_with, home, own_config_core};

const PROFILE: &str = "proxies:\n  - { name: local, type: direct }\nrules:\n  - MATCH,DIRECT\n";

#[tokio::test]
async fn the_mixed_port_is_the_one_the_core_reports_or_the_settings_one_when_it_does_not_answer() {
    let Some((dir, paths)) = home() else { return };
    let (mut process, source, core) = own_config_core(dir.path()).await;
    attach_with(&paths, source);
    let store = ProfileStore::open(paths.clone()).unwrap();
    let profile = store.add_local("Local", PROFILE).unwrap();
    store.set_active(&profile.id).unwrap();
    // An overlay saved half-way: the active profile no longer builds, so the core keeps its own
    // config, and with it its own mixed port.
    std::fs::create_dir_all(paths.overlays_dir()).unwrap();
    std::fs::write(
        paths
            .overlays_dir()
            .join(format!("{}.yaml", profile.id.as_str())),
        "prepend: [\n",
    )
    .unwrap();
    let session = Session::start(paths, DesktopIntegration::Disabled)
        .await
        .unwrap();
    let own = core.configs().await.unwrap().mixed_port;
    let answering = session
        .mixed_port()
        .await
        .map_err(|error| error.to_string());
    process.kill().await.unwrap();
    let gone = session
        .mixed_port()
        .await
        .map_err(|error| error.to_string());
    let settings = session.settings().core.mixed_port;
    session.shutdown().await;
    assert_eq!(
        (own == settings, answering, gone),
        (false, Ok(own), Ok(settings))
    );
}
