//! What the worker measures through the core: delay tests, unlock checks and exit-IP lookups.

use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::TcpListener,
    task::JoinHandle,
};
use zone_core::{
    AppPaths, AttachEndpoint, ConfigDelivery, CoreSettings, CoreSource, CoreState, ProfileStore,
    Settings, UnlockCache, UnlockRoute, UnlockService,
};

use super::{Answers, FakeCore, ONE_EMPTY_SNAPSHOT, Reloads, free_port, start};
use crate::{
    bridge::{Command, DelayTarget, Event, SettingsChange, stop::Lifecycle},
    store::Store,
};

/// A proxy port where every request fails, late: it takes each connection, holds it for `hold`
/// and drops it. Counts the connections.
pub(super) async fn dead_end(hold: Duration) -> (u16, Arc<AtomicUsize>, JoinHandle<()>) {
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
    let (port, connections, proxy) = dead_end(Duration::from_millis(300)).await;
    // The old core runs its own config, whose mixed port is not the settings' one: the checks
    // must go through the port it serves.
    let old = FakeCore::answering(Answers {
        proxies: NO_PROXIES,
        delay_after: Duration::ZERO,
        version_after: Duration::ZERO,
        data_after: Duration::ZERO,
        mixed_port: Some(port),
        reloads: Reloads::Taken,
        snapshots: ONE_EMPTY_SNAPSHOT,
    })
    .await;
    let new = FakeCore::start(NO_PROXIES, Duration::ZERO).await;
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    let settings = Settings {
        core: CoreSettings {
            source: old.attached(),
            mixed_port: free_port(),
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
        tokio::time::timeout(Duration::from_secs(10), async {
            while connections.load(Ordering::SeqCst) < 2 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("both checks go through the port the old core serves");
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
        mixed_port: None,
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
    let (worker, mut window) = start(&paths).await;
    let script = async {
        window
            .until(|event| matches!(event, Event::Core(CoreState::Attached { .. })))
            .await;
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
        delay_answers(&mut window, &[auto.as_slice(), &pick].concat()).await
    };
    let (finished, results) = tokio::join!(worker, script);
    // Each member tested once, on its own, with the URL it was tested against.
    let mut tested: Vec<(String, String)> = core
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
    tested.sort();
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
                .collect::<Vec<_>>(),
            auto.iter()
                .chain(&pick)
                .map(|name| (name.clone(), Some(42)))
                .collect::<Vec<_>>(),
        )
    );
}

/// Every answer a group test gives until the worker stops: it is asked to once each member has
/// one.
async fn delay_answers(
    window: &mut super::Window,
    members: &[String],
) -> Vec<(String, Option<u16>)> {
    let mut results = Vec::new();
    let mut stopping = false;
    while let Some(event) = window.events.recv().await {
        if let Event::Delay { name, delay, .. } = event {
            results.push((name, delay));
        }
        if !stopping && results.len() == members.len() {
            window.lifecycle.send(Lifecycle::Stopping).unwrap();
            stopping = true;
        }
    }
    results.sort();
    results
}

/// A page on loopback that answers every request with 204, to test delays against.
async fn generate_204() -> (String, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/generate_204", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut request = [0; 1024];
                let _ = stream.read(&mut request).await;
                let _ = stream
                    .write_all(
                        b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    )
                    .await;
            });
        }
    });
    (url, task)
}

