//! Realtime feeds the window asks for before a core runs, against a stand-in for an attached core.

use std::time::Duration;

use zone_core::{AppPaths, CoreSettings, Settings, Switch};

use super::{FakeCore, free_port, start};
use crate::bridge::{Command, Event, Feed, SettingsChange, stop::Lifecycle};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_feed_watched_before_the_core_starts_runs_once_it_does() {
    let core = FakeCore::start(r#"{"proxies":{}}"#, Duration::ZERO).await;
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    std::fs::create_dir_all(paths.settings_file().parent().unwrap()).unwrap();
    std::fs::write(paths.settings_file(), "core = [not toml").unwrap();
    let (worker, mut window) = start(&paths).await;
    let fixed = Settings {
        core: CoreSettings {
            source: core.attached(),
            mixed_port: free_port(),
            ..CoreSettings::default()
        },
        ..Settings::default()
    };
    let script = async {
        window
            .until(|event| matches!(event, Event::StartFailed(..)))
            .await;
        // The window asks for its feeds once, and drops a page's when the page closes; then the
        // settings page fixes what stopped the core.
        [
            Command::Watch(Feed::Traffic, Switch::On),
            Command::Watch(Feed::Memory, Switch::On),
            Command::Watch(Feed::Memory, Switch::Off),
            Command::SaveSettings(Box::new(SettingsChange {
                base: Settings::default(),
                next: fixed.clone(),
            })),
        ]
        .into_iter()
        .for_each(|command| window.commands.send(command).unwrap());
        // The stand-in speaks no WebSocket, so a feed that runs reports its stream lost.
        window
            .until(|event| *event == Event::FeedLost(Feed::Traffic))
            .await;
        window.lifecycle.send(Lifecycle::Stopping).unwrap();
        while window.events.recv().await.is_some() {}
    };
    let (finished, ()) = tokio::join!(worker, script);
    assert_eq!(
        (
            finished.is_ok(),
            core.asked_for("/traffic"),
            core.asked_for("/memory")
        ),
        (true, true, false)
    );
}
