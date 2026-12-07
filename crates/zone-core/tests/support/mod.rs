//! What the session tests share: a temp home whose settings run the devshell's mihomo
//! (`MIHOMO_BIN`), and mihomo processes of their own for a session to attach to.

use std::{
    net::TcpListener,
    path::{Path, PathBuf},
    time::Duration,
};

use mihomo_client::{Client, Configs, Endpoint};
use tempfile::TempDir;
use zone_core::{AppPaths, AttachEndpoint, ConfigDelivery, CoreSettings, CoreSource, Settings};

pub fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// A temp home whose settings run the devshell's mihomo on a free port.
pub fn home() -> Option<(TempDir, AppPaths)> {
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

/// Run the devshell's mihomo on `config` with its home at `dir/service`, a unix controller and
/// `SAFE_PATHS` set to `safe`, and wait until its `/configs` shows `loaded`. Returns the process
/// and the controller's socket.
pub async fn run_core(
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

/// A mihomo that runs a config of its own, the way the app finds a service it attaches to while
/// no profile is active, with TUN set up but off. Returns once that config is in place, with the
/// process, the source that attaches to it and a client of its own.
pub async fn own_config_core(dir: &Path) -> (tokio::process::Child, CoreSource, Client) {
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
pub fn attach_with(paths: &AppPaths, source: CoreSource) {
    Settings {
        core: CoreSettings {
            source,
            mixed_port: free_port(),
            unlock_port: free_port(),
            ..CoreSettings::default()
        },
        ..Settings::default()
    }
    .save(&paths.settings_file())
    .unwrap();
}
