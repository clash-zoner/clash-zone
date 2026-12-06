//! The supervisor against a real mihomo (`MIHOMO_BIN`, set by the devshell); skipped without it.
//! Setup failures should abort a test loudly, so test helpers may `unwrap`.
#![allow(clippy::unwrap_used)]

use std::{net::TcpListener, path::PathBuf, time::Duration};

use mihomo_client::{Client, Endpoint};
use tempfile::TempDir;
use tokio::sync::watch;
use zone_core::{
    AppPaths, AttachEndpoint, ConfigDelivery, CoreSettings, CoreSource, CoreState, Ownership,
    Supervisor, SupervisorError,
};

struct Fixture {
    _home: TempDir,
    paths: AppPaths,
    core: CoreSettings,
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn mihomo() -> Option<PathBuf> {
    let binary = std::env::var_os("MIHOMO_BIN").map(PathBuf::from);
    if binary.is_none() {
        eprintln!("MIHOMO_BIN is unset; skipping supervisor test");
    }
    binary
}

/// A temp home with a minimal runtime config on a free mixed port.
fn fixture(binary: PathBuf) -> Fixture {
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    let core = CoreSettings {
        source: CoreSource::Managed {
            binary: Some(binary),
        },
        mixed_port: free_port(),
        ..CoreSettings::default()
    };
    std::fs::create_dir_all(paths.core_home()).unwrap();
    std::fs::write(
        paths.runtime_config(),
        format!(
            "mixed-port: {}\nmode: rule\nlog-level: info\ngeo-auto-update: false\nrules:\n  - MATCH,DIRECT\n",
            core.mixed_port
        ),
    )
    .unwrap();
    Fixture {
        _home: home,
        paths,
        core,
    }
}

async fn reaches(
    state: &mut watch::Receiver<CoreState>,
    wanted: fn(&CoreState) -> bool,
) -> CoreState {
    tokio::time::timeout(Duration::from_secs(15), state.wait_for(wanted))
        .await
        .unwrap()
        .unwrap()
        .clone()
}

/// The pid of the mihomo whose command line mentions `home`.
#[cfg(target_os = "linux")]
fn core_pid(home: &std::path::Path) -> i32 {
    let needle = home.to_string_lossy().into_owned();
    std::fs::read_dir("/proc")
        .unwrap()
        .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse::<i32>().ok())
        .find(|pid| {
            std::fs::read(format!("/proc/{pid}/cmdline"))
                .map(|line| String::from_utf8_lossy(&line).contains(&needle))
                .unwrap_or(false)
        })
        .unwrap()
}

#[tokio::test]
async fn manages_the_core_lifecycle() {
    let Some(binary) = mihomo() else { return };
    let fixture = fixture(binary);
    let supervisor = Supervisor::launch(&fixture.paths, &fixture.core)
        .await
        .unwrap();
    let version = supervisor.client().version().await.unwrap().version;
    let mixed_line = format!("127.0.0.1:{}", fixture.core.mixed_port);
    let logged_listener = tokio::time::timeout(Duration::from_secs(5), async {
        while !supervisor
            .output()
            .iter()
            .any(|line| line.contains(&mixed_line))
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .is_ok();
    assert_eq!(
        (
            supervisor.ownership(),
            supervisor.state().borrow().clone(),
            logged_listener,
        ),
        (Ownership::Managed, CoreState::Running { version }, true)
    );
    let client = supervisor.client().clone();
    supervisor.shutdown().await;
    assert!(client.version().await.is_err());
}

#[tokio::test]
async fn the_core_creates_its_files_for_this_user_only() {
    use std::os::unix::fs::PermissionsExt as _;

    let Some(binary) = mihomo() else { return };
    // The umask is per process; 022 is the usual default, so other tests see no change.
    nix::sys::stat::umask(nix::sys::stat::Mode::from_bits_truncate(0o022));
    let fixture = fixture(binary);
    let supervisor = Supervisor::launch(&fixture.paths, &fixture.core)
        .await
        .unwrap();
    // mihomo opens its cache of selected nodes while it starts; the file is its own, not ours.
    let cache = fixture.paths.core_home().join("cache.db");
    let mode = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match std::fs::metadata(&cache) {
                Ok(metadata) => return metadata.permissions().mode() & 0o777,
                Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
            }
        }
    })
    .await;
    supervisor.shutdown().await;
    assert_eq!(mode, Ok(0o600));
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn restarts_a_crashed_core() {
    use nix::{sys::signal, unistd::Pid};

    let Some(binary) = mihomo() else { return };
    let fixture = fixture(binary);
    let supervisor = Supervisor::launch(&fixture.paths, &fixture.core)
        .await
        .unwrap();
    let mut state = supervisor.state();
    signal::kill(
        Pid::from_raw(core_pid(fixture.paths.home())),
        signal::Signal::SIGKILL,
    )
    .unwrap();
    let restarting = reaches(&mut state, |current| {
        matches!(current, CoreState::Restarting { .. })
    })
    .await;
    reaches(&mut state, |current| {
        matches!(current, CoreState::Running { .. })
    })
    .await;
    assert!(matches!(
        restarting,
        CoreState::Restarting {
            attempt: 1,
            after,
            ..
        } if after == Duration::from_secs(1)
    ));
    supervisor.client().version().await.unwrap();
    supervisor.shutdown().await;
}

