//! The worker in a temp home with desktop integration disabled, against the devshell's mihomo
//! (`MIHOMO_BIN`; skipped without it) or stand-ins on loopback ports.

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use mihomo_client::{Client, Endpoint};
use tokio::{
    net::TcpListener,
    sync::{
        mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
        watch,
    },
    time::error::Elapsed,
};
use zone_core::{
    AppPaths, BackupSettings, CoreSettings, CoreSource, CoreState, DesktopIntegration, Instance,
    Settings, WebDavSettings,
};

use super::{
    Command, Event,
    stop::Lifecycle,
    tray::Tray,
    worker::{self, Inbox},
};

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
