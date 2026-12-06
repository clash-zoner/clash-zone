//! The session and the desktop's system proxy. The desktop is GNOME's backend on a throwaway
//! gsettings keyfile (`GSETTINGS_BACKEND=keyfile` under a temp `XDG_CONFIG_HOME`), never the
//! user's own settings; `gsettings` and the proxy schema come from the devshell. The tests that
//! run a core also need `MIHOMO_BIN`, set by the devshell, and are skipped without it.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used)]

mod desktop;
mod support;

use std::{
    net::TcpListener,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

use mihomo_client::LogLevel;
use zone_core::{
    AppPaths, AttachEndpoint, ConfigDelivery, CoreSettings, CoreSource, Critical, DesktopProxy,
    DesktopSnapshot, FetchRoute, GnomeProxy, GnomeSetting, GnomeSnapshot, ManualProxy,
    ProcessRunner, ProfileId, ProfileName, ProfileSettings, ProfileStore, ProxyAddress, Session,
    SessionError, Settings, Switch, SystemProxy, enable_system_proxy,
};

use desktop::{keyfile_desktop, on_desktop, proxy_on};
use support::{attach_with, free_port, home, own_config_core, run_core};

const PROFILE: &str = "proxies:\n  - { name: local, type: direct }\nrules:\n  - MATCH,DIRECT\n";

/// [`keyfile_desktop`] through a `gsettings` in `bin` that refuses every call the shell condition
/// `refuses` holds for, with the call's arguments in `$*`, as a desktop that fails part way
/// through pointing its proxy does.
fn refusing_desktop(config_home: &Path, bin: &Path, refuses: &str) -> DesktopProxy {
    use std::os::unix::fs::PermissionsExt as _;

    let path = std::env::var_os("PATH").unwrap();
    let real = std::env::split_paths(&path)
        .map(|dir| dir.join("gsettings"))
        .find(|candidate| candidate.is_file())
        .unwrap();
    let script = bin.join("gsettings");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nif {refuses}; then echo refused >&2; exit 1; fi\nexec {} \"$@\"\n",
            real.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path =
        std::env::join_paths(std::iter::once(bin.to_owned()).chain(std::env::split_paths(&path)))
            .unwrap();
    DesktopProxy::Gnome(GnomeProxy::new(ProcessRunner::with_env([
        ("GSETTINGS_BACKEND", "keyfile".to_owned()),
        ("XDG_CONFIG_HOME", config_home.display().to_string()),
        ("PATH", path.to_string_lossy().into_owned()),
    ])))
}

/// What the desktop holds while the proxy points at `port` on this machine's loopback.
fn pointed_at(port: u16) -> DesktopSnapshot {
    desktop::pointed_at("127.0.0.1", port)
}

#[tokio::test]
async fn the_system_proxy_follows_a_new_core_source_to_the_port_it_serves() {
    let Some((dir, paths)) = home() else { return };
    proxy_on(&paths);
    let config_home = tempfile::tempdir().unwrap();
    let desktop = keyfile_desktop(config_home.path());
    let mut session = Session::start(paths, on_desktop(&desktop, config_home.path()))
        .await
        .unwrap();
    let managed = desktop.snapshot().await.unwrap();
    // The settings' mixed port stays; the new core runs its own config on another one.
    let (mut process, source, core) = own_config_core(dir.path()).await;
    let next = Settings {
        core: CoreSettings {
            source,
            ..session.settings().core.clone()
        },
        ..session.settings().clone()
    };
    let saved = session
        .save_settings(next)
        .await
        .map_err(|error| error.to_string());
    let attached = desktop.snapshot().await.unwrap();
    let ports = (
        session.settings().core.mixed_port,
        core.configs().await.unwrap().mixed_port,
    );
    session.shutdown().await;
    process.kill().await.unwrap();
    assert_eq!(
        (saved, managed, attached),
        (Ok(()), pointed_at(ports.0), pointed_at(ports.1))
    );
}

#[tokio::test]
async fn the_desktop_gets_its_own_proxy_back_when_the_new_core_source_has_no_mixed_port() {
    let Some((dir, paths)) = home() else { return };
    proxy_on(&paths);
    let config_home = tempfile::tempdir().unwrap();
    let desktop = keyfile_desktop(config_home.path());
    let users_own = desktop.snapshot().await.unwrap();
    let mut session = Session::start(paths.clone(), on_desktop(&desktop, config_home.path()))
        .await
        .unwrap();
    let managed = (session.system_proxy(), desktop.snapshot().await.unwrap());
    // A core that runs a config of its own with no mixed port, while no profile is active.
    let config = dir.path().join("portless.yaml");
    std::fs::write(
        &config,
        "ipv6: false\nlog-level: warning\ngeo-auto-update: false\n\
         tun:\n  enable: false\n  stack: system\nrules:\n  - MATCH,DIRECT\n",
    )
    .unwrap();
    let (mut process, socket) = run_core(dir.path(), &config, dir.path(), |configs| {
        configs.mixed_port == 0 && configs.tun.stack == "System"
    })
    .await;
    let next = Settings {
        core: CoreSettings {
            source: CoreSource::Attach {
                endpoint: AttachEndpoint::Unix { path: socket },
                delivery: ConfigDelivery::Payload,
            },
            ..session.settings().core.clone()
        },
        ..session.settings().clone()
    };
    let managed_port = session.settings().core.mixed_port;
    let saved = session
        .save_settings(next)
        .await
        .map_err(|error| error.to_string());
    let attached = (
        session.system_proxy(),
        desktop.snapshot().await.unwrap(),
        paths.sysproxy_restore_file().exists(),
    );
    session.shutdown().await;
    process.kill().await.unwrap();
    assert_eq!(
        (managed, saved, attached),
        (
            (Switch::On, pointed_at(managed_port)),
            Err("the core serves no mixed port this machine can reach, so the system proxy was turned off".to_owned()),
            (Switch::Off, users_own, false),
        )
    );
}

#[tokio::test]
async fn the_system_proxy_follows_an_attached_core_onto_the_first_profile_it_runs() {
    let Some((dir, paths)) = home() else { return };
    let (mut process, source, core) = own_config_core(dir.path()).await;
    attach_with(&paths, source);
    proxy_on(&paths);
    let config_home = tempfile::tempdir().unwrap();
    let desktop = keyfile_desktop(config_home.path());
    let mut session = Session::start(paths, on_desktop(&desktop, config_home.path()))
        .await
        .unwrap();
    let own_port = core.configs().await.unwrap().mixed_port;
    let on_its_own_config = desktop.snapshot().await.unwrap();
    // The profile's config opens the settings' mixed port in place of the core's own.
    let id = session.profiles().add_local("Local", PROFILE).unwrap().id;
    let activated = session
        .activate_profile(&id)
        .await
        .map_err(|error| error.to_string());
    let on_the_profile = (
        core.configs().await.unwrap().mixed_port,
        desktop.snapshot().await.unwrap(),
    );
    let settings_port = session.settings().core.mixed_port;
    session.shutdown().await;
    process.kill().await.unwrap();
    assert_eq!(
        (activated, on_its_own_config, on_the_profile),
        (
            Ok(()),
            pointed_at(own_port),
            (settings_port, pointed_at(settings_port))
        )
    );
}

/// A subscription on a loopback port that serves what `body` holds at each request; returns its
/// URL and the task that serves it.
async fn subscription(body: Arc<Mutex<String>>) -> (String, tokio::task::JoinHandle<()>) {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/sub.yaml", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0_u8; 4096];
            let _ = stream.read(&mut request).await;
            let body = body.lock().unwrap().clone();
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/yaml\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(reply.as_bytes()).await;
        }
    });
    (url, task)
}

