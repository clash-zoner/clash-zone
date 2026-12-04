//! The window hears where the system proxy is after every profile change that points it again,
//! also when the desktop refuses. The core is the devshell's mihomo (`MIHOMO_BIN`; skipped
//! without it), attached while it runs a config of its own; the desktop is GNOME's proxy on a
//! throwaway gsettings keyfile, never the user's own settings.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use mihomo_client::{Client, Endpoint};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::TcpListener,
};
use zone_core::{
    AppPaths, AttachEndpoint, ConfigDelivery, CoreSettings, CoreSource, DesktopIntegration,
    DesktopProxy, GnomeProxy, ProcessRunner, ProfileStore, Settings, Switch, SystemProxy as _,
    SystemProxySettings,
};

use super::{free_port, start_with};
use crate::{
    bridge::{Command, Event, stop::Lifecycle},
    store::Store,
};

/// A profile whose config opens the settings' mixed port.
const PROFILE: &str = "proxies:\n  - { name: local, type: direct }\nrules:\n  - MATCH,DIRECT\n";

/// A profile mihomo rejects: its rule names a proxy that does not exist.
const BROKEN: &str = "proxies:\n  - { name: only, type: direct }\nrules:\n  - MATCH,Missing\n";

/// How the core comes to run [`PROFILE`] after it kept its own config because the active profile
/// was [`BROKEN`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    /// The user picks it in place of the broken one.
    Activate,
    /// The user fixes the active profile in an editor and reloads.
    Reload,
    /// The active profile is a subscription that is due, and its provider serves it fixed.
    ScheduledUpdate,
}

/// GNOME's proxy backend on a keyfile under `config_home`, through a `gsettings` in `bin` that
/// refuses to set any port to `refused`.
fn refusing_desktop(config_home: &Path, bin: &Path, refused: u16) -> DesktopProxy {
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
            "#!/bin/sh\ncase \"$*\" in *\" port {refused}\") echo refused >&2; exit 1;; esac\n\
             exec {} \"$@\"\n",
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

/// mihomo on a config of its own in `dir`, with a unix controller; returns once that config is
/// in place, with the process and its socket.
async fn own_config_core(binary: &Path, dir: &Path) -> (tokio::process::Child, PathBuf) {
    let port = free_port();
    let config = dir.join("own.yaml");
    std::fs::write(
        &config,
        format!(
            "mixed-port: {port}\nipv6: false\nlog-level: warning\ngeo-auto-update: false\n\
             rules:\n  - MATCH,DIRECT\n"
        ),
    )
    .unwrap();
    std::fs::create_dir_all(dir.join("service")).unwrap();
    let socket = dir.join("service.sock");
    let process = tokio::process::Command::new(binary)
        .arg("-d")
        .arg(dir.join("service"))
        .arg("-f")
        .arg(&config)
        .arg("-ext-ctl-unix")
        .arg(&socket)
        .stdout(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let client = Client::new(Endpoint::Unix(socket.clone())).unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while !client
            .configs()
            .await
            .is_ok_and(|configs| configs.mixed_port == port)
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    (process, socket)
}

/// A subscription provider that serves [`PROFILE`]; returns its URL and the task that serves it.
async fn provider() -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/sub", listener.local_addr().unwrap());
    let serving = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut request = [0; 4096];
            let _ = stream.read(&mut request).await;
            let length = PROFILE.len();
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/yaml\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{PROFILE}"
            );
            let _ = stream.write_all(reply.as_bytes()).await;
            let _ = stream.shutdown().await;
        }
    });
    (url, serving)
}

