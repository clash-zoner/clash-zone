//! Deleting the active profile of an attached core, against a real mihomo (`MIHOMO_BIN`, set by
//! the devshell); skipped without it. Desktop integration is always disabled here.
#![allow(clippy::unwrap_used)]

mod support;

use std::path::{Path, PathBuf};

use zone_core::{
    AppPaths, AttachEndpoint, ConfigDelivery, CoreSettings, CoreSource, DesktopIntegration,
    ProfileStore, Session, Settings,
};

use support::{attach_with, free_port, home, own_config_core, run_core};

const PROFILE: &str = "\
proxies:
  - { name: local, type: direct }
rules:
  - DOMAIN-SUFFIX,example.org,local
  - MATCH,DIRECT
";

/// A profile mihomo rejects: its rule names a proxy that does not exist.
const BROKEN: &str = "proxies:\n  - { name: only, type: direct }\nrules:\n  - MATCH,Missing\n";

/// The rules an empty config runs, as the controller lists them.
fn direct_only() -> Vec<(String, String)> {
    vec![(String::new(), "DIRECT".into())]
}

/// The rules the core runs, and the mixed port it listens on.
async fn running(session: &Session) -> (Vec<(String, String)>, u16) {
    let rules = session
        .client()
        .rules()
        .await
        .unwrap()
        .into_iter()
        .map(|rule| (rule.payload, rule.proxy))
        .collect();
    (rules, session.client().configs().await.unwrap().mixed_port)
}

/// Attach a session with `source`, run [`PROFILE`] on the core, and delete it. Returns whether the
/// delete worked, and what the core runs then.
async fn delete_delivered(
    paths: &AppPaths,
    source: CoreSource,
) -> (Result<(), String>, (Vec<(String, String)>, u16)) {
    attach_with(paths, source);
    let mut session = Session::start(paths.clone(), DesktopIntegration::Disabled)
        .await
        .unwrap();
    let profile = session.profiles().add_local("Local", PROFILE).unwrap();
    session.activate_profile(&profile.id).await.unwrap();
    let removed = session
        .remove_profile(&profile.id)
        .await
        .map_err(|error| error.to_string());
    let after = running(&session).await;
    session.shutdown().await;
    (removed, after)
}

#[tokio::test]
async fn deleting_the_profile_an_attached_core_took_as_a_payload_leaves_it_direct_only() {
    let Some((dir, paths)) = home() else { return };
    let (mut process, source, _) = own_config_core(dir.path()).await;
    let outcome = delete_delivered(&paths, source).await;
    process.kill().await.unwrap();
    let port = Settings::load(&paths.settings_file())
        .unwrap()
        .core
        .mixed_port;
    assert_eq!(outcome, (Ok(()), (direct_only(), port)));
}

/// A mihomo run on `config.yaml` in a shared directory under `dir`, holding a config of its own.
/// Returns the process, the source that attaches to it, and its config file.
async fn shared_dir_core(dir: &Path) -> (tokio::process::Child, CoreSource, PathBuf) {
    let shared = dir.join("shared");
    std::fs::create_dir_all(&shared).unwrap();
    let config = shared.join("config.yaml");
    std::fs::write(
        &config,
        "geo-auto-update: false\nrules:\n  - MATCH,DIRECT\n",
    )
    .unwrap();
    let (process, socket) = run_core(dir, &config, &shared, |_| true).await;
    let source = CoreSource::Attach {
        endpoint: AttachEndpoint::Unix { path: socket },
        delivery: ConfigDelivery::SharedDir { path: shared },
    };
    (process, source, config)
}

/// The rules in a config file.
fn file_rules(config: &Path) -> serde_yaml_ng::Value {
    serde_yaml_ng::from_str::<serde_yaml_ng::Mapping>(&std::fs::read_to_string(config).unwrap())
        .unwrap()
        .remove("rules")
        .unwrap_or_default()
}

#[tokio::test]
async fn deleting_the_profile_a_shared_directory_core_took_leaves_it_and_its_file_direct_only() {
    let Some((dir, paths)) = home() else { return };
    let (mut process, source, config) = shared_dir_core(dir.path()).await;
    let outcome = delete_delivered(&paths, source).await;
    process.kill().await.unwrap();
    let port = Settings::load(&paths.settings_file())
        .unwrap()
        .core
        .mixed_port;
    assert_eq!(
        (outcome, file_rules(&config)),
        (
            (Ok(()), (direct_only(), port)),
            serde_yaml_ng::from_str("[\"MATCH,DIRECT\"]").unwrap()
        )
    );
}

#[tokio::test]
async fn settings_rebuild_the_direct_only_config_an_attached_core_took_on_a_delete() {
    let Some((dir, paths)) = home() else { return };
    let (mut process, source, _) = own_config_core(dir.path()).await;
    attach_with(&paths, source);
    let mut session = Session::start(paths.clone(), DesktopIntegration::Disabled)
        .await
        .unwrap();
    let profile = session.profiles().add_local("Local", PROFILE).unwrap();
    session.activate_profile(&profile.id).await.unwrap();
    session.remove_profile(&profile.id).await.unwrap();
    // A patch cannot move the unlock check port; a config of the app's can.
    let next = Settings {
        core: CoreSettings {
            unlock_port: free_port(),
            ..session.settings().core.clone()
        },
        ..session.settings().clone()
    };
    let saved = session
        .save_settings(next.clone())
        .await
        .map_err(|error| error.to_string());
    let after = running(&session).await;
    session.shutdown().await;
    process.kill().await.unwrap();
    assert_eq!(
        (
            saved,
            after,
            Settings::load(&paths.settings_file()).unwrap()
        ),
        (Ok(()), (direct_only(), next.core.mixed_port), next)
    );
}

#[tokio::test]
async fn deleting_an_active_profile_an_attached_core_never_took_leaves_its_own_config() {
    let Some((dir, paths)) = home() else { return };
    let (mut process, source, core) = own_config_core(dir.path()).await;
    attach_with(&paths, source);
    // The active profile is one mihomo rejects, so the core keeps its own config.
    let store = ProfileStore::open(paths.clone()).unwrap();
    let id = store.add_local("Broken", BROKEN).unwrap().id;
    store.set_active(&id).unwrap();
    let mut session = Session::start(paths, DesktopIntegration::Disabled)
        .await
        .unwrap();
    let before = core.configs().await.unwrap();
    let removed = session
        .remove_profile(&id)
        .await
        .map_err(|error| error.to_string());
    let after = core.configs().await.unwrap();
    session.shutdown().await;
    process.kill().await.unwrap();
    assert_eq!((removed, after), (Ok(()), before));
}
