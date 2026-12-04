//! The core generation moves on before the worker leaves a core, so a task that talked to that
//! core reports nothing once the worker has begun to replace it (`specs/CoreGeneration.tla`).

use std::{collections::HashMap, time::Duration};

use zone_core::{AppPaths, CoreSettings, CoreState, Settings};

use super::{Answers, FakeCore, Window, free_port, start};
use crate::{
    bridge::{Command, DelayTarget, Event, SettingsChange, stop::Lifecycle},
    store::Store,
};

const ONE_PROXY: &str = r#"{"proxies":{"node":{"name":"node","type":"Direct"}}}"#;

/// Settings attached to `core`.
fn attached_to(core: &FakeCore) -> Settings {
    Settings {
        core: CoreSettings {
            source: core.attached(),
            mixed_port: free_port(),
            ..CoreSettings::default()
        },
        ..Settings::default()
    }
}

/// Take in the worker's events until the core is attached, then start a delay test of `node`
/// on `core`, as the proxies page does, and wait for the core to be asked.
async fn testing_node(window: &mut Window, core: &FakeCore) -> Store {
    let mut store = Store::default();
    while let Some(event) = window.events.recv().await {
        let attached = matches!(event, Event::Core(CoreState::Attached { .. }));
        store.apply(event);
        if attached {
            break;
        }
    }
    store.mark_testing(["node".to_owned()]);
    window
        .commands
        .send(Command::TestDelay(DelayTarget::Proxy("node".into())))
        .unwrap();
    while !core.asked_for("/proxies/node/delay") {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    store
}

/// Stop the worker and take in the rest of its events.
async fn stopped(mut window: Window, mut store: Store) -> Store {
    window.lifecycle.send(Lifecycle::Stopping).unwrap();
    while let Some(event) = window.events.recv().await {
        store.apply(event);
    }
    store
}

/// A delay test still running when the core restarts reports nothing: what it measured went
/// through the core that stopped.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delay_test_across_a_core_restart_reports_nothing() {
    let core = FakeCore::start(ONE_PROXY, Duration::from_millis(800)).await;
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    attached_to(&core).save(&paths.settings_file()).unwrap();
    let (worker, mut window) = start(&paths).await;
    let script = async {
        let store = testing_node(&mut window, &core).await;
        window.commands.send(Command::RestartCore).unwrap();
        // Long enough for the delay test to answer, and whatever follows it.
        tokio::time::sleep(Duration::from_millis(1500)).await;
        stopped(window, store).await
    };
    let (finished, store) = tokio::join!(worker, script);
    assert_eq!(
        (finished.is_ok(), core.asked_for("/restart"), store.delays),
        (true, true, HashMap::new())
    );
}

/// A settings change that moves to another core: the old core's delay test answers while the
/// worker is still attaching to the new core, and that answer is dropped.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_from_the_old_core_during_a_switch_is_dropped() {
    let old = FakeCore::start(ONE_PROXY, Duration::from_millis(300)).await;
    let new = FakeCore::answering(Answers {
        proxies: ONE_PROXY,
        delay_after: Duration::ZERO,
        version_after: Duration::from_millis(1200),
        data_after: Duration::ZERO,
        mixed_port: None,
    })
    .await;
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    let settings = attached_to(&old);
    settings.save(&paths.settings_file()).unwrap();
    let (worker, mut window) = start(&paths).await;
    let script = async {
        let store = testing_node(&mut window, &old).await;
        window
            .commands
            .send(Command::SaveSettings(Box::new(SettingsChange {
                base: settings.clone(),
                next: Settings {
                    core: CoreSettings {
                        source: new.attached(),
                        ..settings.core.clone()
                    },
                    ..settings.clone()
                },
            })))
            .unwrap();
        // The old core answers at 300 ms; the new one tells its version at 1200 ms.
        tokio::time::sleep(Duration::from_millis(2000)).await;
        stopped(window, store).await
    };
    let (finished, store) = tokio::join!(worker, script);
    assert_eq!(
        (finished.is_ok(), new.asked_for("/proxies"), store.delays),
        (true, true, HashMap::new())
    );
}
