//! A change of the TCP controller or its secret reaches the core: mihomo opens the controller
//! and sets its secret at start only, so a managed core is relaunched. Against a real mihomo
//! (`MIHOMO_BIN`, set by the devshell); skipped without it. Desktop integration is always
//! disabled here.
#![allow(clippy::unwrap_used)]

#[allow(
    dead_code,
    reason = "this test binary uses only some of what the tests share"
)]
mod support;

use std::net::{SocketAddr, TcpListener};

use zone_core::{ControllerSettings, CoreSettings, DesktopIntegration, Session, Settings};

use support::{attach_with, free_port, home, own_config_core};

/// What the TCP controller at `address` answers to `GET /configs` with `secret`: `None` when
/// nothing listens there, else the status code.
async fn answer(address: SocketAddr, secret: Option<&str>) -> Option<u16> {
    let request = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .get(format!("http://{address}/configs"));
    match secret {
        Some(secret) => request.bearer_auth(secret),
        None => request,
    }
    .send()
    .await
    .ok()
    .map(|response| response.status().as_u16())
}

fn with_controller(before: &Settings, tcp: Option<SocketAddr>, secret: Option<&str>) -> Settings {
    Settings {
        core: CoreSettings {
            controller: ControllerSettings {
                tcp,
                secret: secret.map(str::to_owned),
            },
            ..before.core.clone()
        },
        ..before.clone()
    }
}

#[tokio::test]
async fn a_managed_core_follows_the_tcp_controller_and_its_secret() {
    let Some((_dir, paths)) = home() else { return };
    let mut session = Session::start(paths.clone(), DesktopIntegration::Disabled)
        .await
        .unwrap();
    let before = session.settings().clone();
    let address = SocketAddr::from(([127, 0, 0, 1], free_port()));
    let mut shown = Vec::new();
    for (tcp, secret) in [
        (Some(address), Some("first")),
        (Some(address), Some("second")),
        (None, Some("second")),
    ] {
        let saved = session
            .save_settings(with_controller(&before, tcp, secret))
            .await;
        shown.push((
            saved.map_err(|error| error.to_string()),
            answer(address, Some("first")).await,
            answer(address, Some("second")).await,
            // The app's own controller is the socket, whatever the TCP one does.
            session.client().configs().await.is_ok(),
        ));
    }
    session.shutdown().await;
    assert_eq!(
        shown,
        [
            (Ok(()), Some(200), Some(401), true),
            (Ok(()), Some(401), Some(200), true),
            (Ok(()), None, None, true),
        ]
    );
}

/// The relaunch stops the core before it starts the new one, so the controller address another
/// program holds is found by the new core's start, which the previous core, its controller and
/// secret then replace, in the settings and on disk too.
#[tokio::test]
async fn a_controller_the_core_cannot_open_brings_the_previous_core_back() {
    let Some((_dir, paths)) = home() else { return };
    let address = SocketAddr::from(([127, 0, 0, 1], free_port()));
    let before = with_controller(
        &Settings::load(&paths.settings_file()).unwrap(),
        Some(address),
        Some("first"),
    );
    before.save(&paths.settings_file()).unwrap();
    let mut session = Session::start(paths.clone(), DesktopIntegration::Disabled)
        .await
        .unwrap();
    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    let held = taken.local_addr().unwrap();
    let outcome = session
        .save_settings(with_controller(&before, Some(held), Some("second")))
        .await;
    let kept = (
        session.settings().clone(),
        Settings::load(&paths.settings_file()).unwrap(),
        session
            .client()
            .configs()
            .await
            .map(|configs| configs.mixed_port)
            .map_err(|error| error.to_string()),
        answer(address, Some("first")).await,
    );
    session.shutdown().await;
    assert_eq!(
        (
            // Up to the system's own wording of the error.
            outcome.map_err(|error| error.to_string().split("): ").next().map(str::to_owned)),
            kept
        ),
        (
            Err(Some(format!(
                "the core did not start: port {} is not available (external-controller on \
                 127.0.0.1",
                held.port()
            ))),
            (
                before.clone(),
                before.clone(),
                Ok(before.core.mixed_port),
                Some(200)
            )
        )
    );
}

/// A controller that is open already keeps the secret it started with until the core relaunches.
#[tokio::test]
async fn a_changed_secret_refuses_the_old_one() {
    let Some((_dir, paths)) = home() else { return };
    let address = SocketAddr::from(([127, 0, 0, 1], free_port()));
    let initial = with_controller(
        &Settings::load(&paths.settings_file()).unwrap(),
        Some(address),
        Some("first"),
    );
    initial.save(&paths.settings_file()).unwrap();
    let mut session = Session::start(paths, DesktopIntegration::Disabled)
        .await
        .unwrap();
    let opened = (
        answer(address, Some("first")).await,
        answer(address, Some("second")).await,
    );
    let saved = session
        .save_settings(with_controller(&initial, Some(address), Some("second")))
        .await;
    let changed = (
        saved.map_err(|error| error.to_string()),
        answer(address, Some("first")).await,
        answer(address, Some("second")).await,
    );
    session.shutdown().await;
    assert_eq!(
        (opened, changed),
        ((Some(200), Some(401)), (Ok(()), Some(401), Some(200)))
    );
}

/// A core the app did not start opens its controller as its own config says: a reload ignores the
/// keys, so the change is refused, with a profile active or not, and nothing is saved.
#[tokio::test]
async fn an_attached_core_refuses_a_change_of_its_controller() {
    let Some((dir, paths)) = home() else { return };
    let (mut process, source, core) = own_config_core(dir.path()).await;
    attach_with(&paths, source);
    let mut session = Session::start(paths.clone(), DesktopIntegration::Disabled)
        .await
        .unwrap();
    let before = session.settings().clone();
    let address = SocketAddr::from(([127, 0, 0, 1], free_port()));
    let mut shown = Vec::new();
    for activate in [false, true] {
        if activate {
            let profile = session
                .profiles()
                .add_local(
                    "Local",
                    "proxies:\n  - { name: local, type: direct }\nrules:\n  - MATCH,DIRECT\n",
                )
                .unwrap();
            session.activate_profile(&profile.id).await.unwrap();
        }
        let outcome = session
            .save_settings(with_controller(&before, Some(address), Some("secret")))
            .await;
        shown.push((
            outcome.map_err(|error| error.to_string()),
            session.settings().core.controller.clone(),
            Settings::load(&paths.settings_file())
                .unwrap()
                .core
                .controller,
            answer(address, Some("secret")).await,
        ));
    }
    let running = core.configs().await.is_ok();
    session.shutdown().await;
    process.kill().await.unwrap();
    let refused = (
        Err(
            "an attached core opens its TCP controller and takes its secret when it starts, so \
             the app cannot change them; set them in that core's own config"
                .to_owned(),
        ),
        before.core.controller.clone(),
        before.core.controller.clone(),
        None,
    );
    assert_eq!((shown, running), (vec![refused.clone(), refused], true));
}