#[tokio::test]
async fn the_system_proxy_follows_the_core_when_an_update_of_the_active_profile_moves_it() {
    let Some((dir, paths)) = home() else { return };
    let (mut process, source, core) = own_config_core(dir.path()).await;
    attach_with(&paths, source);
    proxy_on(&paths);
    // A subscription mihomo rejects at first: its rule names a proxy that does not exist.
    let body = Arc::new(Mutex::new(
        "proxies:\n  - { name: only, type: direct }\nrules:\n  - MATCH,Missing\n".to_owned(),
    ));
    let (url, server) = subscription(body.clone()).await;
    let store = ProfileStore::open(paths.clone()).unwrap();
    let id = store
        .import_remote(
            &url,
            ProfileName::Announced,
            &ProfileSettings::default(),
            FetchRoute::Direct,
        )
        .await
        .unwrap()
        .id;
    store.set_active(&id).unwrap();
    let config_home = tempfile::tempdir().unwrap();
    let desktop = keyfile_desktop(config_home.path());
    // The active profile does not reach the core, which keeps its own config and port.
    let mut session = Session::start(paths, on_desktop(&desktop, config_home.path()))
        .await
        .unwrap();
    let own_port = core.configs().await.unwrap().mixed_port;
    let before = desktop.snapshot().await.unwrap();
    // The provider fixes the subscription; its config opens the settings' mixed port.
    *body.lock().unwrap() = PROFILE.to_owned();
    let updated = session
        .update_profile(&id, &Critical::default())
        .await
        .map(|profile| profile.id)
        .map_err(|error| error.to_string());
    let after = (
        core.configs().await.unwrap().mixed_port,
        desktop.snapshot().await.unwrap(),
    );
    let settings_port = session.settings().core.mixed_port;
    session.shutdown().await;
    server.abort();
    process.kill().await.unwrap();
    assert_eq!(
        (before, updated, after),
        (
            pointed_at(own_port),
            Ok(id),
            (settings_port, pointed_at(settings_port))
        )
    );
}

