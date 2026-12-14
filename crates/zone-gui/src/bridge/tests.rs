//! The worker in a temp home with desktop integration disabled, against the devshell's mihomo
//! (`MIHOMO_BIN`; skipped without it) or stand-ins on loopback ports.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use futures_util::SinkExt as _;
use mihomo_client::{Client, Endpoint};
use test_ports::free_port;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{
        mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
        watch,
    },
    task::JoinHandle,
    time::error::Elapsed,
};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, handshake::derive_accept_key, protocol::Role},
};
use zone_core::{
    AppPaths, AttachEndpoint, BackupSettings, ConfigDelivery, CoreSettings, CoreSource, CoreState,
    DesktopIntegration, Instance, Settings, WebDavSettings,
};

use super::{
    Command, DelayTarget, Event, SettingsChange,
    stop::{Lifecycle, StopRequests},
    tray::Tray,
    worker::{self, Inbox},
};
use crate::store::Store;

mod attached;
mod backup;
mod core_download;
mod feeds;
mod generation;
mod probes;
mod quit;
mod scheduled;
mod selection;
mod settings;
mod stats;
#[cfg(target_os = "linux")]
mod system_proxy;

/// What a test drives the worker with, in place of the window and the OS.
struct Window {
    commands: UnboundedSender<Command>,
    lifecycle: watch::Sender<Lifecycle>,
    events: UnboundedReceiver<Event>,
    /// SIGTERM and SIGINT: a test never sends the process real ones.
    signals: UnboundedSender<()>,
}

impl Window {
    /// Read events until one is `wanted`. Fails if the worker ends first: a closed channel
    /// answers at once, so a plain loop would spin for ever and hang the run instead.
    async fn until(&mut self, wanted: impl Fn(&Event) -> bool) {
        loop {
            match self.events.recv().await {
                Some(event) if wanted(&event) => return,
                Some(_) => {}
                None => panic!("the worker stopped before the event the test waits for"),
            }
        }
    }
}

/// Stop requests whose signals are what `signals` receives.
fn stop_requests(
    lifecycle: watch::Receiver<Lifecycle>,
    window: UnboundedSender<Event>,
    signals: UnboundedReceiver<()>,
) -> StopRequests {
    let signals = futures_util::stream::unfold(signals, |mut signals| async move {
        signals.recv().await.map(|()| ((), signals))
    });
    StopRequests::with_signals(lifecycle, window, Box::pin(signals))
}

/// The worker for `paths` as [`super::start`] runs it, without a tray icon or the desktop's
/// proxy; it is given 20 s.
async fn start(paths: &AppPaths) -> (impl Future<Output = Result<(), Elapsed>>, Window) {
    start_with(paths, DesktopIntegration::Disabled).await
}

/// [`start`] with `desktop` for the system proxy.
async fn start_with(
    paths: &AppPaths,
    desktop: DesktopIntegration,
) -> (impl Future<Output = Result<(), Elapsed>>, Window) {
    let Ok(Instance::Primary(instance)) = Instance::acquire(paths).await else {
        panic!("a fresh home has no running instance");
    };
    let (commands, received) = unbounded_channel();
    let (lifecycle, lifecycle_received) = watch::channel(Lifecycle::Running);
    let (events, reported) = unbounded_channel();
    let (signals, signalled) = unbounded_channel();
    let worker = worker::run(
        paths.clone(),
        desktop,
        instance,
        Tray::detached(events.clone()),
        Inbox {
            commands: received,
            requeue: commands.clone(),
            stops: stop_requests(lifecycle_received, events.clone(), signalled),
        },
        events,
    );
    (
        tokio::time::timeout(Duration::from_secs(20), worker),
        Window {
            commands,
            lifecycle,
            events: reported,
            signals,
        },
    )
}

