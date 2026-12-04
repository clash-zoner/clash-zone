//! The worker in a temp home with desktop integration disabled, against the devshell's mihomo
//! (`MIHOMO_BIN`; skipped without it) or stand-ins on loopback ports.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use mihomo_client::{Client, Endpoint};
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
use zone_core::{
    AppPaths, AttachEndpoint, BackupSettings, ConfigDelivery, CoreSettings, CoreSource, CoreState,
    DesktopIntegration, Instance, Settings, WebDavSettings,
};

use super::{
    Command, DelayTarget, Event,
    stop::Lifecycle,
    tray::Tray,
    worker::{self, Inbox},
};
use crate::store::Store;

mod probes;

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// What a test drives the worker with, in place of the window.
struct Window {
    commands: UnboundedSender<Command>,
    lifecycle: watch::Sender<Lifecycle>,
    events: UnboundedReceiver<Event>,
}

/// The worker for `paths` as [`super::start`] runs it, without a tray icon; it is given 20 s.
async fn start(paths: &AppPaths) -> (impl Future<Output = Result<(), Elapsed>>, Window) {
    let Ok(Instance::Primary(instance)) = Instance::acquire(paths).await else {
        panic!("a fresh home has no running instance");
    };
    let (commands, received) = unbounded_channel();
    let (lifecycle, stop_requests) = watch::channel(Lifecycle::Running);
    let (events, reported) = unbounded_channel();
    let worker = worker::run(
        paths.clone(),
        DesktopIntegration::Disabled,
        instance,
        Tray::detached(events.clone()),
        Inbox {
            commands: received,
            requeue: commands.clone(),
            lifecycle: stop_requests,
        },
        events,
    );
    (
        tokio::time::timeout(Duration::from_secs(20), worker),
        Window {
            commands,
            lifecycle,
            events: reported,
        },
    )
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
        while !matches!(
            window.events.recv().await,
            Some(Event::Core(CoreState::Running { .. }))
        ) {}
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
        while !matches!(
            window.events.recv().await,
            Some(Event::Core(CoreState::Running { .. }))
        ) {}
        let mut last = before.clone();
        last.ui.accent = Some("#123456".into());
        last.core.mixed_port = free_port();
        window
            .commands
            .send(Command::SaveSettings(Box::new(last)))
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
        })
        .await
    }

    async fn answering(answers: Answers) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let log = Arc::<Mutex<Vec<String>>>::default();
        let delays = Arc::<Mutex<InFlight>>::default();
        let task = tokio::spawn({
            let (log, delays) = (Arc::clone(&log), Arc::clone(&delays));
            async move {
                while let Ok((stream, _)) = listener.accept().await {
                    tokio::spawn(answer(
                        stream,
                        answers,
                        Arc::clone(&log),
                        Arc::clone(&delays),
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
) {
    let mut head = Vec::new();
    while !head.windows(4).any(|window| window == b"\r\n\r\n") {
        let mut chunk = [0; 1024];
        match stream.read(&mut chunk).await {
            Ok(0) | Err(_) => return,
            Ok(read) => head.extend_from_slice(&chunk[..read]),
        }
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    let target = head.split(' ').nth(1).unwrap_or_default().to_owned();
    log.lock().unwrap().push(target.clone());
    let path = target.split('?').next().unwrap_or_default();
    let one_proxy = |name: &str| {
        serde_json::from_str::<serde_json::Value>(answers.proxies)
            .ok()
            .and_then(|all| all["proxies"].get(name).map(ToString::to_string))
    };
    let (status, body) = match path {
        "/version" => ("200 OK", r#"{"meta":true,"version":"v1.19.0"}"#.to_owned()),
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
        data => match (data, data.strip_prefix("/proxies/").and_then(one_proxy)) {
            ("/proxies", _) => ("200 OK", answers.proxies.to_owned()),
            (_, Some(proxy)) => ("200 OK", proxy),
            (_, None) => (
                "404 Not Found",
                r#"{"message":"Resource not found"}"#.to_owned(),
            ),
        },
    };
    let length = body.len();
    let reply = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}"
    );
    let _ = stream.write_all(reply.as_bytes()).await;
    let _ = stream.shutdown().await;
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
            .send(Command::SaveSettings(Box::new(Settings {
                core: CoreSettings {
                    source: new.attached(),
                    ..settings.core.clone()
                },
                ..settings.clone()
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