#[tokio::test]
async fn the_system_proxy_follows_the_core_when_a_reload_after_an_edit_moves_it() {
    let Some((dir, paths)) = home() else { return };
    let (mut process, source, core) = own_config_core(dir.path()).await;
    attach_with(&paths, source);
    proxy_on(&paths);
    // The active profile is one mihomo rejects: its rule names a proxy that does not exist.
    let store = ProfileStore::open(paths.clone()).unwrap();
    let id = store
        .add_local(
            "Local",
            "proxies:\n  - { name: only, type: direct }\nrules:\n  - MATCH,Missing\n",
        )
        .unwrap()
        .id;
    store.set_active(&id).unwrap();
    let config_home = tempfile::tempdir().unwrap();
    let desktop = keyfile_desktop(config_home.path());
    // The active profile does not reach the core, which keeps its own config and port.
    let mut session = Session::start(paths, on_desktop(&desktop, config_home.path()))
        .await
        .unwrap();
    let own_port = core.configs().await.unwrap().mixed_port;
    let before = desktop.snapshot().await.unwrap();
    // The user fixes the profile in an editor and reloads; its config opens the settings' port.
    store.replace_content(&id, PROFILE).unwrap();
    let reloaded = session
        .reload_config()
        .await
        .map_err(|error| error.to_string());
    let after = (
        core.configs().await.unwrap().mixed_port,
        desktop.snapshot().await.unwrap(),
    );
    let settings_port = session.settings().core.mixed_port;
    session.shutdown().await;
    process.kill().await.unwrap();
    assert_eq!(
        (before, reloaded, after),
        (
            pointed_at(own_port),
            Ok(()),
            (settings_port, pointed_at(settings_port))
        )
    );
}

