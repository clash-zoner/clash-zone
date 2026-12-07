//! The ports the core listens on: reloads that move them, and the mixed port the session reports,
//! against a real mihomo (`MIHOMO_BIN`, set by the devshell); skipped without it. Desktop
//! integration is always disabled here.
#![allow(clippy::unwrap_used)]

mod support;

use std::net::TcpListener;

use zone_core::{CoreSettings, DesktopIntegration, ProfileStore, Session, Settings};

use support::{attach_with, home, own_config_core};

const PROFILE: &str = "proxies:\n  - { name: local, type: direct }\nrules:\n  - MATCH,DIRECT\n";

#[tokio::test]
async fn a_mixed_port_the_core_cannot_open_leaves_the_config_it_runs() {
    // Root may bind port 1, which stands here for a port only the core finds it cannot open.
    if nix::unistd::geteuid().is_root() {
        eprintln!("running as root; skipping the reload port test");
        return;
    }
    let Some((_dir, paths)) = home() else { return };
    let mut session = Session::start(paths.clone(), DesktopIntegration::Disabled)
        .await
        .unwrap();
    let before = session.settings().clone();
    let last_good = paths.core_home().join("runtime.last-good.yaml");
    let recovery = std::fs::read_to_string(&last_good).unwrap();
    // A port another program holds, which the check before the reload names, and a privileged
    // one, which that check leaves to the core and the core then does not open.
    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    let held = taken.local_addr().unwrap().port();
    let mut outcomes = Vec::new();
    for port in [held, 1] {
        let outcome = session
            .save_settings(Settings {
                core: CoreSettings {
                    mixed_port: port,
                    ..before.core.clone()
                },
                ..before.clone()
            })
            .await;
        outcomes.push((
            // Up to the system's own wording of the error.
            outcome.map_err(|error| error.to_string().split("): ").next().map(str::to_owned)),
            [
                session.settings().clone(),
                Settings::load(&paths.settings_file()).unwrap(),
            ],
            session.client().configs().await.unwrap().mixed_port,
            std::fs::read_to_string(&last_good).unwrap() == recovery,
        ));
    }
    session.shutdown().await;
    let kept = |error: String| {
        (
            Err(Some(error)),
            [before.clone(), before.clone()],
            before.core.mixed_port,
            true,
        )
    };
    assert_eq!(
        outcomes,
        [
            kept(format!(
                "the core keeps its config, because port {held} is not available (mixed-port on \
                 127.0.0.1"
            )),
            kept("the core did not open mixed-port 1; its log says why".to_owned()),
        ]
    );
}

#[tokio::test]
async fn the_mixed_port_is_the_one_the_core_reports_or_the_settings_one_when_it_does_not_answer() {
    let Some((dir, paths)) = home() else { return };
    let (mut process, source, core) = own_config_core(dir.path()).await;
    attach_with(&paths, source);
    let store = ProfileStore::open(paths.clone()).unwrap();
    let profile = store.add_local("Local", PROFILE).unwrap();
    store.set_active(&profile.id).unwrap();
    // An overlay saved half-way: the active profile no longer builds, so the core keeps its own
    // config, and with it its own mixed port.
    std::fs::create_dir_all(paths.overlays_dir()).unwrap();
    std::fs::write(
        paths
            .overlays_dir()
            .join(format!("{}.yaml", profile.id.as_str())),
        "prepend: [\n",
    )
    .unwrap();
    let session = Session::start(paths, DesktopIntegration::Disabled)
        .await
        .unwrap();
    let own = core.configs().await.unwrap().mixed_port;
    let answering = session
        .mixed_port()
        .await
        .map_err(|error| error.to_string());
    process.kill().await.unwrap();
    let gone = session
        .mixed_port()
        .await
        .map_err(|error| error.to_string());
    let settings = session.settings().core.mixed_port;
    session.shutdown().await;
    assert_eq!(
        (own == settings, answering, gone),
        (false, Ok(own), Ok(settings))
    );
}

#[tokio::test]
async fn the_unlock_port_cannot_be_the_mixed_port() {
    let Some((_dir, paths)) = home() else { return };
    let mut session = Session::start(paths.clone(), DesktopIntegration::Disabled)
        .await
        .unwrap();
    let before = session.settings().clone();
    let outcome = session
        .save_settings(Settings {
            core: CoreSettings {
                unlock_port: before.core.mixed_port,
                ..before.core.clone()
            },
            ..before.clone()
        })
        .await;
    let kept = (
        session.settings().clone(),
        Settings::load(&paths.settings_file()).unwrap(),
    );
    session.shutdown().await;
    assert_eq!(
        (outcome.map_err(|error| error.to_string()), kept),
        (
            Err(format!(
                "the mixed port and the unlock check port cannot both be {}",
                before.core.mixed_port
            )),
            (before.clone(), before)
        )
    );
}

/// The unlock listener is added to every config; a profile's own listener on its port is as much
/// a clash, which the core only logs and which the preflight finds in the whole config.
#[tokio::test]
async fn two_listeners_on_one_port_leave_the_config_the_core_runs() {
    let Some((_dir, paths)) = home() else { return };
    let mut session = Session::start(paths, DesktopIntegration::Disabled)
        .await
        .unwrap();
    let port = session.settings().core.mixed_port;
    let unlock = session.settings().core.unlock_port;
    let profile = session
        .profiles()
        .add_local(
            "Clash",
            &format!(
                "proxies:\n  - {{ name: local, type: direct }}\n\
                 listeners:\n  - {{ name: own, type: socks, port: {unlock}, listen: 127.0.0.1 }}\n\
                 rules:\n  - MATCH,DIRECT\n"
            ),
        )
        .unwrap();
    let outcome = session.activate_profile(&profile.id).await;
    let active = session.profiles().active();
    let running = session.client().configs().await.unwrap().mixed_port;
    session.shutdown().await;
    assert_eq!(
        (outcome.map_err(|error| error.to_string()), active, running),
        (
            Err(format!(
                "the core keeps its config, because listener own (127.0.0.1) and listener \
                 clash-zone-unlock (127.0.0.1) both listen on port {unlock}"
            )),
            None,
            port
        )
    );
}

/// A listener the core holds on `127.0.0.1`, widened to every interface while another program
/// listens on `127.0.0.2` on its port: the core cannot open it there, and the reload goes back to
/// the config it ran, where the listener is still open.
#[tokio::test]
async fn a_listener_widened_onto_a_taken_address_leaves_the_config_the_core_runs() {
    let Some((_dir, paths)) = home() else { return };
    let mut session = Session::start(paths, DesktopIntegration::Disabled)
        .await
        .unwrap();
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let profile = |listen: &str| {
        format!(
            "proxies:\n  - {{ name: local, type: direct }}\n\
             listeners:\n  - {{ name: own, type: socks, port: {port}, listen: {listen} }}\n\
             rules:\n  - MATCH,DIRECT\n"
        )
    };
    let id = session
        .profiles()
        .add_local("Own", &profile("127.0.0.1"))
        .unwrap()
        .id;
    session.activate_profile(&id).await.unwrap();
    let _other = TcpListener::bind(("127.0.0.2", port)).unwrap();
    let widened = session
        .edit_profile(&id, &profile("0.0.0.0"))
        .await
        .map_err(|error| error.to_string());
    let still_open = std::net::TcpStream::connect(("127.0.0.1", port)).is_ok();
    session.shutdown().await;
    assert_eq!(
        (widened, still_open),
        (
            Err(format!(
                "the core did not open listener own {port}; its log says why"
            )),
            true
        )
    );
}
