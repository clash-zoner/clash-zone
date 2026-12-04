//! The session against a real mihomo (`MIHOMO_BIN`, set by the devshell); skipped without it.
//! Desktop integration is always disabled here, so the real system proxy is never touched.
//! Setup failures should abort a test loudly, so test helpers may `unwrap`.
#![allow(clippy::unwrap_used)]

use std::{net::TcpListener, path::PathBuf};

use mihomo_client::Mode;
use tempfile::TempDir;
use zone_core::{
    AppPaths, CoreSettings, CoreSource, DesktopIntegration, Insertions, Overlay, Session,
    SessionError, Settings, Switch,
};

const PROFILE: &str = "\
proxies:
  - { name: local-a, type: direct }
  - { name: local-b, type: direct }
proxy-groups:
  - { name: Pick, type: select, proxies: [local-a, local-b] }
rules:
  - DOMAIN-SUFFIX,example.org,Pick
  - MATCH,DIRECT
";

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// A temp home whose settings run the devshell's mihomo on a free port.
fn home() -> Option<(TempDir, AppPaths)> {
    let Some(binary) = std::env::var_os("MIHOMO_BIN").map(PathBuf::from) else {
        eprintln!("MIHOMO_BIN is unset; skipping session test");
        return None;
    };
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(dir.path());
    Settings {
        core: CoreSettings {
            source: CoreSource::Managed {
                binary: Some(binary),
            },
            mixed_port: free_port(),
            ..CoreSettings::default()
        },
        ..Settings::default()
    }
    .save(&paths.settings_file())
    .unwrap();
    Some((dir, paths))
}

async fn rule_targets(session: &Session) -> Vec<(String, String)> {
    session
        .client()
        .rules()
        .await
        .unwrap()
        .into_iter()
        .map(|rule| (rule.payload, rule.proxy))
        .collect()
}

#[tokio::test]
async fn starts_direct_only_then_runs_the_active_profile_with_its_overlay() {
    let Some((_dir, paths)) = home() else { return };
    let session = Session::start(paths.clone(), DesktopIntegration::Disabled)
        .await
        .unwrap();
    let before = rule_targets(&session).await;
    let profile = session.profiles().add_local("Local", PROFILE).unwrap();
    Overlay {
        prepend: Insertions {
            rules: vec!["DOMAIN,overlay.test,REJECT".into()],
            ..Insertions::default()
        },
        ..Overlay::default()
    }
    .save(&paths, profile.id.as_str())
    .unwrap();
    session.activate_profile(&profile.id).await.unwrap();
    let configs = session.client().configs().await.unwrap();
    assert_eq!(
        (
            before,
            rule_targets(&session).await,
            configs.mixed_port,
            session.system_proxy(),
        ),
        (
            vec![(String::new(), "DIRECT".into())],
            vec![
                ("overlay.test".into(), "REJECT".into()),
                ("example.org".into(), "Pick".into()),
                (String::new(), "DIRECT".into()),
            ],
            session.settings().core.mixed_port,
            Switch::Off,
        )
    );
    session.shutdown().await;
}

#[tokio::test]
async fn keeps_the_home_and_the_controller_directory_private() {
    use std::os::unix::fs::PermissionsExt as _;

    let Some((_dir, paths)) = home() else { return };
    // The umask is per process; 022 is the usual default, so other tests see no change.
    nix::sys::stat::umask(nix::sys::stat::Mode::from_bits_truncate(0o022));
    std::fs::set_permissions(paths.home(), std::fs::Permissions::from_mode(0o755)).unwrap();
    let session = Session::start(paths.clone(), DesktopIntegration::Disabled)
        .await
        .unwrap();
    let modes = [paths.home().to_owned(), paths.core_home()]
        .map(|dir| std::fs::metadata(dir).unwrap().permissions().mode() & 0o777);
    session.shutdown().await;
    assert_eq!(modes, [0o700; 2]);
}

#[tokio::test]
async fn a_profile_mihomo_rejects_leaves_the_previous_one_running() {
    let Some((_dir, paths)) = home() else { return };
    let session = Session::start(paths, DesktopIntegration::Disabled)
        .await
        .unwrap();
    let good = session.profiles().add_local("Good", PROFILE).unwrap();
    session.activate_profile(&good.id).await.unwrap();
    let broken = session
        .profiles()
        .add_local(
            "Broken",
            "proxies:\n  - { name: only, type: direct }\nrules:\n  - MATCH,Missing\n",
        )
        .unwrap();
    let outcome = session.activate_profile(&broken.id).await;
    assert_eq!(
        (
            matches!(outcome, Err(SessionError::Validation(_))),
            session.profiles().active().map(|profile| profile.id),
            rule_targets(&session).await.last().cloned(),
        ),
        (true, Some(good.id), Some((String::new(), "DIRECT".into())))
    );
    session.shutdown().await;
}

#[tokio::test]
async fn mode_and_settings_changes_reach_the_core_and_persist() {
    let Some((_dir, paths)) = home() else { return };
    let mut session = Session::start(paths.clone(), DesktopIntegration::Disabled)
        .await
        .unwrap();
    session.set_mode(Mode::Global).await.unwrap();
    let mode = session.client().configs().await.unwrap().mode;
    let moved = Settings {
        core: CoreSettings {
            mixed_port: free_port(),
            allow_lan: false,
            ..session.settings().core.clone()
        },
        ..session.settings().clone()
    };
    session.save_settings(moved.clone()).await.unwrap();
    let port = session.client().configs().await.unwrap().mixed_port;
    let proxy = session.set_system_proxy(Switch::On).await;
    assert_eq!(
        (
            mode,
            port,
            Settings::load(&paths.settings_file()).unwrap(),
            matches!(proxy, Err(SessionError::NoDesktopProxy(port)) if port == moved.core.mixed_port),
        ),
        (Mode::Global, moved.core.mixed_port, moved, true)
    );
    session.shutdown().await;
}
