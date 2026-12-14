//! Settings changes as the worker takes them, against a stand-in for an attached core.

use std::time::Duration;

use mihomo_client::Mode;
use zone_core::{AppPaths, CoreSettings, CoreState, Settings, ThemeMode};

use super::{FakeCore, free_port, start};
use crate::bridge::{Command, Event, SettingsChange, stop::Lifecycle};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_save_built_before_a_tray_change_keeps_that_change() {
    let core = FakeCore::start(r#"{"proxies":{}}"#, Duration::ZERO).await;
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    let settings = Settings {
        core: CoreSettings {
            source: core.attached(),
            mixed_port: free_port(),
            ..CoreSettings::default()
        },
        ..Settings::default()
    };
    settings.save(&paths.settings_file()).unwrap();
    let (worker, mut window) = start(&paths).await;
    let mut accented = settings.clone();
    accented.ui.accent = Some("#123456".into());
    let script = async {
        window
            .until(|event| matches!(event, Event::Core(CoreState::Attached { .. })))
            .await;
        // The tray switches the mode; the window, which has not heard of it yet, saves an
        // accent on the settings it knows.
        [
            Command::SetMode(Mode::Global),
            Command::SaveSettings(Box::new(SettingsChange {
                base: settings.clone(),
                next: accented.clone(),
            })),
        ]
        .into_iter()
        .for_each(|command| window.commands.send(command).unwrap());
        while window
            .events
            .recv()
            .await
            .is_some_and(|event| event != Event::SaveAnswered)
        {}
        window.lifecycle.send(Lifecycle::Stopping).unwrap();
        while window.events.recv().await.is_some() {}
    };
    let (finished, ()) = tokio::join!(worker, script);
    let mut expected = accented;
    expected.core.mode = Mode::Global;
    assert_eq!(
        (
            finished.is_ok(),
            Settings::load(&paths.settings_file()).unwrap()
        ),
        (true, expected)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_save_replaces_a_settings_file_that_does_not_load_and_starts_the_core() {
    let core = FakeCore::start(r#"{"proxies":{}}"#, Duration::ZERO).await;
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    std::fs::create_dir_all(paths.settings_file().parent().unwrap()).unwrap();
    std::fs::write(paths.settings_file(), "core = [not toml").unwrap();
    let (worker, mut window) = start(&paths).await;
    // Built on the defaults: the worker reported no settings.
    let fixed = Settings {
        core: CoreSettings {
            source: core.attached(),
            mixed_port: free_port(),
            ..CoreSettings::default()
        },
        ..Settings::default()
    };
    let script = async {
        let mut reported = Vec::new();
        while let Some(event) = window.events.recv().await {
            match event {
                Event::StartFailed(..) => break,
                event => reported.push(event),
            }
        }
        window
            .commands
            .send(Command::SaveSettings(Box::new(SettingsChange {
                base: Settings::default(),
                next: fixed.clone(),
            })))
            .unwrap();
        let mut attached = false;
        while let Some(event) = window.events.recv().await {
            match event {
                Event::Core(CoreState::Attached { .. }) => attached = true,
                Event::SaveAnswered => break,
                _ => {}
            }
        }
        window.lifecycle.send(Lifecycle::Stopping).unwrap();
        while window.events.recv().await.is_some() {}
        let settings_reported = reported
            .iter()
            .any(|event| matches!(event, Event::Settings(_)));
        (settings_reported, attached)
    };
    let (finished, seen) = tokio::join!(worker, script);
    assert_eq!(
        (
            finished.is_ok(),
            seen,
            Settings::load(&paths.settings_file()).unwrap()
        ),
        (true, (false, true), fixed)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_a_core_change_reloads_what_the_core_runs() {
    let core = FakeCore::start(r#"{"proxies":{}}"#, Duration::ZERO).await;
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    let settings = Settings {
        core: CoreSettings {
            source: core.attached(),
            mixed_port: free_port(),
            ..CoreSettings::default()
        },
        ..Settings::default()
    };
    settings.save(&paths.settings_file()).unwrap();
    let (worker, mut window) = start(&paths).await;
    let mut themed = settings.clone();
    themed.ui.theme = ThemeMode::Dark;
    let mut accented = themed.clone();
    accented.ui.accent = Some("#123456".into());
    let mut shared = accented.clone();
    shared.core.allow_lan = true;
    let script = async {
        // What the core was asked for while the worker took `next`, built on `base`.
        let mut asked_for = async |base: &Settings, next: &Settings| {
            let before = core.asked().len();
            window
                .commands
                .send(Command::SaveSettings(Box::new(SettingsChange {
                    base: base.clone(),
                    next: next.clone(),
                })))
                .unwrap();
            while window
                .events
                .recv()
                .await
                .is_some_and(|event| event != Event::SaveAnswered)
            {}
            // The statistics and the supervisor subscribe to connections on their own time.
            core.asked()
                .split_off(before)
                .into_iter()
                .filter(|asked| !asked.starts_with("/connections"))
                .collect::<Vec<_>>()
        };
        // The worker takes the first save once it has started and fetched what the core runs.
        asked_for(&settings, &themed).await;
        let accent = asked_for(&themed, &accented).await;
        let allow_lan = asked_for(&accented, &shared).await;
        window.lifecycle.send(Lifecycle::Stopping).unwrap();
        while window.events.recv().await.is_some() {}
        (accent, allow_lan.contains(&"/proxies".to_owned()))
    };
    let (finished, asked) = tokio::join!(worker, script);
    assert_eq!((finished.is_ok(), asked), (true, (Vec::new(), true)));
}
