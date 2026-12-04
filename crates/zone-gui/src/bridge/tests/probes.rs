//! What the worker measures through the core: delay tests, unlock checks and exit-IP lookups.

use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use tokio::{io::AsyncReadExt as _, net::TcpListener, task::JoinHandle};
use zone_core::{
    AppPaths, CoreSettings, CoreState, Settings, UnlockCache, UnlockRoute, UnlockService,
};

use super::{Answers, FakeCore, free_port, start};
use crate::{
    bridge::{Command, DelayTarget, Event, SettingsChange, stop::Lifecycle},
    store::Store,
};

/// A proxy port where every request fails, late: it takes each connection, holds it for `hold`
/// and drops it. Counts the connections.
async fn dead_end(hold: Duration) -> (u16, Arc<AtomicUsize>, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let connections = Arc::<AtomicUsize>::default();
    let task = tokio::spawn({
        let connections = Arc::clone(&connections);
        async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                connections.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut request = [0; 1024];
                    let _ = stream.read(&mut request).await;
                    tokio::time::sleep(hold).await;
                });
            }
        }
    });
    (port, connections, task)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_unlock_and_exit_ip_answers_from_the_core_before_a_switch_are_dropped() {
    const NO_PROXIES: &str = r#"{"proxies":{}}"#;
    let old = FakeCore::start(NO_PROXIES, Duration::ZERO).await;
    let new = FakeCore::start(NO_PROXIES, Duration::ZERO).await;
    let (port, connections, proxy) = dead_end(Duration::from_millis(300)).await;
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    let settings = Settings {
        core: CoreSettings {
            source: old.attached(),
            mixed_port: port,
            ..CoreSettings::default()
        },
        ..Settings::default()
    };
    settings.save(&paths.settings_file()).unwrap();
    let (worker, mut window) = start(&paths).await;
    let script = async {
        let mut store = Store::default();
        while let Some(event) = window.events.recv().await {
            let attached = matches!(event, Event::Core(CoreState::Attached { .. }));
            store.apply(event);
            if attached {
                break;
            }
        }
        [
            Command::LookupIp,
            Command::CheckUnlock {
                services: vec![UnlockService::Spotify],
                route: UnlockRoute::CoreRouting,
            },
        ]
        .into_iter()
        .for_each(|command| window.commands.send(command).unwrap());
        while connections.load(Ordering::SeqCst) < 2 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        window
            .commands
            .send(Command::SaveSettings(Box::new(SettingsChange {
                base: settings.clone(),
                next: Settings {
                    core: CoreSettings {
                        source: new.attached(),
                        mixed_port: free_port(),
                        ..settings.core.clone()
                    },
                    ..settings.clone()
                },
            })))
            .unwrap();
        // Long enough for both to fail through the old core's port and report it.
        tokio::time::sleep(Duration::from_secs(3)).await;
        window.lifecycle.send(Lifecycle::Stopping).unwrap();
        while let Some(event) = window.events.recv().await {
            store.apply(event);
        }
        store
    };
    let (finished, store) = tokio::join!(worker, script);
    proxy.abort();
    assert_eq!(
        (
            finished.is_ok(),
            store.ip,
            store.unlock,
            UnlockCache::load(&paths.unlock_cache()).unwrap().results,
        ),
        (true, None, Vec::new(), Vec::new())
    );
}

/// The members of a group, `{prefix}00` on.
fn members(prefix: &str, count: usize) -> Vec<String> {
    (0..count)
        .map(|index| format!("{prefix}{index:02}"))
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn group_members_are_tested_one_by_one_and_never_more_than_ten_at_once() {
    const GROUP_URL: &str = "http://127.0.0.1:9/auto";
    let (auto, pick) = (members("a", 12), members("b", 12));
    let nodes = auto
        .iter()
        .chain(&pick)
        .map(|name| format!(r#""{name}":{{"name":"{name}","type":"Direct"}}"#))
        .collect::<Vec<_>>()
        .join(",");
    let proxies = format!(
        r#"{{"proxies":{{"auto":{{"name":"auto","type":"URLTest","all":{auto:?},"testUrl":"{GROUP_URL}"}},"pick":{{"name":"pick","type":"Selector","all":{pick:?}}},{nodes}}}}}"#
    );
    let core = FakeCore::answering(Answers {
        proxies: Box::leak(proxies.into_boxed_str()),
        delay_after: Duration::from_millis(300),
        version_after: Duration::ZERO,
        data_after: Duration::ZERO,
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
    let (worker, mut window) = start(&paths).await;
    let script = async {
        while !matches!(
            window.events.recv().await,
            Some(Event::Core(CoreState::Attached { .. }))
        ) {}
        [("auto", &auto), ("pick", &pick)]
            .into_iter()
            .for_each(|(group, members)| {
                window
                    .commands
                    .send(Command::TestDelay(DelayTarget::Group {
                        group: group.into(),
                        members: members.clone(),
                    }))
                    .unwrap();
            });
        let mut results = BTreeMap::new();
        while results.len() < auto.len() + pick.len() {
            match window.events.recv().await {
                Some(Event::Delay { name, delay, .. }) => {
                    results.insert(name, delay);
                }
                Some(_) => {}
                None => break,
            }
        }
        window.lifecycle.send(Lifecycle::Stopping).unwrap();
        while window.events.recv().await.is_some() {}
        results
    };
    let (finished, results) = tokio::join!(worker, script);
    // Each member tested on its own, with the URL it was tested against.
    let tested: BTreeMap<String, String> = core
        .asked()
        .into_iter()
        .filter_map(|target| {
            let (path, query) = target.split_once('?')?;
            let name = path.strip_prefix("/proxies/")?.strip_suffix("/delay")?;
            let url = url::form_urlencoded::parse(query.as_bytes())
                .find(|(key, _)| key == "url")?
                .1
                .into_owned();
            Some((name.to_owned(), url))
        })
        .collect();
    assert_eq!(
        (
            finished.is_ok(),
            core.most_delays_at_once(),
            tested,
            results
        ),
        (
            true,
            // The plan's limit, which 24 tests of 300 ms each reach.
            10,
            auto.iter()
                .map(|name| (name.clone(), GROUP_URL.to_owned()))
                .chain(pick.iter().map(|name| (
                    name.clone(),
                    "https://www.gstatic.com/generate_204".to_owned()
                )))
                .collect(),
            auto.iter()
                .chain(&pick)
                .map(|name| (name.clone(), Some(42)))
                .collect(),
        )
    );
}