/// A session attached to a core that runs its own config, with the system proxy on, after
/// `change` hands the core its first profile's config: one that moves the mixed port to the
/// settings' one and then does not open a socks port another program holds. When `active` is
/// given, the profile starts active with that content, which the core keeps its own config over.
///
/// Returns the desktop before `change`, its error, the core's mixed port and the desktop after;
/// then the core's own port, the settings' one and the socks port.
async fn after_a_first_config_that_partly_opened(
    active: Option<&str>,
    change: impl AsyncFnOnce(&mut Session, &ProfileId) -> Result<(), SessionError>,
) -> Option<((DesktopSnapshot, String, u16, DesktopSnapshot), [u16; 3])> {
    let (dir, paths) = home()?;
    let (mut process, source, core) = own_config_core(dir.path()).await;
    attach_with(&paths, source);
    proxy_on(&paths);
    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    let socks = taken.local_addr().unwrap().port();
    let store = ProfileStore::open(paths.clone()).unwrap();
    let id = store.add_local("Local", PROFILE).unwrap().id;
    if let Some(content) = active {
        store.replace_content(&id, content).unwrap();
        store.set_active(&id).unwrap();
    }
    let config_home = tempfile::tempdir().unwrap();
    let desktop = keyfile_desktop(config_home.path());
    let mut session = Session::start(paths.clone(), on_desktop(&desktop, config_home.path()))
        .await
        .unwrap();
    let own_port = core.configs().await.unwrap().mixed_port;
    let before = desktop.snapshot().await.unwrap();
    // Edits made outside the app: the profile mihomo takes, with an overlay that opens a socks
    // port another program holds.
    store.replace_content(&id, PROFILE).unwrap();
    std::fs::create_dir_all(paths.overlays_dir()).unwrap();
    std::fs::write(
        paths.overlays_dir().join(format!("{}.yaml", id.as_str())),
        format!("override:\n  socks-port: {socks}\n"),
    )
    .unwrap();
    let error = match change(&mut session, &id).await {
        Ok(()) => "changed".to_owned(),
        Err(error) => error.to_string(),
    };
    let after = (
        core.configs().await.unwrap().mixed_port,
        desktop.snapshot().await.unwrap(),
    );
    let settings_port = session.settings().core.mixed_port;
    session.shutdown().await;
    process.kill().await.unwrap();
    Some((
        (before, error, after.0, after.1),
        [own_port, settings_port, socks],
    ))
}

#[tokio::test]
async fn the_system_proxy_follows_the_core_when_an_activation_that_failed_moved_it() {
    let Some((outcome, [own_port, settings_port, socks])) =
        after_a_first_config_that_partly_opened(None, async |session, id| {
            session.activate_profile(id).await
        })
        .await
    else {
        return;
    };
    assert_eq!(
        outcome,
        (
            pointed_at(own_port),
            format!("the core did not open socks-port {socks}; its log says why"),
            settings_port,
            pointed_at(settings_port)
        )
    );
}

#[tokio::test]
async fn the_system_proxy_follows_the_core_when_a_settings_change_that_failed_moved_it() {
    // The active profile does not reach the core at the start: mihomo rejects it. The user then
    // fixes it in an editor, and changes a setting before reloading.
    let broken = "proxies:\n  - { name: only, type: direct }\nrules:\n  - MATCH,Missing\n";
    let Some((outcome, [own_port, settings_port, socks])) =
        after_a_first_config_that_partly_opened(Some(broken), async |session, _| {
            let next = Settings {
                core: CoreSettings {
                    log_level: LogLevel::Debug,
                    ..session.settings().core.clone()
                },
                ..session.settings().clone()
            };
            session.save_settings(next).await
        })
        .await
    else {
        return;
    };
    assert_eq!(
        outcome,
        (
            pointed_at(own_port),
            format!("the core did not open socks-port {socks}; its log says why"),
            settings_port,
            pointed_at(settings_port)
        )
    );
}

#[tokio::test]
async fn the_system_proxy_follows_the_core_when_the_previous_settings_cannot_be_written_back() {
    use std::os::unix::fs::PermissionsExt as _;

    // Root writes into a directory without write permission.
    if nix::unistd::geteuid().is_root() {
        eprintln!("running as root; skipping the settings write test");
        return;
    }
    let broken = "proxies:\n  - { name: only, type: direct }\nrules:\n  - MATCH,Missing\n";
    let Some((outcome, [own_port, settings_port, _])) =
        after_a_first_config_that_partly_opened(Some(broken), async |session, _| {
            // Once the new settings are saved, the home turns read-only, so the old ones cannot
            // be written back when the core does not take the new ones.
            let (file, home) = (
                session.paths().settings_file(),
                session.paths().home().to_owned(),
            );
            let saved = std::fs::read(&file).unwrap();
            let watcher = std::thread::spawn({
                let home = home.clone();
                move || {
                    let deadline = std::time::Instant::now() + Duration::from_secs(10);
                    while std::fs::read(&file).unwrap_or_default() == saved
                        && std::time::Instant::now() < deadline
                    {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o500))
                        .unwrap();
                }
            });
            let next = Settings {
                core: CoreSettings {
                    log_level: LogLevel::Debug,
                    ..session.settings().core.clone()
                },
                ..session.settings().clone()
            };
            let saved = session.save_settings(next).await;
            watcher.join().unwrap();
            std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).unwrap();
            saved
        })
        .await
    else {
        return;
    };
    assert_eq!(
        outcome,
        (
            pointed_at(own_port),
            "settings file I/O failed: Permission denied (os error 13)".to_owned(),
            settings_port,
            pointed_at(settings_port)
        )
    );
}

