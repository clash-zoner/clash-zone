//! The actor that owns a managed mihomo process: start, readiness, crash restarts, stop.

use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};

use mihomo_client::Client;
use nix::{sys::signal, unistd::Pid};
use tokio::{
    process::{Child, Command as Process},
    sync::{mpsc, oneshot, watch},
};

use super::{orphan, output::OutputRing, preflight};
use crate::{
    events::CoreState,
    runtime::{self, ListenerKey},
};

/// Give up restarting after this many failures in a row.
const MAX_ATTEMPTS: u32 = 5;
/// A core that stayed up this long resets the failure count.
const STABLE_AFTER: Duration = Duration::from_secs(30);
/// How long a new core may take to load its config and answer on its controller.
///
/// The plan said 3 s, but a core started while the machine is busy loads its config much more
/// slowly: with 3 s, 39 of 40 starts failed while a build ran. The whole wait is bounded by this,
/// including a controller request still in flight.
pub(super) const READY_WITHIN: Duration = Duration::from_secs(10);
/// How long a core may take to exit after SIGTERM before it is killed.
pub(super) const STOP_GRACE: Duration = Duration::from_secs(3);
/// The shell that starts the core with [`PRIVATE_UMASK`]; POSIX systems all have it at this path.
const SHELL: &str = "/bin/sh";
/// Run as `sh -c PRIVATE_UMASK <core> <args>…`: set a private umask, then replace the shell with
/// the core.
const PRIVATE_UMASK: &str = r#"umask 077; exec "$0" "$@""#;

/// Requests to the actor.
pub(crate) enum Command {
    Restart,
    Stop(oneshot::Sender<()>),
}

/// Everything needed to (re)start the core.
pub(crate) struct Launch {
    pub binary: PathBuf,
    pub home: PathBuf,
    pub config: PathBuf,
    pub socket: PathBuf,
    pub client: Client,
    /// [`READY_WITHIN`], or less in tests.
    pub ready_within: Duration,
}

/// What ended a running core.
enum Ending {
    Exited(String),
    Command(Option<Command>),
}

pub(crate) async fn run(
    launch: Launch,
    mut commands: mpsc::Receiver<Command>,
    state: watch::Sender<CoreState>,
    output: OutputRing,
) {
    // Before the first start only: a restart follows a core this run stopped, and a relaunch one
    // the session stopped before it launched this supervisor.
    orphan::stop_left_behind(&launch.socket).await;
    let mut attempt = 0;
    loop {
        state.send_replace(CoreState::Starting);
        let reason = match start(&launch, &output).await {
            Ok((mut child, version)) => {
                state.send_replace(CoreState::Running { version });
                let since = Instant::now();
                let ending = tokio::select! {
                    exit = child.wait() => Ending::Exited(match exit {
                        Ok(status) => format!("mihomo exited ({status})\n{}", output.tail(5)),
                        Err(error) => format!("mihomo could not be awaited: {error}"),
                    }),
                    command = commands.recv() => Ending::Command(command),
                };
                match ending {
                    Ending::Exited(reason) => {
                        attempt = match since.elapsed() >= STABLE_AFTER {
                            true => 0,
                            false => attempt,
                        };
                        reason
                    }
                    Ending::Command(Some(Command::Restart)) => {
                        terminate(&mut child).await;
                        attempt = 0;
                        continue;
                    }
                    Ending::Command(Some(Command::Stop(done))) => {
                        terminate(&mut child).await;
                        state.send_replace(CoreState::Stopped);
                        let _ = done.send(());
                        return;
                    }
                    Ending::Command(None) => {
                        terminate(&mut child).await;
                        state.send_replace(CoreState::Stopped);
                        return;
                    }
                }
            }
            Err(reason) => reason,
        };
        attempt += 1;
        tracing::warn!(attempt, %reason, "managed core stopped unexpectedly");
        let next = match attempt > MAX_ATTEMPTS {
            true => {
                state.send_replace(CoreState::Failed { reason });
                commands.recv().await
            }
            false => {
                let after = Duration::from_secs(1 << (attempt - 1).min(4));
                state.send_replace(CoreState::Restarting {
                    attempt,
                    after,
                    reason,
                });
                tokio::select! {
                    () = tokio::time::sleep(after) => Some(Command::Restart),
                    command = commands.recv() => command,
                }
            }
        };
        match next {
            Some(Command::Restart) => {
                attempt = match attempt > MAX_ATTEMPTS {
                    true => 0,
                    false => attempt,
                };
            }
            Some(Command::Stop(done)) => {
                state.send_replace(CoreState::Stopped);
                let _ = done.send(());
                return;
            }
            None => {
                state.send_replace(CoreState::Stopped);
                return;
            }
        }
    }
}

