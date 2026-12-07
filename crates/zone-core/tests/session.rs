//! The session against a real mihomo (`MIHOMO_BIN`, set by the devshell); skipped without it.
//! Desktop integration is always disabled here, so the real system proxy is never touched.
//! Setup failures should abort a test loudly, so test helpers may `unwrap`.
#![allow(clippy::unwrap_used)]

mod support;

use std::{
    net::TcpListener,
    path::{Path, PathBuf},
};

use mihomo_client::{Configs, LogLevel, Mode, Tun};
use zone_core::{
    AttachEndpoint, ConfigDelivery, CoreEvent, CoreSettings, CoreSource, CoreState,
    DesktopIntegration, Insertions, Overlay, ProfileStore, ProxyAddress, Session, SessionError,
    Settings, Switch, TunSettings, TunStack, UnlockRoute,
};

use support::{attach_with, free_port, home, own_config_core, run_core};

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
    let mut session = Session::start(paths.clone(), DesktopIntegration::Disabled)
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
    let mut session = Session::start(paths, DesktopIntegration::Disabled)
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
            matches!(proxy, Err(SessionError::NoDesktopProxy(address)) if address == ProxyAddress::loopback(moved.core.mixed_port)),
        ),
        (Mode::Global, moved.core.mixed_port, moved, true)
    );
    session.shutdown().await;
}

#[tokio::test]
async fn a_mode_change_leaves_the_core_a_config_it_restarts_on() {
    let Some((_dir, paths)) = home() else { return };
    let mut session = Session::start(paths, DesktopIntegration::Disabled)
        .await
        .unwrap();
    let profile = session.profiles().add_local("Local", PROFILE).unwrap();
    session.activate_profile(&profile.id).await.unwrap();
    let running = rule_targets(&session).await;
    // An edit made outside the app, not reloaded yet: the core still runs the profile before it.
    session
        .profiles()
        .replace_content(&profile.id, BROKEN)
        .unwrap();
    let changed = session
        .set_mode(Mode::Global)
        .await
        .map_err(|error| error.to_string());
    let mut state = session.core_state();
    state.borrow_and_update();
    session.restart_core().await.unwrap();
    let restarted = tokio::time::timeout(std::time::Duration::from_secs(15), async {
        loop {
            state.changed().await.unwrap();
            match state.borrow_and_update().clone() {
                CoreState::Starting => {}
                settled => break settled,
            }
        }
    })
    .await
    .unwrap();
    let after = match restarted {
        CoreState::Running { .. } => Ok((
            session.client().configs().await.unwrap().mode,
            rule_targets(&session).await,
        )),
        other => Err(format!("{other:?}")),
    };
    session.shutdown().await;
    assert_eq!((changed, after), (Ok(()), Ok((Mode::Global, running))));
}

