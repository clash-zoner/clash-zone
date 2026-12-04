//! The mode an attached core goes back to when a reload after a mode change fails, against a real
//! mihomo (`MIHOMO_BIN`, set by the devshell); skipped without it. Desktop integration is always
//! disabled here.
#![allow(clippy::unwrap_used)]

mod support;

use std::net::TcpListener;

use mihomo_client::Mode;
use zone_core::{
    AppPaths, AttachEndpoint, ConfigDelivery, CoreSettings, CoreSource, DesktopIntegration,
    Session, Settings,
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

#[tokio::test]
async fn a_failed_reload_keeps_the_mode_a_shared_directory_core_was_switched_to() {
    let Some((dir, paths)) = home() else { return };
    let shared = dir.path().join("shared");
    std::fs::create_dir_all(&shared).unwrap();
    let config = shared.join("config.yaml");
    std::fs::write(
        &config,
        "geo-auto-update: false\nrules:\n  - MATCH,DIRECT\n",
    )
    .unwrap();
    let (mut process, socket) = run_core(dir.path(), &config, &shared, |_| true).await;
    let source = CoreSource::Attach {
        endpoint: AttachEndpoint::Unix { path: socket },
        delivery: ConfigDelivery::SharedDir { path: shared },
    };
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