#[tokio::test]
async fn reports_why_the_core_did_not_start() {
    let Some(binary) = mihomo() else { return };
    // The port is taken first and held: a port found free and bound again later can be taken in
    // between by a test running alongside.
    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut busy = fixture(binary.clone());
    let free = busy.core.mixed_port;
    busy.core.mixed_port = taken.local_addr().unwrap().port();
    let config = std::fs::read_to_string(busy.paths.runtime_config()).unwrap();
    std::fs::write(
        busy.paths.runtime_config(),
        config.replace(
            &format!("mixed-port: {free}\n"),
            &format!("mixed-port: {}\n", busy.core.mixed_port),
        ),
    )
    .unwrap();
    let missing = fixture(binary);
    std::fs::remove_file(missing.paths.runtime_config()).unwrap();
    let port_error = match Supervisor::launch(&busy.paths, &busy.core).await {
        Err(SupervisorError::Start(reason)) => reason,
        other => panic!("expected a start failure, got {other:?}"),
    };
    assert_eq!(
        (
            port_error.starts_with(&format!("port {} is not available", busy.core.mixed_port)),
            matches!(
                Supervisor::launch(&missing.paths, &missing.core).await,
                Err(SupervisorError::MissingRuntimeConfig(path)) if path == missing.paths.runtime_config()
            ),
        ),
        (true, true)
    );
}

/// Why `fixture` does not start once its runtime config gets `extra` lines.
async fn start_failure(fixture: Fixture, extra: &str) -> String {
    let config = std::fs::read_to_string(fixture.paths.runtime_config()).unwrap();
    std::fs::write(fixture.paths.runtime_config(), format!("{config}{extra}")).unwrap();
    match Supervisor::launch(&fixture.paths, &fixture.core).await {
        Err(SupervisorError::Start(reason)) => reason,
        Ok(supervisor) => {
            supervisor.shutdown().await;
            "started".into()
        }
        Err(other) => format!("{other:?}"),
    }
}

// 127.0.0.2 is a loopback address only on Linux.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn checks_every_port_the_runtime_config_listens_on() {
    let Some(binary) = mihomo() else { return };
    let controller = TcpListener::bind("127.0.0.1:0").unwrap();
    let controller_port = controller.local_addr().unwrap().port();
    let controller_error = start_failure(
        fixture(binary.clone()),
        &format!("external-controller: 127.0.0.1:{controller_port}\n"),
    )
    .await;
    // Taken on another loopback address: free on 127.0.0.1, but not on every interface.
    let lan = fixture(binary.clone());
    let lan_port = lan.core.mixed_port;
    let _mixed = TcpListener::bind(("127.0.0.2", lan_port)).unwrap();
    let lan_error = start_failure(lan, "allow-lan: true\n").await;
    let extra = TcpListener::bind("127.0.0.2:0").unwrap();
    let extra_port = extra.local_addr().unwrap().port();
    let extra_error = start_failure(
        fixture(binary),
        &format!("listeners:\n  - {{ name: extra, type: socks, port: {extra_port} }}\n"),
    )
    .await;
    let prefixes = [
        format!("port {controller_port} is not available (external-controller on 127.0.0.1)"),
        format!("port {lan_port} is not available (mixed-port on 0.0.0.0)"),
        format!("port {extra_port} is not available (listener extra on 0.0.0.0)"),
    ];
    let errors = [controller_error, lan_error, extra_error];
    assert_eq!(
        errors
            .iter()
            .zip(&prefixes)
            .map(|(error, prefix)| error.starts_with(prefix))
            .collect::<Vec<_>>(),
        vec![true; 3],
        "{errors:#?}"
    );
}