/// Run `change` with the system proxy on at the core's own port, where the profile's config
/// moves the core to a port the desktop refuses. Returns what the window showed of the system
/// proxy at the start and at the end, and whether the desktop has the user's own settings back.
async fn refused_re_point(binary: &Path, change: Change) -> (Option<Switch>, Option<Switch>, bool) {
    let (core_dir, home, config_home, bin) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
    );
    let paths = AppPaths::at(home.path());
    let (mut process, socket) = own_config_core(binary, core_dir.path()).await;
    let refused = free_port();
    Settings {
        core: CoreSettings {
            source: CoreSource::Attach {
                endpoint: AttachEndpoint::Unix { path: socket },
                delivery: ConfigDelivery::Payload,
            },
            mixed_port: refused,
            unlock_port: free_port(),
            ..CoreSettings::default()
        },
        system_proxy: SystemProxySettings {
            enable: true,
            bypass: vec!["localhost".to_owned()],
        },
        ..Settings::default()
    }
    .save(&paths.settings_file())
    .unwrap();
    let (url, serving) = provider().await;
    let store = ProfileStore::open(paths.clone()).unwrap();
    let active = match change {
        Change::Activate => {
            store.add_local("Fixed", PROFILE).unwrap();
            store.add_local("Broken", BROKEN).unwrap().id
        }
        Change::Reload => store.add_local("Local", BROKEN).unwrap().id,
        // Downloaded long ago and updated hourly, so it is due at once.
        Change::ScheduledUpdate => {
            std::fs::create_dir_all(paths.profiles_dir()).unwrap();
            std::fs::write(paths.profiles_dir().join("sub.yaml"), BROKEN).unwrap();
            std::fs::write(
                paths.profiles_index(),
                format!(
                    "[[profiles]]\nid = \"sub\"\nname = \"Sub\"\nupdated-at = 1\n\n\
                     [profiles.source]\nkind = \"remote\"\nurl = \"{url}\"\n\n\
                     [profiles.source.update]\nkind = \"every\"\nminutes = 60\n"
                ),
            )
            .unwrap();
            ProfileStore::open(paths.clone())
                .unwrap()
                .list()
                .remove(0)
                .id
        }
    };
    ProfileStore::open(paths.clone())
        .unwrap()
        .set_active(&active)
        .unwrap();
    let desktop = refusing_desktop(config_home.path(), bin.path(), refused);
    let users_own = desktop.snapshot().await.unwrap();
    let (worker, mut window) =
        start_with(&paths, DesktopIntegration::Backend(desktop.clone())).await;
    let script = async {
        let mut store = Store::default();
        // What the window shows once the session has started.
        while let Some(event) = window.events.recv().await {
            let started = matches!(event, Event::Profiles { .. });
            store.apply(event);
            if started {
                break;
            }
        }
        let at_start = store.system_proxy;
        match change {
            Change::Activate => {
                let fixed = store
                    .profiles
                    .iter()
                    .find(|profile| profile.name == "Fixed")
                    .map(|profile| profile.id.clone())
                    .unwrap();
                window
                    .commands
                    .send(Command::ActivateProfile(fixed))
                    .unwrap();
            }
            Change::Reload => {
                ProfileStore::open(paths.clone())
                    .unwrap()
                    .replace_content(&active, PROFILE)
                    .unwrap();
                window.commands.send(Command::ReloadConfig).unwrap();
            }
            Change::ScheduledUpdate => {}
        }
        let _ = tokio::time::timeout(Duration::from_secs(10), async {
            while let Some(event) = window.events.recv().await {
                store.apply(event);
                if store.system_proxy == Some(Switch::Off) {
                    return;
                }
            }
        })
        .await;
        let restored = desktop.snapshot().await.unwrap() == users_own;
        window.lifecycle.send(Lifecycle::Stopping).unwrap();
        while let Some(event) = window.events.recv().await {
            store.apply(event);
        }
        (at_start, store.system_proxy, restored)
    };
    let (finished, outcome) = tokio::join!(worker, script);
    serving.abort();
    process.kill().await.unwrap();
    assert!(finished.is_ok(), "the worker did not stop");
    outcome
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_re_point_the_desktop_refuses_shows_the_system_proxy_off() {
    let Some(binary) = std::env::var_os("MIHOMO_BIN").map(PathBuf::from) else {
        eprintln!("MIHOMO_BIN is unset; skipping");
        return;
    };
    let changes = [Change::Activate, Change::Reload, Change::ScheduledUpdate];
    let mut outcomes = Vec::new();
    for change in changes {
        outcomes.push((change, refused_re_point(&binary, change).await));
    }
    assert_eq!(
        outcomes,
        changes.map(|change| (change, (Some(Switch::On), Some(Switch::Off), true)))
    );
}