/// Restart an attached core that took the active profile as a payload, with the system proxy on.
/// The profile's content is `edit` by then, saved and not reloaded, and `then` runs on the session
/// once the core answers with a mixed port again.
///
/// Returns what the restart came to, the core's mixed port and the desktop after it, and what
/// `then` came to; then the core's own port and the settings' one.
async fn restart_on_a_profile<T>(
    edit: &str,
    then: impl AsyncFnOnce(&mut Session) -> T,
) -> Option<((Result<(), String>, u16, DesktopSnapshot, T), [u16; 2])> {
    let (dir, paths) = home()?;
    let (mut process, source, core) = own_config_core(dir.path()).await;
    attach_with(&paths, source);
    proxy_on(&paths);
    let config_home = tempfile::tempdir().unwrap();
    let desktop = keyfile_desktop(config_home.path());
    let mut session = Session::start(paths, on_desktop(&desktop, config_home.path()))
        .await
        .unwrap();
    let own_port = core.configs().await.unwrap().mixed_port;
    let id = session.profiles().add_local("Local", PROFILE).unwrap().id;
    session.activate_profile(&id).await.unwrap();
    session.profiles().replace_content(&id, edit).unwrap();
    let restarted = session
        .restart_core()
        .await
        .map_err(|error| error.to_string());
    let port = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match core.configs().await {
                Ok(configs) if configs.mixed_port != 0 => break configs.mixed_port,
                Ok(_) | Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
            }
        }
    })
    .await
    .unwrap();
    let after = desktop.snapshot().await.unwrap();
    let settings_port = session.settings().core.mixed_port;
    let then = then(&mut session).await;
    session.shutdown().await;
    process.kill().await.unwrap();
    Some(((restarted, port, after, then), [own_port, settings_port]))
}

#[tokio::test]
async fn a_restarted_attached_core_gets_the_active_profile_again() {
    let Some((outcome, [_, settings_port])) = restart_on_a_profile(PROFILE, async |_| ()).await
    else {
        return;
    };
    assert_eq!(
        outcome,
        (Ok(()), settings_port, pointed_at(settings_port), ())
    );
}

#[tokio::test]
async fn a_restarted_attached_core_that_cannot_have_the_profile_is_followed_on_its_own_config() {
    // The profile was edited outside the app since the core took it, and mihomo rejects it now.
    let broken = "proxies:\n  - { name: only, type: direct }\nrules:\n  - MATCH,Missing\n";
    let Some(((restarted, port, after, reloaded), [own_port, settings_port])) =
        restart_on_a_profile(broken, async |session| {
            // The user fixes it while another program holds the settings' mixed port. The core
            // runs its own config, which the app has no copy of, so the reload checks every port
            // the profile's config opens.
            let id = session.profiles().active().unwrap().id;
            session.profiles().replace_content(&id, PROFILE).unwrap();
            let port = session.settings().core.mixed_port;
            let _taken = TcpListener::bind(("127.0.0.1", port)).unwrap();
            session
                .reload_config()
                .await
                .map_err(|error| error.to_string())
        })
        .await
    else {
        return;
    };
    assert_eq!(
        (
            // Refused by the core as it took it: the app does not check what an attached core takes.
            restarted.map_err(|error| error.starts_with("the core did not accept the change")),
            port,
            after,
            reloaded
        ),
        (
            Err(true),
            own_port,
            pointed_at(own_port),
            Err(format!(
                "the core did not open mixed-port {settings_port}; its log says why"
            ))
        )
    );
}

