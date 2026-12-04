//! What the worker measures through the core: delay tests.

use std::{collections::BTreeMap, time::Duration};

use zone_core::{AppPaths, CoreSettings, CoreState, Settings};

use super::{Answers, FakeCore, free_port, start};
use crate::bridge::{Command, DelayTarget, Event, stop::Lifecycle};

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
