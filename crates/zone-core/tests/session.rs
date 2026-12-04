//! The session against a real mihomo (`MIHOMO_BIN`, set by the devshell); skipped without it.
//! Desktop integration is always disabled here, so the real system proxy is never touched.
//! Setup failures should abort a test loudly, so test helpers may `unwrap`.
#![allow(clippy::unwrap_used)]

use std::{
    net::TcpListener,
    path::{Path, PathBuf},
    time::Duration,
};

use mihomo_client::{Client, Configs, Endpoint, LogLevel, Mode, Tun};
use tempfile::TempDir;
use zone_core::{
    AppPaths, AttachEndpoint, ConfigDelivery, CoreEvent, CoreSettings, CoreSource, CoreState,
    DesktopIntegration, Insertions, Overlay, ProfileStore, Session, SessionError, Settings, Switch,
    TunSettings, TunStack,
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
async fn an_active_profile_that_no_longer_builds_starts_the_last_good_config() {
    let Some((_dir, paths)) = home() else { return };
    let session = Session::start(paths.clone(), DesktopIntegration::Disabled)
        .await
        .unwrap();
    let profile = session.profiles().add_local("Local", PROFILE).unwrap();
    session.activate_profile(&profile.id).await.unwrap();
    let running = rule_targets(&session).await;
    let content = session.profiles().content_path(&profile.id).unwrap();
    session.shutdown().await;
    let overlay = paths
        .overlays_dir()
        .join(format!("{}.yaml", profile.id.as_str()));
    std::fs::create_dir_all(paths.overlays_dir()).unwrap();
    // Edits made outside the app: an overlay saved half-way, one with an unknown operation, and
    // a profile file that went missing.
    let breakages: [&dyn Fn(); 3] = [
        &|| std::fs::write(&overlay, "prepend: [\n").unwrap(),
        &|| std::fs::write(&overlay, "prepand: {}\n").unwrap(),
        &|| {
            std::fs::remove_file(&overlay).unwrap();
            std::fs::remove_file(&content).unwrap();
        },
    ];
    let mut outcomes = Vec::new();
    for breakage in breakages {
        breakage();
        let outcome = match Session::start(paths.clone(), DesktopIntegration::Disabled).await {
            Ok(session) => {
                let notice = session.subscribe().try_recv();
                let rules = rule_targets(&session).await;
                session.shutdown().await;
                Ok((
                    rules,
                    matches!(notice, Ok(CoreEvent::Notice { message })
                        if message.starts_with("The core runs the last config that worked")),
                ))
            }
            Err(error) => Err(error.to_string()),
        };
        outcomes.push(outcome);
    }
    assert_eq!(outcomes, vec![Ok((running, true)); 3]);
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

/// Run the devshell's mihomo on `config` with its home at `dir/service`, a unix controller and
/// `SAFE_PATHS` set to `safe`, and wait until its `/configs` shows `loaded`. Returns the process
/// and the controller's socket.
async fn run_core(
    dir: &Path,
    config: &Path,
    safe: &Path,
    loaded: impl Fn(&Configs) -> bool,
) -> (tokio::process::Child, PathBuf) {
    let binary = std::env::var_os("MIHOMO_BIN").map(PathBuf::from).unwrap();
    std::fs::create_dir_all(dir.join("service")).unwrap();
    let socket = dir.join("service.sock");
    let process = tokio::process::Command::new(binary)
        .arg("-d")
        .arg(dir.join("service"))
        .arg("-f")
        .arg(config)
        .arg("-ext-ctl-unix")
        .arg(&socket)
        .env("SAFE_PATHS", safe)
        .stdout(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let client = Client::new(Endpoint::Unix(socket.clone())).unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while !client.configs().await.is_ok_and(|configs| loaded(&configs)) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    (process, socket)
}

/// A mihomo run the way the NixOS service runs it: its own home, `config.yaml` in a shared
/// directory, a unix controller, and `SAFE_PATHS` set to `safe`. Returns the process, the source
/// that attaches to it, and its config file.
async fn service(dir: &Path, safe: &Path) -> (tokio::process::Child, CoreSource, PathBuf) {
    let shared = dir.join("shared");
    std::fs::create_dir_all(&shared).unwrap();
    let config = shared.join("config.yaml");
    std::fs::write(&config, SEED).unwrap();
    let (process, socket) = run_core(dir, &config, safe, |_| true).await;
    let source = CoreSource::Attach {
        endpoint: AttachEndpoint::Unix { path: socket },
        delivery: ConfigDelivery::SharedDir { path: shared },
    };
    (process, source, config)
}

/// A mihomo that runs a config of its own, the way the app finds a service it attaches to while
/// no profile is active, with TUN set up but off. Returns once that config is in place, with the
/// process, the source that attaches to it and a client of its own.
async fn own_config_core(dir: &Path) -> (tokio::process::Child, CoreSource, Client) {
    let port = free_port();
    let config = dir.join("own.yaml");
    std::fs::write(
        &config,
        format!(
            "mixed-port: {port}\nipv6: false\nlog-level: warning\ngeo-auto-update: false\n\
             tun:\n  enable: false\n  stack: system\nrules:\n  - MATCH,DIRECT\n"
        ),
    )
    .unwrap();
    // mihomo answers before it applies its config, and sets up TUN last.
    let (process, socket) = run_core(dir, &config, dir, |configs| {
        configs.mixed_port == port && configs.tun.stack == "System"
    })
    .await;
    let client = Client::new(Endpoint::Unix(socket.clone())).unwrap();
    let source = CoreSource::Attach {
        endpoint: AttachEndpoint::Unix { path: socket },
        delivery: ConfigDelivery::Payload,
    };
    (process, source, client)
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
async fn a_new_core_that_refuses_the_config_leaves_the_running_one_untouched() {
    use std::os::unix::fs::PermissionsExt as _;

    let Some((dir, paths)) = home() else { return };
    let mut session = Session::start(paths.clone(), DesktopIntegration::Disabled)
        .await
        .unwrap();
    let profile = session.profiles().add_local("Local", PROFILE).unwrap();
    session.activate_profile(&profile.id).await.unwrap();
    let before = session.settings().clone();
    // A core binary that refuses every config, `mihomo -t` included.
    let refusing = dir.path().join("refusing-mihomo");
    std::fs::write(&refusing, "#!/bin/sh\necho refused\nexit 1\n").unwrap();
    std::fs::set_permissions(&refusing, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut state = session.core_state();
    state.mark_unchanged();
    let outcome = session
        .save_settings(Settings {
            core: CoreSettings {
                source: CoreSource::Managed {
                    binary: Some(refusing),
                },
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
            // The running core never stopped.
            state.has_changed().map_err(|_| "the core it ran stopped"),
            rule_targets(&session).await,
        ),
        (
            true,
            before.clone(),
            before,
            Ok(false),
            vec![
                ("example.org".into(), "Pick".into()),
                (String::new(), "DIRECT".into())
            ],
        )
    );
    session.shutdown().await;
}

#[tokio::test]
async fn a_new_source_that_cannot_take_the_config_brings_the_previous_core_back() {
    let Some((dir, paths)) = home() else { return };
    let mut session = Session::start(paths.clone(), DesktopIntegration::Disabled)
        .await
        .unwrap();
    let profile = session.profiles().add_local("Local", PROFILE).unwrap();
    session.activate_profile(&profile.id).await.unwrap();
    let before = session.settings().clone();
    let running = rule_targets(&session).await;
    // A service whose shared directory is not in its SAFE_PATHS, so it refuses to reload from it.
    let (mut process, source, config) = service(dir.path(), &dir.path().join("elsewhere")).await;
    let outcome = session
        .save_settings(Settings {
            core: CoreSettings {
                source,
                ..before.core.clone()
            },
            ..before.clone()
        })
        .await;
    let state = session.core_state().borrow().clone();
    assert_eq!(
        (
            matches!(outcome, Err(SessionError::Core(_))),
            session.settings().clone(),
            Settings::load(&paths.settings_file()).unwrap(),
            matches!(state, CoreState::Running { .. }),
            rule_targets(&session).await,
            std::fs::read_to_string(&config).unwrap(),
        ),
        (true, before.clone(), before, true, running, SEED.to_owned())
    );
    session.shutdown().await;
    process.kill().await.unwrap();
}

#[tokio::test]
async fn an_attached_core_keeps_its_config_when_the_active_profile_no_longer_builds() {
    let Some((dir, paths)) = home() else { return };
    let (mut process, source, config) = service(dir.path(), &dir.path().join("shared")).await;
    attach_with(&paths, source);
    let session = Session::start(paths.clone(), DesktopIntegration::Disabled)
        .await
        .unwrap();
    let profile = session.profiles().add_local("Local", PROFILE).unwrap();
    session.activate_profile(&profile.id).await.unwrap();
    let delivered = std::fs::read_to_string(&config).unwrap();
    session.shutdown().await;
    std::fs::create_dir_all(paths.overlays_dir()).unwrap();
    std::fs::write(
        paths
            .overlays_dir()
            .join(format!("{}.yaml", profile.id.as_str())),
        "prepend: [\n",
    )
    .unwrap();
    let outcome = match Session::start(paths, DesktopIntegration::Disabled).await {
        Ok(session) => {
            let notice = session.subscribe().try_recv();
            session.shutdown().await;
            Ok(matches!(notice, Ok(CoreEvent::Notice { message })
                if message.starts_with("The core keeps the config it runs")))
        }
        Err(error) => Err(error.to_string()),
    };
    assert_eq!(
        (outcome, std::fs::read_to_string(&config).unwrap()),
        (Ok(true), delivered)
    );
    process.kill().await.unwrap();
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

#[tokio::test]
async fn settings_reach_an_attached_core_that_runs_its_own_config() {
    let Some((dir, paths)) = home() else { return };
    let (mut process, source, core) = own_config_core(dir.path()).await;
    attach_with(&paths, source);
    let mut session = Session::start(paths.clone(), DesktopIntegration::Disabled)
        .await
        .unwrap();
    let before = core.configs().await.unwrap();
    let current = session.settings().clone();
    let next = Settings {
        core: CoreSettings {
            mode: Mode::Global,
            mixed_port: free_port(),
            log_level: LogLevel::Debug,
            ipv6: true,
            tun: TunSettings {
                stack: TunStack::Gvisor,
                auto_route: false,
                auto_detect_interface: false,
                dns_hijack: vec!["tcp://any:53".into()],
                ..current.core.tun.clone()
            },
            ..current.core.clone()
        },
        ..current
    };
    let saved = session.save_settings(next.clone()).await;
    let after = core.configs().await.unwrap();
    eprintln!("/configs before: {before:?}\n/configs after:  {after:?}");
    assert_eq!(
        (
            saved.map_err(|error| error.to_string()),
            after,
            Settings::load(&paths.settings_file()).unwrap(),
        ),
        (
            Ok(()),
            Configs {
                mode: Mode::Global,
                mixed_port: next.core.mixed_port,
                log_level: LogLevel::Debug,
                ipv6: true,
                tun: Tun {
                    stack: "gVisor".into(),
                    auto_route: false,
                    auto_detect_interface: false,
                    dns_hijack: vec!["tcp://any:53".into()],
                    ..before.tun.clone()
                },
                ..before.clone()
            },
            next,
        )
    );
    session.shutdown().await;
    process.kill().await.unwrap();
}

#[tokio::test]
async fn the_system_proxy_points_at_the_port_an_attached_core_runs_its_own_config_on() {
    let Some((dir, paths)) = home() else { return };
    let (mut process, source, core) = own_config_core(dir.path()).await;
    // The app's own mixed port differs from the one in the core's config.
    attach_with(&paths, source);
    let mut session = Session::start(paths, DesktopIntegration::Disabled)
        .await
        .unwrap();
    let listening = core.configs().await.unwrap().mixed_port;
    // Without a desktop backend, turning the proxy on names the port it would have set.
    let outcome = session.set_system_proxy(Switch::On).await;
    assert_eq!(
        (
            outcome.map_err(|error| error.to_string()),
            session.settings().core.mixed_port == listening
        ),
        (
            Err(SessionError::NoDesktopProxy(listening).to_string()),
            false
        )
    );
    session.shutdown().await;
    process.kill().await.unwrap();
}

/// Save `change` of the current settings into a session attached to a core that runs its own
/// config, and return what came of it: the error, the session's settings and the saved ones as
/// they were before, and the core's `/configs` before and after.
async fn change_own_config(
    change: impl FnOnce(&mut CoreSettings),
) -> Option<(String, [Settings; 3], [Configs; 2])> {
    let (dir, paths) = home()?;
    let (mut process, source, core) = own_config_core(dir.path()).await;
    attach_with(&paths, source);
    let mut session = Session::start(paths.clone(), DesktopIntegration::Disabled)
        .await
        .unwrap();
    let before = core.configs().await.unwrap();
    let settings = session.settings().clone();
    let mut next = settings.clone();
    change(&mut next.core);
    let error = match session.save_settings(next).await {
        Ok(()) => "saved".to_owned(),
        Err(error) => error.to_string(),
    };
    let outcome = (
        error,
        [
            settings,
            session.settings().clone(),
            Settings::load(&paths.settings_file()).unwrap(),
        ],
        [before, core.configs().await.unwrap()],
    );
    session.shutdown().await;
    process.kill().await.unwrap();
    Some(outcome)
}

#[tokio::test]
async fn a_change_the_attached_core_cannot_apply_is_undone_and_not_kept() {
    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port();
    let Some((error, [settings, kept, saved], [before, after])) = change_own_config(|core| {
        core.mixed_port = port;
        core.log_level = LogLevel::Debug;
    })
    .await
    else {
        return;
    };
    assert_eq!(
        (error, [kept, saved], after),
        (
            "the attached core did not apply mixed-port; its log says why".to_owned(),
            [settings.clone(), settings],
            before,
        )
    );
}

#[tokio::test]
async fn tun_the_attached_core_cannot_open_fails_instead_of_showing_as_on() {
    // A core run as root could really open TUN and route this machine through it.
    if nix::unistd::geteuid().is_root() {
        eprintln!("running as root; skipping the TUN test");
        return;
    }
    let Some((error, [settings, kept, saved], [before, after])) =
        change_own_config(|core| core.tun.enable = true).await
    else {
        return;
    };
    assert_eq!(
        (error, [kept, saved], after),
        (
            "the attached core did not apply tun.enable; its log says why".to_owned(),
            [settings.clone(), settings],
            before,
        )
    );
}

#[tokio::test]
async fn settings_only_a_profile_carries_fail_on_an_attached_core_that_runs_its_own_config() {
    let Some((error, [settings, kept, saved], [before, after])) =
        change_own_config(|core| core.unlock_port = free_port()).await
    else {
        return;
    };
    assert_eq!(
        (error, [kept, saved], after),
        (
            "the attached core runs its own config, so the unlock check port cannot change while \
             it runs; activate a profile to change it"
                .to_owned(),
            [settings.clone(), settings],
            before,
        )
    );
}