#[tokio::test]
async fn a_re_point_the_desktop_refuses_reports_the_proxy_as_the_desktop_has_it() {
    let Some((_dir, paths)) = home() else { return };
    proxy_on(&paths);
    let (config_home, bin) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let users_own = keyfile_desktop(config_home.path())
        .snapshot()
        .await
        .unwrap();
    let refused = free_port();
    let desktop = refusing_desktop(
        config_home.path(),
        bin.path(),
        &format!("case \"$*\" in *\" port {refused}\") true;; *) false;; esac"),
    );
    let mut session = Session::start(paths.clone(), on_desktop(&desktop, config_home.path()))
        .await
        .unwrap();
    let first = session.settings().core.mixed_port;
    let on = (session.system_proxy(), desktop.snapshot().await.unwrap());
    // The core moves to the new port; the desktop refuses to follow it there.
    let next = Settings {
        core: CoreSettings {
            mixed_port: refused,
            ..session.settings().core.clone()
        },
        ..session.settings().clone()
    };
    let saved = session
        .save_settings(next)
        .await
        .map_err(|error| error.to_string());
    let after = (
        session.system_proxy(),
        desktop.snapshot().await.unwrap(),
        paths.sysproxy_restore_file().exists(),
    );
    session.shutdown().await;
    assert_eq!(
        (on, saved, after),
        (
            (Switch::On, pointed_at(first)),
            Err(format!(
                "`gsettings set org.gnome.system.proxy.http port {refused}` failed (exit status: \
                 1): refused"
            )),
            (Switch::Off, users_own, false),
        )
    );
}

#[tokio::test]
async fn quitting_restores_what_a_first_enable_left_when_its_rollback_failed() {
    let Some((_dir, paths)) = home() else { return };
    proxy_on(&paths);
    let (config_home, bin) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let users_own = keyfile_desktop(config_home.path())
        .snapshot()
        .await
        .unwrap();
    // While `broken` is there the desktop takes the proxy's host and refuses every other write,
    // those of the rollback too.
    let broken = bin.path().join("broken");
    std::fs::write(&broken, "").unwrap();
    let desktop = refusing_desktop(
        config_home.path(),
        bin.path(),
        &format!(
            "[ -e '{}' ] && case \"$*\" in \"set \"*\"'127.0.0.1'\") false;; \"set \"*) true;; \
             *) false;; esac",
            broken.display()
        ),
    );
    let session = Session::start(paths.clone(), on_desktop(&desktop, config_home.path()))
        .await
        .unwrap();
    let started = (
        session.system_proxy(),
        desktop.snapshot().await.unwrap(),
        paths.sysproxy_restore_file().exists(),
    );
    // The desktop's tools work again by the time the app quits.
    std::fs::remove_file(&broken).unwrap();
    session.shutdown().await;
    let quit = (
        desktop.snapshot().await.unwrap(),
        paths.sysproxy_restore_file().exists(),
    );
    let DesktopSnapshot::Gnome(own) = &users_own else {
        unreachable!("the keyfile desktop is GNOME's")
    };
    let host_only = DesktopSnapshot::Gnome(GnomeSnapshot {
        settings: own
            .settings
            .iter()
            .cloned()
            .map(|setting| {
                match setting.schema == "org.gnome.system.proxy.http" && setting.key == "host" {
                    true => GnomeSetting {
                        value: "'127.0.0.1'".to_owned(),
                        ..setting
                    },
                    false => setting,
                }
            })
            .collect(),
    });
    assert_eq!(
        (started, quit),
        ((Switch::Off, host_only, true), (users_own, false))
    );
}

