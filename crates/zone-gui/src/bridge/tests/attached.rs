//! What the window shows of an attached core that runs a config of its own: the devshell's mihomo
//! (`MIHOMO_BIN`; skipped without it), or a stand-in for its controller where mihomo without
//! rights cannot show what the test needs.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use futures_util::StreamExt as _;
use mihomo_client::{Client, Endpoint, Mode};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
};
use zone_core::{
    AppPaths, AttachEndpoint, ConfigDelivery, CoreSettings, CoreSource, Settings, Switch,
};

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

/// A stand-in for the HTTP controller of an attached core whose own config runs TUN, as mihomo
/// with the rights to open the device reports it. A `PATCH /configs` changes what `GET /configs`
/// reports of TUN, and its body is kept; anything else but `/version` is not found.
struct TunCore {
    url: String,
    patches: Arc<Mutex<Vec<Value>>>,
    task: JoinHandle<()>,
}

impl TunCore {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let patches = Arc::<Mutex<Vec<Value>>>::default();
        let tun = Arc::new(Mutex::new(true));
        let task = tokio::spawn({
            let patches = Arc::clone(&patches);
            async move {
                while let Ok((stream, _)) = listener.accept().await {
                    tokio::spawn(answer_tun(stream, Arc::clone(&tun), Arc::clone(&patches)));
                }
            }
        });
        Self { url, patches, task }
    }
}

impl Drop for TunCore {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn answer_tun(mut stream: TcpStream, tun: Arc<Mutex<bool>>, patches: Arc<Mutex<Vec<Value>>>) {
    let mut request = Vec::new();
    let body_at = loop {
        if let Some(end) = request.windows(4).position(|window| window == b"\r\n\r\n") {
            break end + 4;
        }
        let mut chunk = [0; 1024];
        match stream.read(&mut chunk).await {
            Ok(0) | Err(_) => return,
            Ok(read) => request.extend_from_slice(&chunk[..read]),
        }
    };
    let head = String::from_utf8_lossy(&request[..body_at]).into_owned();
    let length = head
        .lines()
        .find_map(|line| {
            line.to_ascii_lowercase()
                .strip_prefix("content-length:")
                .and_then(|length| length.trim().parse::<usize>().ok())
        })
        .unwrap_or(0);
    while request.len() < body_at + length {
        let mut chunk = [0; 4096];
        match stream.read(&mut chunk).await {
            Ok(0) | Err(_) => return,
            Ok(read) => request.extend_from_slice(&chunk[..read]),
        }
    }
    let mut words = head.split(' ');
    let (method, target) = (
        words.next().unwrap_or_default(),
        words.next().unwrap_or_default(),
    );
    let (status, body) = match (method, target.split('?').next().unwrap_or_default()) {
        ("GET", "/version") => ("200 OK", json!({"meta": true, "version": "v1.19.0"})),
        ("GET", "/configs") => (
            "200 OK",
            json!({
                "mixed-port": 7890,
                "mode": "rule",
                "log-level": "info",
                "tun": {"enable": *tun.lock().unwrap(), "stack": "System"},
            }),
        ),
        ("PATCH", "/configs") => {
            let patch: Value = serde_json::from_slice(&request[body_at..]).unwrap_or_default();
            if let Some(enable) = patch["tun"]["enable"].as_bool() {
                *tun.lock().unwrap() = enable;
            }
            patches.lock().unwrap().push(patch);
            ("204 No Content", Value::Null)
        }
        _ => ("404 Not Found", json!({"message": "Resource not found"})),
    };
    let body = match body {
        Value::Null => String::new(),
        body => body.to_string(),
    };
    let length = body.len();
    let reply = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}"
    );
    let _ = stream.write_all(reply.as_bytes()).await;
    let _ = stream.shutdown().await;
}

/// The TUN state the window shows of the core.
fn shown_tun(store: &Store) -> Option<bool> {
    store.configs.as_ref().map(|configs| configs.tun.enable)
}

