//! What the window shows of an attached core that runs a config of its own: the devshell's mihomo
//! (`MIHOMO_BIN`; skipped without it).

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use mihomo_client::{Client, Endpoint, Mode};
use zone_core::{AppPaths, AttachEndpoint, ConfigDelivery, CoreSettings, CoreSource, Settings};

use super::{Window, free_port, start};
use crate::{
    bridge::{Command, stop::Lifecycle},
    store::Store,
};

/// mihomo on a config of its own in `dir`, with a unix controller; returns once that config is
/// in place, with the process and its socket.
pub(super) async fn own_config_core(binary: &Path, dir: &Path) -> (tokio::process::Child, PathBuf) {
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

/// Take in the worker's events until `store` shows what `wanted` asks for, or `within` passes.
async fn showing(
    window: &mut Window,
    store: &mut Store,
    within: Duration,
    wanted: impl Fn(&Store) -> bool,
) {
    let _ = tokio::time::timeout(within, async {
        while !wanted(store) {
            match window.events.recv().await {
                Some(event) => {
                    store.apply(event);
                }
                None => return,
            }
        }
    })
    .await;
}

/// The mode the window shows of the core.
fn shown_mode(store: &Store) -> Option<Mode> {
    store.configs.as_ref().map(|configs| configs.mode)
}

/// A restart brings an attached core back on its own config file, with the mode in it rather
/// than one switched to since: the window shows that mode, though the core's state never changed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_shows_the_mode_an_attached_core_comes_back_with() {
    let Some(binary) = std::env::var_os("MIHOMO_BIN").map(PathBuf::from) else {
        eprintln!("MIHOMO_BIN is unset; skipping");
        return;
    };
    let (core_dir, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let paths = AppPaths::at(home.path());
    let (mut process, socket) = own_config_core(&binary, core_dir.path()).await;
    let core = Client::new(Endpoint::Unix(socket.clone())).unwrap();
    Settings {
        core: CoreSettings {
            source: CoreSource::Attach {
                endpoint: AttachEndpoint::Unix { path: socket },
                delivery: ConfigDelivery::Payload,
            },
            mixed_port: free_port(),
            unlock_port: free_port(),
            ..CoreSettings::default()
        },
        ..Settings::default()
    }
    .save(&paths.settings_file())
    .unwrap();
    let (worker, mut window) = start(&paths).await;
    let script = async {
        let mut store = Store::default();
        let wait = Duration::from_secs(5);
        showing(&mut window, &mut store, wait, |store| {
            shown_mode(store) == Some(Mode::Rule)
        })
        .await;
        window
            .commands
            .send(Command::SetMode(Mode::Global))
            .unwrap();
        showing(&mut window, &mut store, wait, |store| {
            shown_mode(store) == Some(Mode::Global)
        })
        .await;
        let switched = shown_mode(&store);
        window.commands.send(Command::RestartCore).unwrap();
        showing(&mut window, &mut store, Duration::from_secs(10), |store| {
            shown_mode(store) == Some(Mode::Rule)
        })
        .await;
        let runs = core.configs().await.map(|configs| configs.mode).ok();
        window.lifecycle.send(Lifecycle::Stopping).unwrap();
        while let Some(event) = window.events.recv().await {
            store.apply(event);
        }
        (switched, runs, shown_mode(&store))
    };
    let (finished, shown) = tokio::join!(worker, script);
    process.kill().await.unwrap();
    assert_eq!(
        (finished.is_ok(), shown),
        (
            true,
            (Some(Mode::Global), Some(Mode::Rule), Some(Mode::Rule))
        )
    );
}