/// A managed core that passes the config check and then never answers on its controller,
/// writing its pid to `core.pid` in `home` first.
fn silent_core(home: &std::path::Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt as _;
    let binary = home.join("silent-mihomo");
    let pid = home.join("core.pid");
    std::fs::write(
        &binary,
        format!(
            "#!/bin/sh\ncase \" $* \" in *\" -t \"*) exit 0 ;; esac\necho $$ > '{}'\nexec sleep 600\n",
            pid.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
    binary
}

/// Whether the process `pid` still runs (a zombie has ended).
fn running(pid: &str) -> bool {
    std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", pid])
        .output()
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        .is_ok_and(|state| !state.is_empty() && !state.starts_with('Z'))
}

/// The worker on its own thread and runtime, as [`super::start`] runs it, without a tray icon.
fn bridge_thread(paths: &AppPaths) -> super::BridgeThread {
    let (command_sender, commands) = unbounded_channel();
    let (lifecycle, lifecycle_received) = watch::channel(Lifecycle::Running);
    let abandon = lifecycle.subscribe();
    let (ending, ended) = std::sync::mpsc::channel();
    let paths = paths.clone();
    let requeue = command_sender.clone();
    let thread = std::thread::spawn(move || {
        let _ending = ending;
        let work = async move {
            let Ok(Instance::Primary(instance)) = Instance::acquire(&paths).await else {
                panic!("a fresh home has no running instance");
            };
            let (events, _reported) = unbounded_channel();
            let (_signals, signalled) = unbounded_channel();
            worker::run(
                paths,
                DesktopIntegration::Disabled,
                instance,
                Tray::detached(events.clone()),
                Inbox {
                    commands,
                    requeue,
                    stops: stop_requests(lifecycle_received, events.clone(), signalled),
                },
                events,
            )
            .await;
        };
        super::run_until_abandoned(work, abandon).unwrap();
    });
    super::BridgeThread {
        commands: super::Commands {
            commands: command_sender,
            lifecycle,
        },
        ended,
        thread: Some(thread),
    }
}

/// A quit the app did not start itself, while the core starts and will never answer: past the
/// deadline the worker is abandoned, and the core with it.
#[test]
fn quitting_while_the_core_starts_leaves_no_core_running() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    Settings {
        core: CoreSettings {
            source: CoreSource::Managed {
                binary: Some(silent_core(home.path())),
            },
            mixed_port: free_port(),
            unlock_port: free_port(),
            ..CoreSettings::default()
        },
        ..Settings::default()
    }
    .save(&paths.settings_file())
    .unwrap();
    let mut bridge = bridge_thread(&paths);
    let pid_file = home.path().join("core.pid");
    let pid = loop {
        match std::fs::read_to_string(&pid_file) {
            Ok(pid) if pid.ends_with('\n') => break pid.trim().to_owned(),
            Ok(_) | Err(_) => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    let asked = Instant::now();
    bridge.stop_within(Duration::from_secs(1));
    let (stopped_after, left_running) = (asked.elapsed(), running(&pid));
    // Whatever the outcome, no stand-in outlives the test.
    let _ = std::process::Command::new("kill")
        .args(["-9", &pid])
        .status();
    eprintln!("stop returned after {stopped_after:?}; core {pid} still running: {left_running}");
    assert_eq!(
        (stopped_after < Duration::from_secs(4), left_running),
        (true, false)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_while_the_managed_core_starts_stops_that_core() {
    use std::os::unix::fs::PermissionsExt as _;
    let Some(binary) = std::env::var_os("MIHOMO_BIN").map(PathBuf::from) else {
        eprintln!("MIHOMO_BIN is unset; skipping");
        return;
    };
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    // mihomo, writing its pid first when it runs as the core rather than to check a config.
    let pid_file = home.path().join("core.pid");
    let wrapper = home.path().join("mihomo");
    std::fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\ncase \" $* \" in *\" -t \"*) exec '{binary}' \"$@\" ;; esac\necho $$ > '{pid}'\nexec '{binary}' \"$@\"\n",
            binary = binary.display(),
            pid = pid_file.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    Settings {
        core: CoreSettings {
            source: CoreSource::Managed {
                binary: Some(wrapper),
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
        let pid = loop {
            match std::fs::read_to_string(&pid_file) {
                Ok(pid) if pid.ends_with('\n') => break pid.trim().to_owned(),
                Ok(_) | Err(_) => tokio::time::sleep(Duration::from_millis(5)).await,
            }
        };
        window.lifecycle.send(Lifecycle::Stopping).unwrap();
        while window
            .events
            .recv()
            .await
            .is_some_and(|event| event != Event::Stopped)
        {}
        pid
    };
    let (finished, pid) = tokio::join!(worker, script);
    let left_running = running(&pid);
    let _ = std::process::Command::new("kill")
        .args(["-9", &pid])
        .status();
    assert_eq!((finished.is_ok(), left_running), (true, false));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn quitting_during_a_slow_command_still_shuts_the_core_down_promptly() {
    let Some(binary) = std::env::var_os("MIHOMO_BIN").map(PathBuf::from) else {
        eprintln!("MIHOMO_BIN is unset; skipping");
        return;
    };
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    // A WebDAV server that takes the connection and never answers.
    let silent = TcpListener::bind("127.0.0.1:0").await.unwrap();
    Settings {
        core: CoreSettings {
            source: CoreSource::Managed {
                binary: Some(binary),
            },
            mixed_port: free_port(),
            ..CoreSettings::default()
        },
        backup: BackupSettings {
            webdav: Some(WebDavSettings {
                url: format!("http://{}/", silent.local_addr().unwrap()),
                username: "user".into(),
                password: "password".into(),
            }),
            ..BackupSettings::default()
        },
        ..Settings::default()
    }
    .save(&paths.settings_file())
    .unwrap();
    let (worker, mut window) = start(&paths).await;
    let script = async {
        window
            .until(|event| matches!(event, Event::Core(CoreState::Running { .. })))
            .await;
        window.commands.send(Command::UploadBackup).unwrap();
        let (_upload, _) = silent.accept().await.unwrap();
        let asked = Instant::now();
        window.lifecycle.send(Lifecycle::Stopping).unwrap();
        let stopped = tokio::time::timeout(Duration::from_secs(4), async {
            while window
                .events
                .recv()
                .await
                .is_some_and(|event| event != Event::Stopped)
            {}
        })
        .await;
        (stopped.is_ok(), asked.elapsed() < Duration::from_secs(4))
    };
    let (finished, stopped_in_time) = tokio::join!(worker, script);
    let core_answers = Client::new(Endpoint::Unix(paths.controller_socket()))
        .unwrap()
        .version()
        .await
        .is_ok();
    assert_eq!(
        (stopped_in_time, finished.is_ok(), core_answers),
        ((true, true), true, false)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_save_sent_just_before_quitting_is_written_without_its_core_change() {
    let Some(binary) = std::env::var_os("MIHOMO_BIN").map(PathBuf::from) else {
        eprintln!("MIHOMO_BIN is unset; skipping");
        return;
    };
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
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
    let before = Settings::load(&paths.settings_file()).unwrap();
    let (worker, mut window) = start(&paths).await;
    // The window flushes the drafts it holds and then asks the worker to stop, in one go.
    let script = async {
        window
            .until(|event| matches!(event, Event::Core(CoreState::Running { .. })))
            .await;
        let mut last = before.clone();
        last.ui.accent = Some("#123456".into());
        last.core.mixed_port = free_port();
        window
            .commands
            .send(Command::SaveSettings(Box::new(SettingsChange {
                base: before.clone(),
                next: last,
            })))
            .unwrap();
        window.lifecycle.send(Lifecycle::Stopping).unwrap();
        while window
            .events
            .recv()
            .await
            .is_some_and(|event| event != Event::Stopped)
        {}
    };
    let (finished, ()) = tokio::join!(worker, script);
    let mut expected = before.clone();
    expected.ui.accent = Some("#123456".into());
    assert_eq!(
        (
            finished.is_ok(),
            Settings::load(&paths.settings_file()).unwrap()
        ),
        (true, expected)
    );
}

/// How a [`FakeCore`] answers.
#[derive(Clone, Copy)]
struct Answers {
    /// The body of `/proxies`; `/proxies/{name}` answers with its entry.
    proxies: &'static str,
    /// How long a delay test takes.
    delay_after: Duration,
    /// How long `/version` takes, which is how the app attaches.
    version_after: Duration,
    /// How long every other request takes.
    data_after: Duration,
    /// The mixed port `GET /configs` reports, as a core that runs its own config does; without
    /// one, `/configs` is not found.
    mixed_port: Option<u16>,
    /// How `PUT /configs`, a config handed over in the request, is answered.
    reloads: Reloads,
    /// The snapshots `/connections` sends one after another, whatever the interval asked for;
    /// then it holds the stream open until the core restarts.
    snapshots: &'static [&'static str],
}

/// A core with no connections.
const ONE_EMPTY_SNAPSHOT: &[&str] =
    &[r#"{"downloadTotal":0,"uploadTotal":0,"connections":[],"memory":0}"#];

/// How a [`FakeCore`] answers a config it is handed.
#[derive(Clone, Copy)]
enum Reloads {
    /// At once, taking it.
    Taken,
    /// Refusing it, after this long.
    RefusedAfter(Duration),
}

/// A stand-in for an attached core's HTTP controller: its version, its `proxies`, and delay
/// tests that answer 42 ms. The request targets it was asked for are logged, and the most delay
/// tests it was running at once are counted.
struct FakeCore {
    url: String,
    log: Arc<Mutex<Vec<String>>>,
    delays: Arc<Mutex<InFlight>>,
    task: JoinHandle<()>,
}

/// Delay tests running now, and the most that ran at once.
#[derive(Debug, Default)]
struct InFlight {
    now: usize,
    most: usize,
}

impl FakeCore {
    async fn start(proxies: &'static str, delay_after: Duration) -> Self {
        Self::answering(Answers {
            proxies,
            delay_after,
            version_after: Duration::ZERO,
            data_after: Duration::ZERO,
            mixed_port: None,
            reloads: Reloads::Taken,
            snapshots: ONE_EMPTY_SNAPSHOT,
        })
        .await
    }

    async fn answering(answers: Answers) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let log = Arc::<Mutex<Vec<String>>>::default();
        let delays = Arc::<Mutex<InFlight>>::default();
        let restarts = Arc::new(watch::Sender::new(0_u32));
        // How far through its snapshots the core is: a new subscription gets the latest again, as
        // a real core sends what it has now, and goes on from there rather than replaying them.
        let sent = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let task = tokio::spawn({
            let (log, delays) = (Arc::clone(&log), Arc::clone(&delays));
            async move {
                while let Ok((stream, _)) = listener.accept().await {
                    tokio::spawn(answer(
                        stream,
                        answers,
                        Arc::clone(&log),
                        Arc::clone(&delays),
                        Arc::clone(&restarts),
                        Arc::clone(&sent),
                    ));
                }
            }
        });
        Self {
            url,
            log,
            delays,
            task,
        }
    }

    /// The request targets logged so far, path and query.
    fn asked(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }

    /// The most delay tests that ran at once.
    fn most_delays_at_once(&self) -> usize {
        self.delays.lock().unwrap().most
    }

    fn attached(&self) -> CoreSource {
        CoreSource::Attach {
            endpoint: AttachEndpoint::Http {
                url: self.url.clone(),
                secret: None,
            },
            delivery: ConfigDelivery::Payload,
        }
    }

    fn asked_for(&self, path: &str) -> bool {
        self.log
            .lock()
            .unwrap()
            .iter()
            .any(|asked| asked.split('?').next() == Some(path))
    }
}

impl Drop for FakeCore {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn answer(
    mut stream: TcpStream,
    answers: Answers,
    log: Arc<Mutex<Vec<String>>>,
    delays: Arc<Mutex<InFlight>>,
    restarts: Arc<watch::Sender<u32>>,
    sent: Arc<std::sync::atomic::AtomicUsize>,
) {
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
    // The body is read before the answer: a socket closed with unread data resets the connection.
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
    let method = head.split(' ').next().unwrap_or_default().to_owned();
    let target = head.split(' ').nth(1).unwrap_or_default().to_owned();
    log.lock().unwrap().push(target.clone());
    let path = target.split('?').next().unwrap_or_default();
    let websocket_key = head.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.trim()
            .eq_ignore_ascii_case("sec-websocket-key")
            .then(|| value.trim().to_owned())
    });
    // The connection stream: the scripted snapshots, then open until the core restarts, as
    // mihomo's process takes its streams with it when it replaces itself.
    if let ("/connections", Some(key)) = (path, websocket_key) {
        let accept = derive_accept_key(key.as_bytes());
        let upgrade = format!(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
             Sec-WebSocket-Accept: {accept}\r\n\r\n"
        );
        let mut restarted = restarts.subscribe();
        if stream.write_all(upgrade.as_bytes()).await.is_ok() {
            let mut socket = WebSocketStream::from_raw_socket(stream, Role::Server, None).await;
            let from = sent
                .load(std::sync::atomic::Ordering::SeqCst)
                .saturating_sub(1);
            // The script is played to the live subscription, a second apart, which the tests that
            // script snapshots watch: any other, as the tap's background one before the watch or the
            // supervisor's hourly one, gets what the core has now and moves the script on for no one.
            let watching_only = !target.ends_with("interval=1000");
            for (index, snapshot) in answers.snapshots.iter().enumerate().skip(from) {
                let _ = socket.send(Message::text(*snapshot)).await;
                match watching_only {
                    true => break,
                    false => {
                        sent.fetch_max(index + 1, std::sync::atomic::Ordering::SeqCst);
                    }
                }
            }
            let _ = restarted.changed().await;
        }
        return;
    }
    let one_proxy = |name: &str| {
        serde_json::from_str::<serde_json::Value>(answers.proxies)
            .ok()
            .and_then(|all| all["proxies"].get(name).map(ToString::to_string))
    };
    let (status, body) = match path {
        "/version" => {
            tokio::time::sleep(answers.version_after).await;
            ("200 OK", r#"{"meta":true,"version":"v1.19.0"}"#.to_owned())
        }
        "/restart" => {
            restarts.send_modify(|count| *count += 1);
            ("200 OK", r#"{"status":"ok"}"#.to_owned())
        }
        // A mode switch, taken.
        "/configs" if method == "PATCH" => ("204 No Content", String::new()),
        "/configs" if method == "PUT" => match answers.reloads {
            Reloads::Taken => ("204 No Content", String::new()),
            Reloads::RefusedAfter(after) => {
                tokio::time::sleep(after).await;
                (
                    "400 Bad Request",
                    r#"{"message":"Body invalid"}"#.to_owned(),
                )
            }
        },
        "/configs" if method == "GET" => match answers.mixed_port {
            Some(port) => (
                "200 OK",
                format!(r#"{{"mixed-port":{port},"mode":"rule","log-level":"info"}}"#),
            ),
            None => (
                "404 Not Found",
                r#"{"message":"Resource not found"}"#.to_owned(),
            ),
        },
        delay if delay.ends_with("/delay") => {
            {
                let mut delays = delays.lock().unwrap();
                delays.now += 1;
                delays.most = delays.most.max(delays.now);
            }
            tokio::time::sleep(answers.delay_after).await;
            delays.lock().unwrap().now -= 1;
            ("200 OK", r#"{"delay":42}"#.to_owned())
        }
        data => {
            tokio::time::sleep(answers.data_after).await;
            match (data, data.strip_prefix("/proxies/").and_then(one_proxy)) {
                ("/proxies", _) => ("200 OK", answers.proxies.to_owned()),
                (_, Some(proxy)) => ("200 OK", proxy),
                (_, None) => (
                    "404 Not Found",
                    r#"{"message":"Resource not found"}"#.to_owned(),
                ),
            }
        }
    };
    let length = body.len();
    let reply = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}"
    );
    let _ = stream.write_all(reply.as_bytes()).await;
    let _ = stream.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_while_the_session_starts_does_not_wait_for_the_cores_data() {
    // A core that answers its version but takes 30 s for anything else.
    let core = FakeCore::answering(Answers {
        proxies: r#"{"proxies":{}}"#,
        delay_after: Duration::ZERO,
        version_after: Duration::ZERO,
        data_after: Duration::from_secs(30),
        mixed_port: None,
        reloads: Reloads::Taken,
        snapshots: ONE_EMPTY_SNAPSHOT,
    })
    .await;
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    Settings {
        core: CoreSettings {
            source: core.attached(),
            mixed_port: free_port(),
            ..CoreSettings::default()
        },
        ..Settings::default()
    }
    .save(&paths.settings_file())
    .unwrap();
    let (worker, mut window) = start(&paths).await;
    let script = async {
        // The session is up and the worker fetches what the window shows first.
        while !core.asked_for("/configs") {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        window.lifecycle.send(Lifecycle::Stopping).unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            while window
                .events
                .recv()
                .await
                .is_some_and(|event| event != Event::Stopped)
            {}
        })
        .await
        .is_ok()
    };
    let (finished, stopped_in_time) = tokio::join!(worker, script);
    assert_eq!((finished.is_ok(), stopped_in_time), (true, true));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_reply_from_the_core_before_a_switch_does_not_replace_the_new_cores_state() {
    let old = FakeCore::start(
        r#"{"proxies":{"from-old":{"name":"from-old","type":"Direct"}}}"#,
        Duration::from_millis(800),
    )
    .await;
    let new = FakeCore::start(
        r#"{"proxies":{"from-new":{"name":"from-new","type":"Direct"}}}"#,
        Duration::ZERO,
    )
    .await;
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    let settings = Settings {
        core: CoreSettings {
            source: old.attached(),
            mixed_port: free_port(),
            ..CoreSettings::default()
        },
        ..Settings::default()
    };
    settings.save(&paths.settings_file()).unwrap();
    let (worker, mut window) = start(&paths).await;
    let script = async {
        let mut store = Store::default();
        while let Some(event) = window.events.recv().await {
            let attached = matches!(event, Event::Core(CoreState::Attached { .. }));
            store.apply(event);
            if attached {
                break;
            }
        }
        store.mark_testing(["from-old".to_owned()]);
        window
            .commands
            .send(Command::TestDelay(DelayTarget::Proxy("from-old".into())))
            .unwrap();
        while !old.asked_for("/proxies/from-old/delay") {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        window
            .commands
            .send(Command::SaveSettings(Box::new(SettingsChange {
                base: settings.clone(),
                next: Settings {
                    core: CoreSettings {
                        source: new.attached(),
                        ..settings.core.clone()
                    },
                    ..settings.clone()
                },
            })))
            .unwrap();
        // Long enough for the old core's delay test to answer, and whatever follows it.
        tokio::time::sleep(Duration::from_millis(1500)).await;
        window.lifecycle.send(Lifecycle::Stopping).unwrap();
        while let Some(event) = window.events.recv().await {
            store.apply(event);
        }
        store
    };
    let (finished, store) = tokio::join!(worker, script);
    assert_eq!(
        (
            finished.is_ok(),
            store.proxies.keys().cloned().collect::<Vec<_>>(),
            store.delays,
        ),
        (true, vec!["from-new".to_owned()], HashMap::new())
    );
}
