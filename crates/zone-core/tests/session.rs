//! The session against a real mihomo (`MIHOMO_BIN`, set by the devshell); skipped without it.
//! Desktop integration is always disabled here, so the real system proxy is never touched.
//! Setup failures should abort a test loudly, so test helpers may `unwrap`.
#![allow(clippy::unwrap_used)]

use std::{
    net::TcpListener,
    path::{Path, PathBuf},
    time::Duration,
};

use mihomo_client::{Client, Endpoint, Mode};
use tempfile::TempDir;
use zone_core::{
    AppPaths, AttachEndpoint, ConfigDelivery, CoreEvent, CoreSettings, CoreSource,
    DesktopIntegration, Insertions, Overlay, ProfileStore, Session, SessionError, Settings, Switch,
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

/// A profile mihomo rejects: its rule names a proxy that does not exist.
const BROKEN: &str = "proxies:\n  - { name: only, type: direct }\nrules:\n  - MATCH,Missing\n";

/// What the service's `config.yaml` holds before the app delivers anything.
const SEED: &str = "geo-auto-update: false\nrules:\n  - MATCH,DIRECT\n";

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
            unlock_port: free_port(),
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
    let broken = session.profiles().add_local("Broken", BROKEN).unwrap();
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

#[tokio::test]
async fn a_saved_profile_mihomo_now_rejects_starts_the_last_good_config() {
    let Some((_dir, paths)) = home() else { return };
    let session = Session::start(paths.clone(), DesktopIntegration::Disabled)
        .await
        .unwrap();
    let profile = session.profiles().add_local("Local", PROFILE).unwrap();
    session.activate_profile(&profile.id).await.unwrap();
    let running = rule_targets(&session).await;
    session.shutdown().await;
    // A newer mihomo, or an edit made outside the app, can leave the active profile invalid.
    ProfileStore::open(paths.clone())
        .unwrap()
        .replace_content(&profile.id, BROKEN)
        .unwrap();
    let session = Session::start(paths, DesktopIntegration::Disabled)
        .await
        .unwrap();
    let notice = session.subscribe().try_recv();
    assert_eq!(
        (
            rule_targets(&session).await,
            matches!(notice, Ok(CoreEvent::Notice { .. })),
        ),
        (running, true)
    );
    session.shutdown().await;
}

#[tokio::test]
async fn a_settings_change_the_core_rejects_is_not_kept() {
    let Some((_dir, paths)) = home() else { return };
    let mut session = Session::start(paths.clone(), DesktopIntegration::Disabled)
        .await
        .unwrap();
    let profile = session.profiles().add_local("Local", PROFILE).unwrap();
    session.activate_profile(&profile.id).await.unwrap();
    let before = session.settings().clone();
    session
        .profiles()
        .replace_content(&profile.id, BROKEN)
        .unwrap();
    let outcome = session
        .save_settings(Settings {
            core: CoreSettings {
                mixed_port: free_port(),
                ..before.core.clone()
            },
            ..before.clone()
        })
        .await;
    assert_eq!(
        (
            matches!(outcome, Err(SessionError::Validation(_))),
            session.settings().clone(),
            Settings::load(&paths.settings_file()).unwrap(),
            session.client().configs().await.unwrap().mixed_port,
        ),
        (true, before.clone(), before.clone(), before.core.mixed_port)
    );
    session.shutdown().await;
}

/// A mihomo run the way the NixOS service runs it: its own home, `config.yaml` in a shared
/// directory, a unix controller, and `SAFE_PATHS` set to `safe`. Returns the process, the source
/// that attaches to it, and its config file.
async fn service(dir: &Path, safe: &Path) -> (tokio::process::Child, CoreSource, PathBuf) {
    let binary = std::env::var_os("MIHOMO_BIN").map(PathBuf::from).unwrap();
    let shared = dir.join("shared");
    std::fs::create_dir_all(&shared).unwrap();
    std::fs::create_dir_all(dir.join("service")).unwrap();
    let config = shared.join("config.yaml");
    std::fs::write(&config, SEED).unwrap();
    let socket = dir.join("service.sock");
    let process = tokio::process::Command::new(binary)
        .arg("-d")
        .arg(dir.join("service"))
        .arg("-f")
        .arg(&config)
        .arg("-ext-ctl-unix")
        .arg(&socket)
        .env("SAFE_PATHS", safe)
        .stdout(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let client = Client::new(Endpoint::Unix(socket.clone())).unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while client.version().await.is_err() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    let source = CoreSource::Attach {
        endpoint: AttachEndpoint::Unix { path: socket },
        delivery: ConfigDelivery::SharedDir { path: shared },
    };
    (process, source, config)
}

/// The session's home, set up to attach with `source`.
fn attach_with(paths: &AppPaths, source: CoreSource) {
    Settings {
        core: CoreSettings {
            source,
            mixed_port: free_port(),
            ..CoreSettings::default()
        },
        ..Settings::default()
    }
    .save(&paths.settings_file())
    .unwrap();
}

#[tokio::test]
async fn an_attached_core_keeps_its_config_file_when_mihomo_rejects_a_profile() {
    let Some((dir, paths)) = home() else { return };
    let (mut process, source, config) = service(dir.path(), &dir.path().join("shared")).await;
    attach_with(&paths, source);
    let session = Session::start(paths, DesktopIntegration::Disabled)
        .await
        .unwrap();
    let broken = session.profiles().add_local("Broken", BROKEN).unwrap();
    let outcome = session.activate_profile(&broken.id).await;
    assert_eq!(
        (
            matches!(outcome, Err(SessionError::Validation(_))),
            std::fs::read_to_string(&config).unwrap(),
        ),
        (true, SEED.to_owned())
    );
    session.shutdown().await;
    process.kill().await.unwrap();
}

#[tokio::test]
async fn an_attached_core_gets_its_config_file_back_when_the_reload_fails() {
    let Some((dir, paths)) = home() else { return };
    // The shared directory is not in SAFE_PATHS, so mihomo refuses to reload from it.
    let (mut process, source, config) = service(dir.path(), &dir.path().join("elsewhere")).await;
    attach_with(&paths, source);
    let session = Session::start(paths, DesktopIntegration::Disabled)
        .await
        .unwrap();
    let profile = session.profiles().add_local("Local", PROFILE).unwrap();
    let outcome = session.activate_profile(&profile.id).await;
    assert_eq!(
        (
            matches!(outcome, Err(SessionError::Core(_))),
            std::fs::read_to_string(&config).unwrap(),
        ),
        (true, SEED.to_owned())
    );
    session.shutdown().await;
    process.kill().await.unwrap();
}