#[tokio::test]
async fn a_proxy_a_crash_left_on_is_restored_when_the_settings_or_profiles_do_not_load() {
    let untouched = tempfile::tempdir().unwrap();
    let users_own = keyfile_desktop(untouched.path()).snapshot().await.unwrap();
    // Both files broken, then only the profiles, so each load in turn is the one that fails.
    let breakages: [fn(&AppPaths); 2] = [
        |paths| {
            std::fs::write(paths.settings_file(), "core = = broken\n").unwrap();
            std::fs::write(paths.profiles_index(), "[[profiles\n").unwrap();
        },
        |paths| {
            Settings::default().save(&paths.settings_file()).unwrap();
            std::fs::write(paths.profiles_index(), "[[profiles\n").unwrap();
        },
    ];
    let mut outcomes = Vec::new();
    for breakage in breakages {
        let (config_home, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (desktop, paths) = (
            keyfile_desktop(config_home.path()),
            AppPaths::at(home.path()),
        );
        // The run that crashed had turned the proxy on.
        let proxy = ManualProxy {
            address: ProxyAddress::loopback(7890),
            bypass: vec![],
        };
        enable_system_proxy(&paths, &desktop, &proxy).await.unwrap();
        breakage(&paths);
        let failed =
            match Session::start(paths.clone(), on_desktop(&desktop, config_home.path())).await {
                Ok(session) => {
                    session.shutdown().await;
                    "nothing"
                }
                Err(SessionError::Settings(_)) => "settings",
                Err(SessionError::Profile(_)) => "profiles",
                Err(other) => panic!("start failed on something else: {other}"),
            };
        outcomes.push((
            failed,
            desktop.snapshot().await.unwrap(),
            paths.sysproxy_restore_file().exists(),
        ));
    }
    assert_eq!(
        outcomes,
        ["settings", "profiles"].map(|failed| (failed, users_own.clone(), false))
    );
}

/// Two homes on one desktop: the second is refused while the first holds the proxy, takes it
/// once the first is done, and the desktop gets its own settings back after both quit, not the
/// first one's address the second would have saved as the desktop's own.
#[tokio::test]
async fn one_home_at_a_time_holds_the_desktops_proxy() {
    let (Some((_first_dir, first)), Some((_second_dir, second))) = (home(), home()) else {
        return;
    };
    [&first, &second].into_iter().for_each(proxy_on);
    let config_home = tempfile::tempdir().unwrap();
    let desktop = keyfile_desktop(config_home.path());
    let users_own = desktop.snapshot().await.unwrap();
    let start =
        |paths: &AppPaths| Session::start(paths.clone(), on_desktop(&desktop, config_home.path()));
    let holder = start(&first).await.unwrap();
    let mut refused = start(&second).await.unwrap();
    let while_held = (
        refused.system_proxy(),
        refused
            .set_system_proxy(Switch::On)
            .await
            .map_err(|error| error.to_string()),
        desktop.snapshot().await.unwrap(),
    );
    holder.shutdown().await;
    let taken_over = refused
        .set_system_proxy(Switch::On)
        .await
        .map(|()| refused.system_proxy())
        .map_err(|error| error.to_string());
    let second_port = refused.settings().core.mixed_port;
    let while_second_holds = desktop.snapshot().await.unwrap();
    refused.shutdown().await;
    assert_eq!(
        (
            while_held,
            taken_over,
            while_second_holds,
            desktop.snapshot().await.unwrap()
        ),
        (
            (
                Switch::Off,
                Err(format!(
                    "the system proxy is held by clash-zone running from {}: turn it off there \
                     first",
                    first.home().display()
                )),
                pointed_at(
                    Settings::load(&first.settings_file())
                        .unwrap()
                        .core
                        .mixed_port
                ),
            ),
            Ok(Switch::On),
            pointed_at(second_port),
            users_own
        )
    );
}

/// A home killed with the proxy on leaves the desktop pointing at its core and its restore file
/// behind. The next home to take the proxy puts that back first, so quitting it gives the desktop
/// its own settings, not the dead core's address.
#[tokio::test]
async fn the_next_home_puts_back_what_a_killed_one_left() {
    let (Some((_first_dir, first)), Some((_second_dir, second))) = (home(), home()) else {
        return;
    };
    [&first, &second].into_iter().for_each(proxy_on);
    let config_home = tempfile::tempdir().unwrap();
    let desktop = keyfile_desktop(config_home.path());
    let users_own = desktop.snapshot().await.unwrap();
    let start =
        |paths: &AppPaths| Session::start(paths.clone(), on_desktop(&desktop, config_home.path()));
    // Dropped without a shutdown, as a kill leaves it: its lock goes with it, nothing is put back.
    drop(start(&first).await.unwrap());
    let left = desktop.snapshot().await.unwrap();
    let next = start(&second).await.unwrap();
    let next_port = next.settings().core.mixed_port;
    let while_next_holds = desktop.snapshot().await.unwrap();
    next.shutdown().await;
    assert_eq!(
        (
            left == users_own,
            first.sysproxy_restore_file().exists(),
            while_next_holds,
            desktop.snapshot().await.unwrap()
        ),
        (false, false, pointed_at(next_port), users_own)
    );
}
