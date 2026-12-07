//! Going back to the previous core when a change of core source fails, against a real mihomo
//! (`MIHOMO_BIN`, set by the devshell); skipped without it. Desktop integration is always disabled
//! here.
#![cfg(unix)]
#![allow(clippy::unwrap_used)]

mod support;

use std::{
    net::TcpListener,
    os::unix::fs::PermissionsExt as _,
    path::{Path, PathBuf},
};

use zone_core::{
    AttachEndpoint, ConfigDelivery, CoreSettings, CoreSource, CoreState, DesktopIntegration,
    Session, Settings,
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

/// An executable `sh` script `name` in `dir` that runs `body`.
fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

/// Switch a managed session that runs a profile to a managed core run by `binary`, a script made
/// from `body` given the session's home, which it turns read-only so the previous settings cannot
/// be written back. Returns what the switch came to, the settings the session and the file then
/// hold, and the rules of the core that runs; then the settings before the switch and after it,
/// and the rules the core ran before.
async fn switch_while_the_home_turns_read_only(
    body: impl FnOnce(&Path) -> String,
) -> Option<(
    (String, Settings, Settings, Result<Vec<String>, String>),
    (Settings, Settings, Vec<String>),
)> {
    // Root writes into a directory without write permission.
    if nix::unistd::geteuid().is_root() {
        eprintln!("running as root; skipping the settings write test");
        return None;
    }
    let (dir, paths) = home()?;
    let mut session = Session::start(paths.clone(), DesktopIntegration::Disabled)
        .await
        .unwrap();
    let profile = session.profiles().add_local("Local", PROFILE).unwrap();
    session.activate_profile(&profile.id).await.unwrap();
    let rules = async |session: &Session| {
        session
            .client()
            .rules()
            .await
            .unwrap()
            .into_iter()
            .map(|rule| format!("{},{}", rule.payload, rule.proxy))
            .collect::<Vec<_>>()
    };
    let running = rules(&session).await;
    let before = session.settings().clone();
    let binary = script(dir.path(), "next-mihomo", &body(paths.home()));
    let next = Settings {
        core: CoreSettings {
            source: CoreSource::Managed {
                binary: Some(binary),
            },
            ..before.core.clone()
        },
        ..before.clone()
    };
    let outcome = match session.save_settings(next.clone()).await {
        Ok(()) => "switched".to_owned(),
        Err(error) => error.to_string(),
    };
    std::fs::set_permissions(paths.home(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let state = session.core_state().borrow().clone();
    let after = match state {
        CoreState::Running { .. } => Ok(rules(&session).await),
        other => Err(format!("{other:?}")),
    };
    let kept = (
        session.settings().clone(),
        Settings::load(&paths.settings_file()).unwrap(),
    );
    session.shutdown().await;
    Some(((outcome, kept.0, kept.1, after), (before, next, running)))
}

#[tokio::test]
async fn a_new_core_that_refuses_the_config_restores_the_settings_it_cannot_write_back() {
    let Some((outcome, (before, next, running))) = switch_while_the_home_turns_read_only(|home| {
        format!("chmod 500 '{}'\necho refused\nexit 1", home.display())
    })
    .await
    else {
        return;
    };
    assert_eq!(
        outcome,
        (
            "settings file I/O failed: Permission denied (os error 13)".to_owned(),
            before,
            next,
            Ok(running)
        )
    );
}

#[tokio::test]
async fn a_new_core_that_does_not_start_brings_the_previous_one_back_when_the_settings_cannot_be_written_back()
 {
    let mihomo = std::env::var("MIHOMO_BIN").unwrap_or_default();
    let Some((outcome, (before, next, running))) = switch_while_the_home_turns_read_only(|home| {
        // It checks configs as mihomo does, and does not start.
        format!(
            "case \" $* \" in *\" -t \"*) exec '{mihomo}' \"$@\";; esac\n\
                 chmod 500 '{}'\necho 'no start' >&2\nexit 1",
            home.display()
        )
    })
    .await
    else {
        return;
    };
    assert_eq!(
        outcome,
        (
            "settings file I/O failed: Permission denied (os error 13)".to_owned(),
            before,
            next,
            Ok(running)
        )
    );
}
