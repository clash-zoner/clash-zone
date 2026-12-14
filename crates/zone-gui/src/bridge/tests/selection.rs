//! Selections in the unlock group, which the unlock checks on a chosen node go through.

use std::{sync::atomic::Ordering, time::Duration};

use zone_core::{
    AppPaths, CoreSettings, CoreState, Settings, UNLOCK_GROUP, UnlockRoute, UnlockService,
};

use super::{Answers, FakeCore, ONE_EMPTY_SNAPSHOT, Reloads, free_port, probes::dead_end, start};
use crate::bridge::{Command, Event, stop::Lifecycle};

const PROXIES: &str = r#"{"proxies":{"clash-zone-unlock":{"name":"clash-zone-unlock","type":"Selector","all":["a","b"],"now":"a"},"a":{"name":"a","type":"Direct"},"b":{"name":"b","type":"Direct"}}}"#;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_unlock_group_keeps_its_node_while_a_check_runs() {
    // Every request of the check fails, after a while.
    let (port, connections, proxy) = dead_end(Duration::from_millis(1500)).await;
    let core = FakeCore::answering(Answers {
        proxies: PROXIES,
        delay_after: Duration::ZERO,
        version_after: Duration::ZERO,
        data_after: Duration::ZERO,
        mixed_port: Some(port),
        reloads: Reloads::Taken,
        snapshots: ONE_EMPTY_SNAPSHOT,
    })
    .await;
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    Settings {
        core: CoreSettings {
            source: core.attached(),
            mixed_port: free_port(),
            ..CoreSettings::default()
        },
        ..Settings::default()
    }
    .save(&paths.settings_file())
    .unwrap();
    let selections = || {
        core.asked()
            .iter()
            .filter(|asked| *asked == &format!("/proxies/{UNLOCK_GROUP}"))
            .count()
    };
    let select = Command::Select {
        group: UNLOCK_GROUP.into(),
        member: "b".into(),
    };
    let (worker, mut window) = start(&paths).await;
    let script = async {
        window
            .until(|event| matches!(event, Event::Core(CoreState::Attached { .. })))
            .await;
        window
            .commands
            .send(Command::CheckUnlock {
                services: vec![UnlockService::Spotify],
                route: UnlockRoute::CoreRouting,
            })
            .unwrap();
        while connections.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        window.commands.send(select.clone()).unwrap();
        // Until the check ends, with the counts of running checks the window hears.
        let (mut counts, mut notices) = (Vec::new(), Vec::new());
        while let Some(event) = window.events.recv().await {
            match event {
                Event::Notice(_, message) => notices.push(message),
                Event::UnlockChecks(running) => {
                    counts.push(running);
                    if running == 0 {
                        break;
                    }
                }
                _ => {}
            }
        }
        let during = selections();
        window.commands.send(select.clone()).unwrap();
        window
            .until(|event| matches!(event, Event::Proxies(_)))
            .await;
        let after = selections();
        window.lifecycle.send(Lifecycle::Stopping).unwrap();
        while window.events.recv().await.is_some() {}
        (counts, during, notices, after)
    };
    let (finished, outcome) = tokio::join!(worker, script);
    proxy.abort();
    assert_eq!(
        (finished.is_ok(), outcome),
        (
            true,
            (
                vec![1, 0],
                0,
                vec![
                    "The checks are still running; choose another node once they finish."
                        .to_owned()
                ],
                1
            )
        )
    );
}