/// Spawn the core and wait until its controller answers; on failure the reason names the cause.
///
/// The ports come from the runtime config the core is about to load, read on every start, so
/// that an overlay's extra listeners and LAN access are checked as mihomo will bind them.
#[tracing::instrument(level = "debug", skip_all, fields(binary = %launch.binary.display()))]
async fn start(launch: &Launch, output: &OutputRing) -> Result<(Child, String), String> {
    let listeners = std::fs::read_to_string(&launch.config)
        .map_err(|error| error.to_string())
        .and_then(|yaml| runtime::listeners(&yaml).map_err(|error| error.to_string()))
        .map_err(|error| format!("could not read {}: {error}", launch.config.display()))?;
    // Nothing is running yet that could hold one of them.
    preflight::check(&listeners, &[])?;
    let mixed_port = listeners
        .iter()
        .find(|listener| listener.key == ListenerKey::MixedPort)
        .map_or(0, |listener| listener.address.port());
    match std::fs::remove_file(&launch.socket) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("stale controller socket: {error}")),
    }
    // A missing core would only show as the shell's exit status below. A bare name such as
    // `mihomo` is left to the shell, which looks it up on `PATH`.
    match launch.binary.parent().map(Path::as_os_str) {
        Some(dir) if !dir.is_empty() => {
            std::fs::metadata(&launch.binary)
                .map_err(|error| format!("could not run {}: {error}", launch.binary.display()))?;
        }
        Some(_) | None => {}
    }
    // mihomo creates its cache, provider files and databases with the umask it inherits, and the
    // app's may let other users read them. The shell sets a private one and then `exec`s the
    // core, so the child's pid stays the core's own for SIGTERM, and a TUN wrapper still gets its
    // file capabilities, which come with its own exec.
    let mut child = Process::new(SHELL)
        .arg("-c")
        .arg(PRIVATE_UMASK)
        .arg(&launch.binary)
        .arg("-d")
        .arg(&launch.home)
        .arg("-f")
        .arg(&launch.config)
        .arg("-ext-ctl-unix")
        .arg(&launch.socket)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| format!("could not run {SHELL}: {error}"))?;
    if let Some(pipe) = child.stdout.take() {
        output.drain(pipe);
    }
    if let Some(pipe) = child.stderr.take() {
        output.drain(pipe);
    }
    // Why the core was not ready at the last look, for the message when the wait runs out.
    let mut pending = String::from("the controller did not answer");
    let waited = tokio::time::timeout(launch.ready_within, async {
        loop {
            if let Ok(Some(status)) = child.try_wait() {
                return Err(format!("mihomo exited ({status})\n{}", output.tail(5)));
            }
            // mihomo answers on its controller before it has applied its config, and it applies
            // rules and proxies before opening its listeners: the configured mixed port showing
            // up in `/configs` is the first sign the config is in place.
            let loaded = match launch.client.version().await {
                Ok(version) => match launch.client.configs().await {
                    Ok(configs) if configs.mixed_port == mixed_port => Ok(version.version),
                    Ok(configs) => Err(format!(
                        "the config was not applied (mixed port {} instead of {mixed_port})",
                        configs.mixed_port
                    )),
                    Err(error) => Err(error.to_string()),
                },
                Err(error) => Err(error.to_string()),
            };
            match loaded {
                Ok(version) => return Ok(version),
                Err(error) => {
                    pending = error;
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
        }
    })
    .await;
    match waited {
        Ok(Ok(version)) => Ok((child, version)),
        Ok(Err(exited)) => Err(exited),
        Err(_) => {
            terminate(&mut child).await;
            Err(format!(
                "mihomo was not ready within {:?}: {pending}",
                launch.ready_within
            ))
        }
    }
}

/// Ask the core to exit, then kill it if it is still running after the grace period.
async fn terminate(child: &mut Child) {
    let pid = child
        .id()
        .and_then(|id| i32::try_from(id).ok())
        .map(Pid::from_raw);
    if let Some(Ok(())) = pid.map(|pid| signal::kill(pid, signal::Signal::SIGTERM)) {
        match tokio::time::timeout(STOP_GRACE, child.wait()).await {
            Ok(_) => return,
            Err(_) => tracing::warn!("mihomo ignored SIGTERM; killing it"),
        }
    }
    let _ = child.kill().await;
}

#[cfg(test)]
mod tests {
    use std::{
        os::unix::fs::PermissionsExt as _,
        time::{Duration, Instant},
    };

    use mihomo_client::{Client, Endpoint};
    use tokio::{net::UnixListener, process::Child};

    use super::{Launch, start};
    use crate::supervisor::output::OutputRing;

    /// A launch in `dir` of a stand-in core running `script`, with `config` as its runtime config.
    fn stand_in(dir: &std::path::Path, script: &str, config: &str) -> Launch {
        let binary = dir.join("mihomo");
        std::fs::write(&binary, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(dir.join("runtime.yaml"), config).unwrap();
        let socket = dir.join("mihomo.sock");
        Launch {
            binary,
            home: dir.to_owned(),
            config: dir.join("runtime.yaml"),
            socket: socket.clone(),
            client: Client::new(Endpoint::Unix(socket)).unwrap(),
            ready_within: Duration::from_secs(1),
        }
    }

    #[tokio::test]
    async fn leaves_a_port_this_process_may_not_bind_to_the_core() {
        let dir = tempfile::tempdir().unwrap();
        // Port 1 is privileged; the stand-in exits at once, as a core without the right would.
        let launch = stand_in(
            dir.path(),
            "exit 1",
            "mixed-port: 0\nexternal-controller: 127.0.0.1:1\n",
        );
        let outcome = start(&launch, &OutputRing::default()).await;
        assert_eq!(
            outcome
                .map(|(_, version)| version)
                .map_err(|reason| reason.starts_with("mihomo exited")),
            Err(true)
        );
    }

    #[tokio::test]
    async fn a_port_taken_only_on_ipv6_stops_a_core_that_listens_on_every_interface() {
        // Taken on `[::1]`: free on `0.0.0.0`, but not on `[::]`, where mihomo binds every
        // interface. A host without IPv6 has nothing to check here.
        let Ok(taken) = std::net::TcpListener::bind("[::1]:0") else {
            eprintln!("no IPv6 loopback; skipping");
            return;
        };
        let port = taken.local_addr().unwrap().port();
        let dir = tempfile::tempdir().unwrap();
        // The stand-in exits at once, as a core that cannot bind its mixed port would stop.
        let launch = stand_in(
            dir.path(),
            "exit 1",
            &format!("mixed-port: {port}\nallow-lan: true\n"),
        );
        let reason = start(&launch, &OutputRing::default())
            .await
            .map(|(_, version)| version)
            .unwrap_err();
        assert!(
            reason.starts_with(&format!(
                "port {port} is not available (mixed-port on ::): "
            )),
            "{reason}"
        );
    }

    #[tokio::test]
    async fn ports_the_core_binds_for_udp_or_its_dns_server_are_checked_too() {
        // One port held on UDP only, one on TCP only.
        let udp = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let (udp, tcp) = (
            udp.local_addr().unwrap().port(),
            tcp.local_addr().unwrap().port(),
        );
        let dir = tempfile::tempdir().unwrap();
        let mut reasons = Vec::new();
        for config in [
            format!("mixed-port: {udp}\n"),
            format!("mixed-port: 0\ndns: {{enable: true, listen: '127.0.0.1:{tcp}'}}\n"),
            format!("mixed-port: 0\ndns: {{enable: true, listen: '127.0.0.1:{udp}'}}\n"),
            // A DNS server that is off opens nothing, and the HTTP port is TCP only.
            format!("mixed-port: 0\ndns: {{enable: false, listen: '127.0.0.1:{tcp}'}}\n"),
            format!("mixed-port: 0\nport: {udp}\n"),
        ] {
            // The stand-in exits at once, as a core that could not bind would stop.
            let launch = stand_in(dir.path(), "exit 1", &config);
            let reason = start(&launch, &OutputRing::default())
                .await
                .map(|(_, version)| version)
                .unwrap_err();
            // Up to the system's own wording of the error.
            reasons.push(
                reason
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .split("): ")
                    .next()
                    .unwrap_or_default()
                    .to_owned(),
            );
        }
        assert_eq!(
            reasons,
            [
                format!("UDP port {udp} is not available (mixed-port on 127.0.0.1"),
                format!("port {tcp} is not available (dns.listen on 127.0.0.1"),
                format!("UDP port {udp} is not available (dns.listen on 127.0.0.1"),
                "mihomo exited (exit status: 1)".to_owned(),
                "mihomo exited (exit status: 1)".to_owned(),
            ]
        );
    }

    #[tokio::test]
    async fn names_a_missing_core_and_looks_a_bare_name_up_on_path() {
        let dir = tempfile::tempdir().unwrap();
        let absent = dir.path().join("absent/mihomo");
        let missing = Launch {
            binary: absent.clone(),
            ..stand_in(dir.path(), "exit 1", "mixed-port: 0\n")
        };
        // `false` is on every PATH, and exits at once like a core that does not start.
        let bare = Launch {
            binary: "false".into(),
            ..stand_in(dir.path(), "exit 1", "mixed-port: 0\n")
        };
        let first_line = |outcome: Result<(Child, String), String>| {
            outcome
                .map(|(_, version)| version)
                .map_err(|reason| reason.lines().next().unwrap_or_default().to_owned())
        };
        let outcomes = [
            first_line(start(&missing, &OutputRing::default()).await),
            first_line(start(&bare, &OutputRing::default()).await),
        ];
        assert_eq!(
            outcomes,
            [
                Err(format!(
                    "could not run {}: No such file or directory (os error 2)",
                    absent.display()
                )),
                Err("mihomo exited (exit status: 1)".to_owned()),
            ]
        );
    }

    #[tokio::test]
    async fn the_core_is_ready_once_its_controller_shows_the_config_applied() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let dir = tempfile::tempdir().unwrap();
        let launch = stand_in(
            dir.path(),
            "exec sleep 30",
            &format!("mixed-port: {port}\n"),
        );
        let socket = launch.socket.clone();
        let begun = Instant::now();
        let applied = Duration::from_millis(800);
        // A controller that answers at once, as mihomo does, and shows the config's mixed port
        // only from `applied` on. It binds once `start` has removed the stale socket.
        let controller = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(200)).await;
            let listener = UnixListener::bind(&socket).unwrap();
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = [0_u8; 1024];
                let read = stream.read(&mut request).await.unwrap_or_default();
                let configs = String::from_utf8_lossy(&request[..read]).contains("/configs");
                let body = match (configs, begun.elapsed() >= applied) {
                    (true, true) => {
                        format!(r#"{{"mixed-port":{port},"mode":"rule","log-level":"info"}}"#)
                    }
                    (true, false) => r#"{"mixed-port":0,"mode":"rule","log-level":"info"}"#.into(),
                    (false, _) => r#"{"version":"stand-in"}"#.into(),
                };
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
                     Connection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(reply.as_bytes()).await;
            }
        });
        let outcome = start(&launch, &OutputRing::default()).await;
        let ready_after = begun.elapsed();
        controller.abort();
        assert_eq!(
            (outcome.map(|(_, version)| version), ready_after >= applied),
            (Ok("stand-in".to_owned()), true)
        );
    }

    #[tokio::test]
    async fn gives_up_on_time_while_the_controller_hangs() {
        let dir = tempfile::tempdir().unwrap();
        let launch = stand_in(dir.path(), "exec sleep 30", "mixed-port: 0\n");
        let socket = launch.socket.clone();
        // A controller that takes connections and never answers, bound once `start` has removed
        // the stale socket; every request then runs until the client's own timeout.
        let controller = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(500)).await;
            let listener = UnixListener::bind(&socket).unwrap();
            let mut held = Vec::new();
            loop {
                held.push(listener.accept().await.unwrap().0);
            }
        });
        let begun = Instant::now();
        let outcome = start(&launch, &OutputRing::default()).await;
        let elapsed = begun.elapsed();
        controller.abort();
        assert_eq!(
            (
                outcome
                    .map(|(_, version)| version)
                    .map_err(|reason| reason.starts_with("mihomo was not ready within 1s")),
                elapsed < Duration::from_secs(3),
            ),
            (Err(true), true)
        );
    }
}
