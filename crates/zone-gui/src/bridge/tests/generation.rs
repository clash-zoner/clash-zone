//! The core generation moves on before the worker leaves a core, so a task that talked to that
//! core reports nothing once the worker has begun to replace it (`specs/CoreGeneration.tla`).

use std::{collections::HashMap, time::Duration};

use zone_core::{AppPaths, CoreSettings, CoreState, ProfileStore, Settings};

use super::{Answers, FakeCore, ONE_EMPTY_SNAPSHOT, Reloads, Window, free_port, start};
use crate::{
    bridge::{Command, DelayTarget, Event, SettingsChange, stop::Lifecycle},
    store::{DelayState, Store},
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

/// A profile whose node has the name of the one the core runs, as two subscriptions of one
/// provider often do.
const SAME_NAMED: &str = "proxies:\n  - { name: node, type: direct }\nrules:\n  - MATCH,node\n";

/// How the core comes to run another config.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProfileChange {
    /// The user picks another profile.
    Activate,
    /// The user reloads the running one after an edit.
    Reload,
    /// The user deletes the running one, which leaves the core on direct-only rules.
    Remove,
}

/// A profile change hands the core another config, where a node of the same name can be another
/// node: a delay test of the node before it that answers after the change is dropped.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_from_before_a_profile_change_is_dropped() {
    let (mut outcomes, mut expected) = (Vec::new(), Vec::new());
    for change in [
        ProfileChange::Activate,
        ProfileChange::Reload,
        ProfileChange::Remove,
    ] {
        let mixed_port = free_port();
        // A core that takes the configs it is handed and then serves the settings' port.
        let core = FakeCore::answering(Answers {
            proxies: ONE_PROXY,
            delay_after: Duration::from_millis(800),
            version_after: Duration::ZERO,
            data_after: Duration::ZERO,
            mixed_port: Some(mixed_port),
            reloads: Reloads::Taken,
            snapshots: ONE_EMPTY_SNAPSHOT,
        })
        .await;
        let home = tempfile::tempdir().unwrap();
        let paths = AppPaths::at(home.path());
        Settings {
            core: CoreSettings {
                source: core.attached(),
                mixed_port,
                ..CoreSettings::default()
            },
            ..Settings::default()
        }
        .save(&paths.settings_file())
        .unwrap();
        let profiles = ProfileStore::open(paths.clone()).unwrap();
        let profile = profiles.add_local("Other", SAME_NAMED).unwrap().id;
        let (command, active) = match change {
            ProfileChange::Activate => (Command::ActivateProfile(profile.clone()), Some(profile)),
            ProfileChange::Reload => {
                profiles.set_active(&profile).unwrap();
                (Command::ReloadConfig, Some(profile))
            }
            ProfileChange::Remove => {
                profiles.set_active(&profile).unwrap();
                (Command::RemoveProfile(profile), None)
            }
        };
        let (worker, mut window) = start(&paths).await;
        let script = async {
            let store = testing_node(&mut window, &core).await;
            window.commands.send(command).unwrap();
            // Long enough for the delay test to answer, and whatever follows it.
            tokio::time::sleep(Duration::from_millis(1500)).await;
            stopped(window, store).await
        };
        let (finished, store) = tokio::join!(worker, script);
        outcomes.push((change, finished.is_ok(), store.active_profile, store.delays));
        expected.push((change, true, active, HashMap::new()));
    }
    assert_eq!(outcomes, expected);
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
        reloads: Reloads::Taken,
        snapshots: ONE_EMPTY_SNAPSHOT,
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

/// A batch of delay tests whose core the worker left stops where it is, its waiting tests
/// included: their answers would be dropped, and the tests of the current core get the ten
/// slots at once instead of after them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_batch_of_a_replaced_core_stops_and_frees_its_slots() {
    // Every delay test takes this long, whether or not the app still waits for it.
    const HOLD: Duration = Duration::from_secs(4);
    let core = FakeCore::start(ONE_PROXY, HOLD).await;
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    attached_to(&core).save(&paths.settings_file()).unwrap();
    let (worker, mut window) = start(&paths).await;
    let old: Vec<String> = (0..20).map(|index| format!("old{index:02}")).collect();
    let new: Vec<String> = (0..3).map(|index| format!("new{index}")).collect();
    let script = async {
        let mut store = Store::default();
        while let Some(event) = window.events.recv().await {
            let attached = matches!(event, Event::Core(CoreState::Attached { .. }));
            store.apply(event);
            if attached {
                break;
            }
        }
        let test = |members: &Vec<String>| {
            Command::TestDelay(DelayTarget::Group {
                group: "pick".into(),
                members: members.clone(),
            })
        };
        store.mark_testing(old.clone());
        window.commands.send(test(&old)).unwrap();
        // Ten tests are sent and held; the other ten wait for a slot.
        while core.most_delays_at_once() < 10 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        window.commands.send(Command::RestartCore).unwrap();
        store.mark_testing(new.clone());
        window.commands.send(test(&new)).unwrap();
        let mut answered = Vec::new();
        while answered.len() < new.len() {
            let Some(event) = window.events.recv().await else {
                break;
            };
            if let Event::Delay { name, .. } = &event {
                answered.push(name.clone());
            }
            store.apply(event);
        }
        answered.sort();
        (stopped(window, store).await, answered)
    };
    let (finished, (store, answered)) = tokio::join!(worker, script);
    // The core is asked to restart once the generation has moved on.
    let asked = core.asked();
    let restart = asked.iter().position(|target| target == "/restart");
    let mut tested_after: Vec<String> = asked
        .iter()
        .skip(restart.map_or(asked.len(), |restart| restart + 1))
        .filter_map(|target| {
            target
                .split('?')
                .next()?
                .strip_prefix("/proxies/")?
                .strip_suffix("/delay")
                .map(str::to_owned)
        })
        .collect();
    tested_after.sort();
    let now = jiff::Timestamp::now();
    assert_eq!(
        (
            finished.is_ok(),
            tested_after,
            // The new tests came while the core still held the ten old ones.
            core.most_delays_at_once(),
            answered,
            old.iter()
                .chain(&new)
                .map(|name| (name.clone(), store.delay(name, now)))
                .collect::<Vec<_>>(),
        ),
        (
            true,
            new.clone(),
            13,
            new.clone(),
            old.iter()
                .map(|name| (name.clone(), None))
                .chain(
                    new.iter()
                        .map(|name| (name.clone(), Some(DelayState::Measured(42))))
                )
                .collect::<Vec<_>>(),
        )
    );
}
