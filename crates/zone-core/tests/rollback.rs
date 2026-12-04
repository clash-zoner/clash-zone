//! The mode an attached core goes back to when a reload after a mode change fails, against a real
//! mihomo (`MIHOMO_BIN`, set by the devshell); skipped without it. Desktop integration is always
//! disabled here.
#![allow(clippy::unwrap_used)]

mod support;

use std::{
    net::TcpListener,
    path::{Path, PathBuf},
};

use mihomo_client::Mode;
use zone_core::{
    AppPaths, AttachEndpoint, ConfigDelivery, CoreSettings, CoreSource, DesktopIntegration,
    ProfileStore, Session, Settings,
};

use support::{attach_with, home, own_config_core, run_core};

const PROFILE: &str = "proxies:\n  - { name: local, type: direct }\nrules:\n  - MATCH,DIRECT\n";

/// Switch the mode of a session attached with `source` to Global once the core runs a profile,
/// then save a mixed port another program holds, which the core takes, does not open, and is put
/// back from. Returns whether the mode change and the save worked, the mode the core runs then,
/// and the mode the settings keep.
async fn mode_after_a_failed_reload(
    paths: &AppPaths,
    source: CoreSource,
) -> ([Result<(), String>; 2], Mode, Mode) {
    attach_with(paths, source);
    let mut session = Session::start(paths.clone(), DesktopIntegration::Disabled)
        .await
        .unwrap();
    let profile = session.profiles().add_local("Local", PROFILE).unwrap();
    session.activate_profile(&profile.id).await.unwrap();
    let switched = session
        .set_mode(Mode::Global)
        .await
        .map_err(|error| error.to_string());
    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    let saved = session
        .save_settings(Settings {
            core: CoreSettings {
                mixed_port: taken.local_addr().unwrap().port(),
                ..session.settings().core.clone()
            },
            ..session.settings().clone()
        })
        .await
        // Up to the port, which the test does not know in advance.
        .map_err(|error| {
            let error = error.to_string();
            error.split(' ').take(5).collect::<Vec<_>>().join(" ")
        });
    let running = session.client().configs().await.unwrap().mode;
    let kept = Settings::load(&paths.settings_file()).unwrap().core.mode;
    session.shutdown().await;
    ([switched, saved], running, kept)
}

/// What a failed reload after a switch to Global should leave: the mode change worked, the
/// reload did not, and the core and the settings both run Global.
fn global_kept() -> ([Result<(), String>; 2], Mode, Mode) {
    (
        [Ok(()), Err("the core did not open".to_owned())],
        Mode::Global,
        Mode::Global,
    )
}

#[tokio::test]
async fn a_failed_reload_keeps_the_mode_an_attached_core_taking_payloads_was_switched_to() {
    let Some((dir, paths)) = home() else { return };
    let (mut process, source, _) = own_config_core(dir.path()).await;
    let outcome = mode_after_a_failed_reload(&paths, source).await;
    process.kill().await.unwrap();
    assert_eq!(outcome, global_kept());
}

/// What the service's `config.yaml` holds before the app delivers anything.
const SEED: &str = "geo-auto-update: false\nrules:\n  - MATCH,DIRECT\n";

/// A mihomo run on `config.yaml` in a shared directory under `dir`, holding [`SEED`]. Returns the
/// process, the source that attaches to it, and its config file.
async fn shared_dir_core(dir: &Path) -> (tokio::process::Child, CoreSource, PathBuf) {
    let shared = dir.join("shared");
    std::fs::create_dir_all(&shared).unwrap();
    let config = shared.join("config.yaml");
    std::fs::write(&config, SEED).unwrap();
    let (process, socket) = run_core(dir, &config, &shared, |_| true).await;
    let source = CoreSource::Attach {
        endpoint: AttachEndpoint::Unix { path: socket },
        delivery: ConfigDelivery::SharedDir { path: shared },
    };
    (process, source, config)
}

#[tokio::test]
async fn a_failed_reload_keeps_the_mode_a_shared_directory_core_was_switched_to() {
    let Some((dir, paths)) = home() else { return };
    let (mut process, source, config) = shared_dir_core(dir.path()).await;
    let outcome = mode_after_a_failed_reload(&paths, source).await;
    // The service starts on this file again when it restarts.
    let on_restart = std::fs::read_to_string(&config)
        .unwrap()
        .lines()
        .filter(|line| line.starts_with("mode:"))
        .map(str::to_owned)
        .collect::<Vec<_>>();
    process.kill().await.unwrap();
    assert_eq!(
        (outcome, on_restart),
        (global_kept(), vec!["mode: global".to_owned()])
    );
}

#[tokio::test]
async fn a_mode_change_leaves_a_shared_config_the_app_did_not_deliver_as_it_is() {
    let Some((dir, paths)) = home() else { return };
    let (mut process, source, config) = shared_dir_core(dir.path()).await;
    attach_with(&paths, source);
    // The active profile is one mihomo rejects, so the service keeps its own config.
    let store = ProfileStore::open(paths.clone()).unwrap();
    let broken = "proxies:\n  - { name: only, type: direct }\nrules:\n  - MATCH,Missing\n";
    let id = store.add_local("Broken", broken).unwrap().id;
    store.set_active(&id).unwrap();
    let mut session = Session::start(paths, DesktopIntegration::Disabled)
        .await
        .unwrap();
    let switched = session
        .set_mode(Mode::Global)
        .await
        .map_err(|error| error.to_string());
    let running = session.client().configs().await.unwrap().mode;
    session.shutdown().await;
    process.kill().await.unwrap();
    assert_eq!(
        (switched, running, std::fs::read_to_string(&config).unwrap()),
        (Ok(()), Mode::Global, SEED.to_owned())
    );
}