/// An attached core whose own config runs TUN while the settings say off: turning TUN off
/// patches it off, though the settings already say so.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn turning_off_the_tun_an_attached_core_runs_on_its_own_patches_it_off() {
    let core = TunCore::start().await;
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    Settings {
        core: CoreSettings {
            source: CoreSource::Attach {
                endpoint: AttachEndpoint::Http {
                    url: core.url.clone(),
                    secret: None,
                },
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
            shown_tun(store).is_some()
        })
        .await;
        let before = (shown_tun(&store), store.settings.core.tun.enable);
        window.commands.send(Command::SetTun(Switch::Off)).unwrap();
        showing(&mut window, &mut store, wait, |store| {
            shown_tun(store) == Some(false)
        })
        .await;
        window.lifecycle.send(Lifecycle::Stopping).unwrap();
        while let Some(event) = window.events.recv().await {
            store.apply(event);
        }
        (before, shown_tun(&store), store.settings.core.tun.enable)
    };
    let (finished, shown) = tokio::join!(worker, script);
    assert_eq!(
        (
            finished.is_ok(),
            shown,
            core.patches.lock().unwrap().clone()
        ),
        (
            true,
            ((Some(true), false), Some(false), false),
            vec![json!({"tun": {"enable": false}})]
        )
    );
}

/// An attached core restarted by someone else, as systemd does, comes back on its own config file
/// and loses the profile handed to it: the worker notices it come back and hands it the profile
/// again, on the settings' mixed port.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_attached_core_restarted_by_someone_else_gets_the_profile_again() {
    let Some(binary) = std::env::var_os("MIHOMO_BIN").map(PathBuf::from) else {
        eprintln!("MIHOMO_BIN is unset; skipping");
        return;
    };
    let (core_dir, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let paths = AppPaths::at(home.path());
    let (mut process, socket) = own_config_core(&binary, core_dir.path()).await;
    let core = Client::new(Endpoint::Unix(socket.clone())).unwrap();
    let mixed_port = free_port();
    Settings {
        core: CoreSettings {
            source: CoreSource::Attach {
                endpoint: AttachEndpoint::Unix { path: socket },
                delivery: ConfigDelivery::Payload,
            },
            mixed_port,
            unlock_port: free_port(),
            ..CoreSettings::default()
        },
        ..Settings::default()
    }
    .save(&paths.settings_file())
    .unwrap();
    let profiles = zone_core::ProfileStore::open(paths.clone()).unwrap();
    let profile = profiles
        .add_local(
            "Local",
            "proxies:\n  - { name: local, type: direct }\nrules:\n  - MATCH,DIRECT\n",
        )
        .unwrap();
    profiles.set_active(&profile.id).unwrap();
    let (worker, mut window) = start(&paths).await;
    let port = || async { core.configs().await.map(|configs| configs.mixed_port).ok() };
    let on = |wanted: u16| async move {
        tokio::time::timeout(Duration::from_secs(10), async {
            while port().await != Some(wanted) {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .is_ok()
    };
    let script = async {
        let mut store = Store::default();
        let delivered = on(mixed_port).await;
        // A stream to the old process ends with it: the evidence that it restarted, whatever the
        // worker does after.
        let mut old = Box::pin(core.connection_updates(Duration::from_secs(3600)));
        let _ = old.next().await;
        core.restart().await.unwrap();
        let came_back = tokio::time::timeout(Duration::from_secs(10), async {
            while let Some(Ok(_)) = old.next().await {}
        })
        .await
        .is_ok();
        let delivered_again = on(mixed_port).await;
        window.lifecycle.send(Lifecycle::Stopping).unwrap();
        while let Some(event) = window.events.recv().await {
            store.apply(event);
        }
        (delivered, came_back, delivered_again)
    };
    let (finished, outcome) = tokio::join!(worker, script);
    process.kill().await.unwrap();
    assert_eq!((finished.is_ok(), outcome), (true, (true, true, true)));
}
