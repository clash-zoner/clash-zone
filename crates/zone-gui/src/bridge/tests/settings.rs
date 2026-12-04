//! Settings changes as the worker takes them, against a stand-in for an attached core.

use std::time::Duration;

use mihomo_client::Mode;
use zone_core::{AppPaths, CoreSettings, CoreState, Settings};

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
        while !matches!(
            window.events.recv().await,
            Some(Event::Core(CoreState::Attached { .. }))
        ) {}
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