#[tokio::test]
async fn attaches_without_owning_the_core() {
    let Some(binary) = mihomo() else { return };
    let external = fixture(binary.clone());
    let socket = external.paths.home().join("external.sock");
    let mut process = tokio::process::Command::new(&binary)
        .arg("-d")
        .arg(external.paths.core_home())
        .arg("-f")
        .arg(external.paths.runtime_config())
        .arg("-ext-ctl-unix")
        .arg(&socket)
        .stdout(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let direct = Client::new(Endpoint::Unix(socket.clone())).unwrap();
    let version = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match direct.version().await {
                Ok(version) => return version.version,
                Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
            }
        }
    })
    .await
    .unwrap();
    let core = CoreSettings {
        source: CoreSource::Attach {
            endpoint: AttachEndpoint::Unix { path: socket },
            delivery: ConfigDelivery::Payload,
        },
        ..CoreSettings::default()
    };
    let supervisor = Supervisor::launch(&external.paths, &core).await.unwrap();
    assert_eq!(
        (
            supervisor.ownership(),
            supervisor.state().borrow().clone(),
            supervisor.output(),
        ),
        (
            Ownership::Attached,
            CoreState::Attached {
                version: version.clone()
            },
            Vec::<String>::new(),
        )
    );
    supervisor.shutdown().await;
    assert_eq!(direct.version().await.unwrap().version, version);
    process.kill().await.unwrap();
}

/// A core an earlier run of the app left behind when it was killed outright, still on the app's
/// controller socket and ports: the next start stops it and runs its own.
#[tokio::test]
async fn stops_the_core_a_killed_app_left_behind() {
    use nix::{sys::signal, unistd::Pid};

    let Some(binary) = mihomo() else { return };
    let fixture = fixture(binary.clone());
    let socket = fixture.paths.controller_socket();
    std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
    // Started in the background of a shell that exits at once, so it is nobody's child here.
    let spawned = std::process::Command::new("/bin/sh")
        .arg("-c")
        .arg(r#""$0" -d "$1" -f "$2" -ext-ctl-unix "$3" >/dev/null 2>&1 & echo $!"#)
        .arg(&binary)
        .arg(fixture.paths.core_home())
        .arg(fixture.paths.runtime_config())
        .arg(&socket)
        .output()
        .unwrap();
    let left_behind = Pid::from_raw(
        String::from_utf8_lossy(&spawned.stdout)
            .trim()
            .parse()
            .unwrap(),
    );
    let client = Client::new(Endpoint::Unix(socket)).unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while client
            .configs()
            .await
            .ok()
            .map(|configs| configs.mixed_port)
            != Some(fixture.core.mixed_port)
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    let launched = Supervisor::launch(&fixture.paths, &fixture.core).await;
    let outcome = (
        launched
            .as_ref()
            .map(|supervisor| matches!(*supervisor.state().borrow(), CoreState::Running { .. }))
            .map_err(ToString::to_string),
        signal::kill(left_behind, None).is_ok(),
    );
    // Whatever the outcome, nothing outlives the test.
    let _ = signal::kill(left_behind, signal::Signal::SIGKILL);
    if let Ok(supervisor) = launched {
        supervisor.shutdown().await;
    }
    assert_eq!(outcome, (Ok(true), false));
}
