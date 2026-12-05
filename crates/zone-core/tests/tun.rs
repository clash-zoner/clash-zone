//! Turning TUN on through a reload, against a real mihomo (`MIHOMO_BIN`, set by the devshell) that
//! has no rights to open a TUN device; skipped without it, and as root, which has them. The TUN
//! asked for has a device name of its own and neither routes nor DNS hijacking, so a core that
//! did open it would change nothing else. Desktop integration is always disabled here.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used)]

mod support;

use std::time::Duration;

use zone_core::{
    CoreSettings, DesktopIntegration, ProfileStore, Session, Settings, Switch, TunSettings,
    TunStack,
};

use support::{attach_with, home, own_config_core};

const PROFILE: &str = "tun:\n  device: zonetun9\nproxies:\n  - { name: local, type: direct }\nrules:\n  - MATCH,DIRECT\n";

/// TUN on, with neither routes nor DNS hijacking.
fn quiet_tun() -> TunSettings {
    TunSettings {
        enable: true,
        stack: TunStack::System,
        auto_route: false,
        auto_detect_interface: false,
        dns_hijack: Vec::new(),
    }
}

/// Run [`PROFILE`] on `session`'s core, then ask for TUN in the settings. Returns what that came
/// to, whether the core reports TUN on, and the settings the session and the file keep; then the
/// settings before.
async fn turn_tun_on(
    mut session: Session,
) -> ((Result<(), String>, bool, [Settings; 2]), Settings) {
    let profile = session.profiles().add_local("Tun", PROFILE).unwrap();
    session.activate_profile(&profile.id).await.unwrap();
    let before = session.settings().clone();
    let saved = session
        .save_settings(Settings {
            core: CoreSettings {
                tun: quiet_tun(),
                ..before.core.clone()
            },
            ..before.clone()
        })
        .await
        .map_err(|error| error.to_string());
    let on = session.client().configs().await.unwrap().tun.enable;
    let kept = [
        session.settings().clone(),
        Settings::load(&session.paths().settings_file()).unwrap(),
    ];
    session.shutdown().await;
    ((saved, on, kept), before)
}

/// What a TUN the core could not open leaves: the error, TUN off, and the settings before.
fn refused(before: Settings) -> (Result<(), String>, bool, [Settings; 2]) {
    (
        Err("the core did not open the TUN device; its log says why".to_owned()),
        false,
        [before.clone(), before],
    )
}

#[tokio::test]
async fn a_managed_core_that_does_not_open_tun_keeps_the_config_without_it() {
    if nix::unistd::geteuid().is_root() {
        eprintln!("running as root, which can open a TUN device; skipping");
        return;
    }
    let Some((_dir, paths)) = home() else { return };
    let session = Session::start(paths, DesktopIntegration::Disabled)
        .await
        .unwrap();
    let (outcome, before) = turn_tun_on(session).await;
    assert_eq!(outcome, refused(before));
}

#[tokio::test]
async fn an_attached_core_that_does_not_open_tun_keeps_the_payload_without_it() {
    if nix::unistd::geteuid().is_root() {
        eprintln!("running as root, which can open a TUN device; skipping");
        return;
    }
    let Some((dir, paths)) = home() else { return };
    let (mut process, source, _) = own_config_core(dir.path()).await;
    attach_with(&paths, source);
    let session = Session::start(paths, DesktopIntegration::Disabled)
        .await
        .unwrap();
    let (outcome, before) = turn_tun_on(session).await;
    process.kill().await.unwrap();
    assert_eq!(outcome, refused(before));
}

/// A managed core that started on settings with TUN on and did not open the device shows TUN
/// off. Switching it on, which the settings ask for already, says why it stays off rather than
/// doing nothing.
#[tokio::test]
async fn switching_on_a_tun_the_core_did_not_open_at_its_start_says_why() {
    if nix::unistd::geteuid().is_root() {
        eprintln!("running as root, which can open a TUN device; skipping");
        return;
    }
    let Some((_dir, paths)) = home() else { return };
    let store = ProfileStore::open(paths.clone()).unwrap();
    let id = store.add_local("Tun", PROFILE).unwrap().id;
    store.set_active(&id).unwrap();
    let saved = Settings::load(&paths.settings_file()).unwrap();
    let wanted = Settings {
        core: CoreSettings {
            tun: quiet_tun(),
            ..saved.core.clone()
        },
        ..saved
    };
    wanted.save(&paths.settings_file()).unwrap();
    let mut session = Session::start(paths.clone(), DesktopIntegration::Disabled)
        .await
        .unwrap();
    // mihomo sets up TUN last, after it answers.
    tokio::time::timeout(Duration::from_secs(5), async {
        while session.client().configs().await.unwrap().tun.stack != "System" {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    let switched = session
        .set_tun(Switch::On)
        .await
        .map_err(|error| error.to_string());
    let on = session.client().configs().await.unwrap().tun.enable;
    session.shutdown().await;
    assert_eq!(
        (
            switched,
            on,
            Settings::load(&paths.settings_file()).unwrap()
        ),
        (
            Err("the core did not open the TUN device; its log says why".to_owned()),
            false,
            wanted
        )
    );
}
