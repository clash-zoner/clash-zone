//! `cargo xtask e2e`: the test suites (which start their own isolated cores), then the real app
//! under Xvfb with software Vulkan against a throwaway home: the core must come up, and SIGTERM
//! must stop it and leave nothing behind. Run inside `nix develop`.

use std::{
    fs,
    net::TcpListener,
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

fn status(command: &mut Command) -> Result<(), String> {
    let shown = format!("{command:?}");
    match command.status() {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(format!("{shown} failed: {status}")),
        Err(error) => Err(format!("{shown} could not run: {error}")),
    }
}

/// Processes whose command line contains every one of `needles`.
fn running(needles: &[&str]) -> Vec<u32> {
    fs::read_dir("/proc")
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .filter_map(|entry| entry.file_name().to_str()?.parse::<u32>().ok())
                .filter(|pid| {
                    let line = fs::read(format!("/proc/{pid}/cmdline"))
                        .map(|bytes| String::from_utf8_lossy(&bytes).replace('\0', " "))
                        .unwrap_or_default();
                    needles.iter().all(|needle| line.contains(needle))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn wait_for(what: &str, limit: Duration, check: impl Fn() -> bool) -> Result<(), String> {
    let deadline = Instant::now() + limit;
    while !check() {
        match Instant::now() < deadline {
            true => thread::sleep(Duration::from_millis(200)),
            false => return Err(format!("{what} within {limit:?}")),
        }
    }
    Ok(())
}

/// Stops the child processes when the run ends, whichever way it ends.
struct Reaper(Vec<Child>);

impl Drop for Reaper {
    fn drop(&mut self) {
        self.0.iter_mut().for_each(|child| {
            let _ = child.kill();
            let _ = child.wait();
        });
    }
}

fn gui_smoke(workspace: &Path, mihomo: &str) -> Result<(), String> {
    status(
        Command::new("cargo")
            .args(["build", "-p", "clash-zone"])
            .current_dir(workspace),
    )?;
    let home = std::env::temp_dir().join(format!("clash-zone-e2e-{}", std::process::id()));
    fs::create_dir_all(&home).map_err(|error| error.to_string())?;
    let free_port = || {
        TcpListener::bind("127.0.0.1:0")
            .and_then(|listener| listener.local_addr())
            .map(|address| address.port())
            .map_err(|error| error.to_string())
    };
    let (port, unlock_port) = (free_port()?, free_port()?);
    fs::write(
        home.join("settings.toml"),
        format!("[core]\nmixed-port = {port}\nunlock-port = {unlock_port}\n[core.source]\nkind = \"managed\"\nbinary = \"{mihomo}\"\n"),
    )
    .map_err(|error| error.to_string())?;
    let display = (90..140)
        .find(|number| !Path::new(&format!("/tmp/.X11-unix/X{number}")).exists())
        .ok_or("no free X display number")?;
    let mut reaper = Reaper(Vec::new());
    reaper.0.push(
        Command::new("Xvfb")
            .args([
                format!(":{display}").as_str(),
                "-screen",
                "0",
                "1280x800x24",
                "-nolisten",
                "tcp",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| format!("Xvfb: {error}"))?,
    );
    wait_for("Xvfb to start", Duration::from_secs(10), || {
        Path::new(&format!("/tmp/.X11-unix/X{display}")).exists()
    })?;
    let home_text = home.to_string_lossy().into_owned();
    let core_marker = format!("{home_text}/core");
    let app = Command::new(workspace.join("target/debug/clash-zone"))
        .arg("--home")
        .arg(&home)
        .env("DISPLAY", format!(":{display}"))
        .env(
            "VK_ICD_FILENAMES",
            std::env::var("CLASH_ZONE_E2E_VK_ICD").unwrap_or_default(),
        )
        .env_remove("WAYLAND_DISPLAY")
        // No desktop detected: the run never touches the real system proxy.
        .env_remove("XDG_CURRENT_DESKTOP")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("clash-zone: {error}"))?;
    let pid = app.id();
    reaper.0.push(app);
    let outcome = wait_for("the managed core to start", Duration::from_secs(30), || {
        !running(&[mihomo, &core_marker]).is_empty() && home.join("core/mihomo.sock").exists()
    })
    .and_then(|()| status(Command::new("kill").args(["-TERM", &pid.to_string()])))
    .and_then(|()| {
        wait_for(
            "the app to exit after SIGTERM",
            Duration::from_secs(15),
            || {
                !Path::new(&format!("/proc/{pid}")).exists()
                    || fs::read_to_string(format!("/proc/{pid}/stat"))
                        .is_ok_and(|stat| stat.contains(") Z "))
            },
        )
    })
    .and_then(|()| {
        wait_for(
            "the core to stop with the app",
            Duration::from_secs(5),
            || running(&[mihomo, &core_marker]).is_empty(),
        )
    });
    drop(reaper);
    // A core the app failed to stop would outlive the run, holding its ports; `outcome` already
    // reports the failure.
    running(&[mihomo, &core_marker])
        .into_iter()
        .for_each(|pid| {
            let _ = Command::new("kill")
                .args(["-KILL", &pid.to_string()])
                .status();
        });
    let _ = fs::remove_dir_all(&home);
    outcome.map(|()| println!("GUI smoke: the core started, and SIGTERM stopped app and core"))
}

pub fn run(workspace: &Path) -> Result<(), String> {
    let mihomo = std::env::var("MIHOMO_BIN")
        .map_err(|_| "MIHOMO_BIN is unset: run inside `nix develop`".to_owned())?;
    status(
        Command::new("cargo")
            .args(["test", "--workspace"])
            .current_dir(workspace),
    )?;
    gui_smoke(workspace, &mihomo)
}
