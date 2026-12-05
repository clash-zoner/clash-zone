//! The headless run end to end: the app's binary in a temp home, running the devshell's mihomo
//! (`MIHOMO_BIN`) without touching the desktop; skipped without it.
//! Setup failures should abort a test loudly, so test helpers may `unwrap`.
#![allow(clippy::unwrap_used)]

use std::{
    io::Read as _,
    net::{TcpListener, TcpStream},
    os::unix::process::CommandExt as _,
    path::PathBuf,
    process::{Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

use nix::{
    sys::signal::{Signal, kill, killpg},
    unistd::Pid,
};

/// How long a stop may take: the core stopping, not a download running out its timeouts.
const STOP_WITHIN: Duration = Duration::from_secs(10);

/// The process group the app runs in with its core. Killed when the test ends, so a test that
/// fails half-way, such as before the app was asked to stop, leaves neither of them running;
/// once both are gone there is nothing left to kill.
struct Group(Pid);

impl Drop for Group {
    fn drop(&mut self) {
        let _ = killpg(self.0, Signal::SIGKILL);
    }
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

#[test]
fn a_signal_stops_a_headless_run_in_the_middle_of_a_profile_update() {
    let Some(mihomo) = std::env::var_os("MIHOMO_BIN").map(PathBuf::from) else {
        eprintln!("MIHOMO_BIN is unset; skipping headless test");
        return;
    };
    // A subscription server that takes every connection and never answers it.
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/sub", server.local_addr().unwrap());
    let (asked, fetching) = mpsc::channel();
    std::thread::spawn(move || {
        let held: Vec<TcpStream> = server
            .incoming()
            .map_while(Result::ok)
            .inspect(|_| {
                let _ = asked.send(());
            })
            .collect();
        drop(held);
    });
    let home = tempfile::tempdir().unwrap();
    let mixed_port = free_port();
    std::fs::write(
        home.path().join("settings.toml"),
        format!(
            "[core]\nmixed-port = {mixed_port}\nunlock-port = {unlock_port}\n\n\
             [core.source]\nkind = \"managed\"\nbinary = {mihomo:?}\n",
            unlock_port = free_port(),
        ),
    )
    .unwrap();
    // Never updated, so due as soon as the core runs.
    let id = "0123456789abcdef0123456789abcdef";
    std::fs::create_dir_all(home.path().join("profiles")).unwrap();
    std::fs::write(
        home.path().join("profiles").join(format!("{id}.yaml")),
        "rules:\n  - MATCH,DIRECT\n",
    )
    .unwrap();
    std::fs::write(
        home.path().join("profiles.toml"),
        format!(
            "[[profiles]]\nid = \"{id}\"\nname = \"hangs\"\nupdated-at = 0\n\n\
             [profiles.source]\nkind = \"remote\"\nurl = \"{url}\"\n\n\
             [profiles.source.update]\nkind = \"every\"\nminutes = 60\n"
        ),
    )
    .unwrap();
    // In a process group of its own with the core it starts, so a run that does not stop can be
    // killed with its core.
    let mut app = Command::new(env!("CARGO_BIN_EXE_clash-zone"))
        .args(["--headless", "--no-desktop", "--home"])
        .arg(home.path())
        .process_group(0)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let pid = Pid::from_raw(app.id().try_into().unwrap());
    let _group = Group(pid);
    // The update is under way once the server is asked for the subscription.
    fetching.recv_timeout(Duration::from_secs(20)).unwrap();
    let asked_at = Instant::now();
    kill(pid, Signal::SIGTERM).unwrap();
    let exited = loop {
        match (app.try_wait().unwrap(), asked_at.elapsed() < STOP_WITHIN) {
            (Some(status), _) => break Some(status.success()),
            (None, true) => std::thread::sleep(Duration::from_millis(50)),
            (None, false) => {
                killpg(pid, Signal::SIGKILL).unwrap();
                app.wait().unwrap();
                break None;
            }
        }
    };
    let mut printed = String::new();
    app.stdout
        .take()
        .unwrap()
        .read_to_string(&mut printed)
        .unwrap();
    // It exits as `run` returns, after the session's shutdown stopped the core.
    assert_eq!(
        (
            exited,
            printed.lines().last(),
            TcpStream::connect(("127.0.0.1", mixed_port)).is_ok()
        ),
        (Some(true), Some("shutting down"), false),
        "{printed}"
    );
}