/// mihomo leaves the nodes of a proxy provider out of `/proxies`, so `/proxies/{name}/delay`
/// does not find them; the provider's own endpoint tests them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_provider_node_is_tested_through_its_provider() {
    let Some(binary) = std::env::var_os("MIHOMO_BIN").map(PathBuf::from) else {
        eprintln!("MIHOMO_BIN is unset; skipping");
        return;
    };
    let (url, target) = generate_204().await;
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    Settings {
        core: CoreSettings {
            source: CoreSource::Managed {
                binary: Some(binary),
            },
            mixed_port: free_port(),
            unlock_port: free_port(),
            ..CoreSettings::default()
        },
        ..Settings::default()
    }
    .save(&paths.settings_file())
    .unwrap();
    let profiles = ProfileStore::open(paths.clone()).unwrap();
    let profile = profiles
        .add_local(
            "Providers",
            &format!(
                "proxies:\n  - {{ name: static-a, type: direct }}\n\
                 proxy-providers:\n  sub:\n    type: inline\n    payload:\n      - {{ name: provided-a, type: direct }}\n\
                 proxy-groups:\n  - {{ name: auto, type: url-test, proxies: [static-a], use: [sub], url: '{url}', interval: 3600 }}\n\
                 rules:\n  - MATCH,DIRECT\n"
            ),
        )
        .unwrap();
    profiles.set_active(&profile.id).unwrap();
    let (worker, mut window) = start(&paths).await;
    let names = vec!["static-a".to_owned(), "provided-a".to_owned()];
    let script = async {
        window
            .until(|event| matches!(event, Event::Core(CoreState::Running { .. })))
            .await;
        window
            .commands
            .send(Command::TestDelay(DelayTarget::Group {
                group: "auto".into(),
                members: names.clone(),
            }))
            .unwrap();
        delay_answers(&mut window, &names).await
    };
    let (finished, results) = tokio::join!(worker, script);
    target.abort();
    assert_eq!(
        (
            finished.is_ok(),
            results
                .into_iter()
                .map(|(name, delay)| (name, delay.is_some()))
                .collect::<Vec<_>>()
        ),
        (
            true,
            vec![
                ("provided-a".to_owned(), true),
                ("static-a".to_owned(), true)
            ]
        )
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_core_every_member_is_answered_once_as_failed() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    // A controller nothing listens on, so the session does not start.
    Settings {
        core: CoreSettings {
            source: CoreSource::Attach {
                endpoint: AttachEndpoint::Http {
                    url: format!("http://127.0.0.1:{}", free_port()),
                    secret: None,
                },
                delivery: ConfigDelivery::Payload,
            },
            mixed_port: free_port(),
            ..CoreSettings::default()
        },
        ..Settings::default()
    }
    .save(&paths.settings_file())
    .unwrap();
    let (worker, mut window) = start(&paths).await;
    let names = members("m", 3);
    let script = async {
        window
            .until(|event| matches!(event, Event::StartFailed(..)))
            .await;
        window
            .commands
            .send(Command::TestDelay(DelayTarget::Group {
                group: "pick".into(),
                members: names.clone(),
            }))
            .unwrap();
        delay_answers(&mut window, &names).await
    };
    let (finished, results) = tokio::join!(worker, script);
    assert_eq!(
        (finished.is_ok(), results),
        (
            true,
            names
                .iter()
                .map(|name| (name.clone(), None))
                .collect::<Vec<_>>()
        )
    );
}

/// A static proxy and a provider's node with the same name, one that works and one that refuses:
/// each group's test measures the one that group holds, not whichever the name finds first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_name_shared_with_a_provider_node_is_tested_as_the_group_holds_it() {
    let Some(binary) = std::env::var_os("MIHOMO_BIN").map(PathBuf::from) else {
        eprintln!("MIHOMO_BIN is unset; skipping");
        return;
    };
    let (url, target) = generate_204().await;
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    Settings {
        core: CoreSettings {
            source: CoreSource::Managed {
                binary: Some(binary),
            },
            mixed_port: free_port(),
            unlock_port: free_port(),
            ..CoreSettings::default()
        },
        ..Settings::default()
    }
    .save(&paths.settings_file())
    .unwrap();
    let profiles = ProfileStore::open(paths.clone()).unwrap();
    let profile = profiles
        .add_local(
            "Shared name",
            &format!(
                "proxies:\n  - {{ name: same, type: direct }}\n\
                 proxy-providers:\n  sub:\n    type: inline\n    payload:\n      - {{ name: same, type: reject }}\n\
                 proxy-groups:\n  \
                   - {{ name: mine, type: url-test, proxies: [same], url: '{url}', interval: 3600 }}\n  \
                   - {{ name: theirs, type: url-test, use: [sub], url: '{url}', interval: 3600 }}\n\
                 rules:\n  - MATCH,DIRECT\n"
            ),
        )
        .unwrap();
    profiles.set_active(&profile.id).unwrap();
    let (worker, mut window) = start(&paths).await;
    let script = async {
        window
            .until(|event| matches!(event, Event::Core(CoreState::Running { .. })))
            .await;
        let mut measured = Vec::new();
        for group in ["mine", "theirs"] {
            window
                .commands
                .send(Command::TestDelay(DelayTarget::Group {
                    group: group.into(),
                    members: vec!["same".into()],
                }))
                .unwrap();
            loop {
                match window.events.recv().await {
                    Some(Event::Delay { delay, .. }) => {
                        measured.push((group, delay.is_some()));
                        break;
                    }
                    Some(_) => {}
                    None => panic!("the worker stopped before the delay"),
                }
            }
        }
        window.lifecycle.send(Lifecycle::Stopping).unwrap();
        while window.events.recv().await.is_some() {}
        measured
    };
    let (finished, measured) = tokio::join!(worker, script);
    target.abort();
    assert_eq!(
        (finished.is_ok(), measured),
        (true, vec![("mine", true), ("theirs", false)])
    );
}