#[tokio::test]
async fn a_saved_profile_mihomo_now_rejects_starts_the_last_good_config() {
    let Some((_dir, paths)) = home() else { return };
    let mut session = Session::start(paths.clone(), DesktopIntegration::Disabled)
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
    let mut session = Session::start(paths.clone(), DesktopIntegration::Disabled)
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
async fn a_core_source_that_does_not_start_brings_back_the_config_the_previous_core_ran() {
    let Some((dir, paths)) = home() else { return };
    let mut session = Session::start(paths.clone(), DesktopIntegration::Disabled)
        .await
        .unwrap();
    let profile = session.profiles().add_local("Local", PROFILE).unwrap();
    session.activate_profile(&profile.id).await.unwrap();
    let before = session.settings().clone();
    let running = rule_targets(&session).await;
    // An edit made outside the app that nothing reloaded: the overlay opens a port another
    // program holds.
    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    std::fs::create_dir_all(paths.overlays_dir()).unwrap();
    std::fs::write(
        paths
            .overlays_dir()
            .join(format!("{}.yaml", profile.id.as_str())),
        format!(
            "override:\n  socks-port: {}\n",
            taken.local_addr().unwrap().port()
        ),
    )
    .unwrap();
    // A controller nothing answers on.
    let unreachable = CoreSource::Attach {
        endpoint: AttachEndpoint::Unix {
            path: dir.path().join("nobody.sock"),
        },
        delivery: ConfigDelivery::Payload,
    };
    let outcome = session
        .save_settings(Settings {
            core: CoreSettings {
                source: unreachable,
                ..before.core.clone()
            },
            ..before.clone()
        })
        .await
        .map_err(|error| error.to_string());
    let state = session.core_state().borrow().clone();
    let rules = match state {
        CoreState::Running { .. } => Ok(rule_targets(&session).await),
        other => Err(format!("{other:?}")),
    };
    let kept = [
        session.settings().clone(),
        Settings::load(&paths.settings_file()).unwrap(),
    ];
    session.shutdown().await;
    // The error is the new core's, not one of the previous core starting again.
    assert_eq!(
        (outcome, kept, rules),
        (
            Err("controller request failed: error sending request for url \
                 (http://localhost/version)"
                .to_owned()),
            [before.clone(), before],
            Ok(running)
        )
    );
}

#[tokio::test]
async fn an_attached_core_keeps_its_config_when_the_active_profile_no_longer_builds() {
    let Some((dir, paths)) = home() else { return };
    let (mut process, source, config) = service(dir.path(), &dir.path().join("shared")).await;
    attach_with(&paths, source);
    let mut session = Session::start(paths.clone(), DesktopIntegration::Disabled)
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
    let mut session = Session::start(paths, DesktopIntegration::Disabled)
        .await
        .unwrap();
    let broken = session.profiles().add_local("Broken", BROKEN).unwrap();
    // Refused by the core as it reloads: the app does not check a config an attached core takes.
    let outcome = session.activate_profile(&broken.id).await;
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
async fn an_attached_core_gets_its_config_file_back_when_the_reload_fails() {
    let Some((dir, paths)) = home() else { return };
    // The shared directory is not in SAFE_PATHS, so mihomo refuses to reload from it.
    let (mut process, source, config) = service(dir.path(), &dir.path().join("elsewhere")).await;
    attach_with(&paths, source);
    let mut session = Session::start(paths, DesktopIntegration::Disabled)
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
            Err(SessionError::NoDesktopProxy(ProxyAddress::loopback(listening)).to_string()),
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

/// The ports `session`'s checks go through: its mixed port, then the unlock checks' on each route.
async fn check_ports(session: &Session) -> [u16; 3] {
    [
        session.mixed_port().await.unwrap(),
        session
            .probe_address(UnlockRoute::CoreRouting)
            .await
            .unwrap()
            .port(),
        session
            .probe_address(UnlockRoute::ChosenNode)
            .await
            .unwrap()
            .port(),
    ]
}

#[tokio::test]
async fn checks_go_through_the_port_the_core_serves() {
    let Some((dir, paths)) = home() else { return };
    let (mut process, source, core) = own_config_core(dir.path()).await;
    attach_with(&paths, source);
    let mut session = Session::start(paths, DesktopIntegration::Disabled)
        .await
        .unwrap();
    let own_config = core.configs().await.unwrap().mixed_port;
    let on_its_own_config = check_ports(&session).await;
    // A profile's config opens the settings' ports.
    let profile = session.profiles().add_local("Local", PROFILE).unwrap();
    session.activate_profile(&profile.id).await.unwrap();
    let on_a_profile = check_ports(&session).await;
    let settings = session.settings().core.clone();
    session.shutdown().await;
    process.kill().await.unwrap();
    assert_eq!(
        (
            own_config == settings.mixed_port,
            on_its_own_config,
            on_a_profile
        ),
        (
            false,
            [own_config, own_config, settings.unlock_port],
            [
                settings.mixed_port,
                settings.mixed_port,
                settings.unlock_port
            ],
        )
    );
}

/// A profile whose provider file is in the attached core's own home: the core checks the path
/// against its own files as it reloads, and the app does not check it against its own home first,
/// where it would be refused as outside it.
#[tokio::test]
async fn an_attached_core_checks_a_profiles_paths_against_its_own_home() {
    let Some((_dir, paths)) = home() else { return };
    let service = tempfile::tempdir().unwrap();
    let (mut process, source, core) = own_config_core(service.path()).await;
    attach_with(&paths, source);
    let nodes = service.path().join("service").join("nodes.yaml");
    std::fs::write(&nodes, "proxies:\n  - { name: from-file, type: direct }\n").unwrap();
    let profile = format!(
        "proxy-providers:\n  file:\n    type: file\n    path: {}\n\
         proxies:\n  - {{ name: local, type: direct }}\nrules:\n  - MATCH,DIRECT\n",
        nodes.display()
    );
    let mut session = Session::start(paths, DesktopIntegration::Disabled)
        .await
        .unwrap();
    let id = session.profiles().add_local("Files", &profile).unwrap().id;
    let activated = session
        .activate_profile(&id)
        .await
        .map_err(|error| error.to_string());
    let has_file_provider = core
        .proxy_providers()
        .await
        .map(|providers| providers.contains_key("file"))
        .unwrap_or(false);
    session.shutdown().await;
    process.kill().await.unwrap();
    assert_eq!((activated, has_file_provider), (Ok(()), true));
}
