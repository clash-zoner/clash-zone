//! End-to-end tests against a real, isolated mihomo (`MIHOMO_BIN`, set by the devshell).
//!
//! Setup failures should abort a test loudly, so test helpers may `unwrap`.
#![allow(clippy::unwrap_used)]

mod harness;

use std::{collections::BTreeSet, future::Future, time::Duration};

use futures_util::{Stream, StreamExt};
use harness::{Core, SECRET};
use mihomo_client::{ConfigPatch, DelayTest, Error, Mode, ReloadSource, Vehicle};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

/// Open an HTTP CONNECT tunnel to the local target through the core's mixed port.
async fn tunnel(core: &Core) -> TcpStream {
    let mut stream = TcpStream::connect(("127.0.0.1", core.mixed)).await.unwrap();
    let target = core.target;
    stream
        .write_all(format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut reply = [0; 64];
    let read = stream.read(&mut reply).await.unwrap();
    assert!(String::from_utf8_lossy(&reply[..read]).contains(" 200 "));
    stream
}

/// Poll `probe` until it yields a value, for at most five seconds.
async fn eventually<T, F, Fut>(what: &str, probe: F) -> T
where
    F: Fn() -> Fut,
    Fut: Future<Output = Option<T>>,
{
    for _ in 0..100 {
        match probe().await {
            Some(value) => return value,
            None => tokio::time::sleep(Duration::from_millis(50)).await,
        }
    }
    panic!("{what}: not reached within 5s");
}

/// The next successful item of a realtime stream, skipping reconnect errors.
async fn next_ok<T>(stream: &mut (impl Stream<Item = mihomo_client::Result<T>> + Unpin)) -> T {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match stream.next().await {
                Some(Ok(item)) => return item,
                Some(Err(_)) => continue,
                None => panic!("stream ended"),
            }
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn patches_the_running_config() {
    let Some(core) = Core::start().await else {
        return;
    };
    let client = core.client();
    client
        .patch_configs(&ConfigPatch {
            mode: Some(Mode::Global),
            ..ConfigPatch::default()
        })
        .await
        .unwrap();
    let configs = client.configs().await.unwrap();
    assert_eq!(
        (
            configs.mode,
            configs.mixed_port,
            client.version().await.unwrap().meta
        ),
        (Mode::Global, core.mixed, true)
    );
}

#[tokio::test]
async fn selects_tests_and_unfixes_proxies() {
    let Some(core) = Core::start().await else {
        return;
    };
    let client = core.client();
    let test = DelayTest::new(core.delay_url(), Duration::from_secs(3));
    client.select("PROXY", "direct-b").await.unwrap();
    let groups: BTreeSet<_> = client
        .groups()
        .await
        .unwrap()
        .into_iter()
        .map(|group| group.name)
        .collect();
    let tested: BTreeSet<_> = client
        .group_delay("AUTO", &test)
        .await
        .unwrap()
        .into_keys()
        .collect();
    assert_eq!(
        (
            client.proxy("PROXY").await.unwrap().now,
            groups,
            tested,
            client.proxies().await.unwrap().contains_key("direct-a"),
        ),
        (
            Some("direct-b".into()),
            BTreeSet::from(["AUTO", "GLOBAL", "PROXY"].map(String::from)),
            BTreeSet::from(["direct-a".to_owned(), "direct-b".to_owned()]),
            true,
        )
    );
    client.proxy_delay("direct-a", &test).await.unwrap();
    client.unfix("AUTO").await.unwrap();
}

#[tokio::test]
async fn manages_providers_and_reads_rules() {
    let Some(core) = Core::start().await else {
        return;
    };
    let client = core.client();
    let test = DelayTest::new(core.delay_url(), Duration::from_secs(3));
    client.update_proxy_provider("extra").await.unwrap();
    client.healthcheck_proxy_provider("extra").await.unwrap();
    client
        .provider_proxy_delay("extra", "provided-a", &test)
        .await
        .unwrap();
    client.update_rule_provider("block").await.unwrap();
    let providers = client.proxy_providers().await.unwrap();
    let extra = &providers["extra"];
    let rules: Vec<_> = client
        .rules()
        .await
        .unwrap()
        .into_iter()
        .map(|rule| (rule.kind, rule.proxy))
        .collect();
    assert_eq!(
        (
            extra.vehicle,
            extra
                .proxies
                .iter()
                .map(|proxy| proxy.name.clone())
                .collect::<Vec<_>>(),
            client.rule_providers().await.unwrap()["block"].rule_count,
            rules,
        ),
        (
            Vehicle::File,
            vec!["provided-a".to_owned()],
            2,
            vec![
                ("RuleSet".to_owned(), "REJECT".to_owned()),
                ("Match".to_owned(), "PROXY".to_owned()),
            ],
        )
    );
}

#[tokio::test]
async fn reloads_from_a_path_or_a_payload() {
    let Some(core) = Core::start().await else {
        return;
    };
    let client = core.client();
    let config = core.home.path().join("config.yaml");
    client
        .reload_config(&ReloadSource::Path(config.clone()))
        .await
        .unwrap();
    let outside = tempfile::tempdir().unwrap();
    let foreign = outside.path().join("config.yaml");
    std::fs::copy(&config, &foreign).unwrap();
    let rejected = client.reload_config(&ReloadSource::Path(foreign)).await;
    let global = std::fs::read_to_string(&config)
        .unwrap()
        .replace("mode: rule", "mode: global");
    client
        .reload_config(&ReloadSource::Payload(global))
        .await
        .unwrap();
    assert_eq!(
        (
            matches!(rejected, Err(Error::Api { status: 400, .. })),
            client.configs().await.unwrap().mode,
        ),
        (true, Mode::Global)
    );
}

#[tokio::test]
async fn reports_api_errors_and_checks_the_secret() {
    let Some(core) = Core::start().await else {
        return;
    };
    let missing = core.client().proxy("missing").await;
    let authorized = core.http_client(SECRET).version().await;
    let unauthorized = core.http_client("wrong").version().await;
    assert_eq!(
        (
            match missing {
                Err(Error::Api { status, message }) => Some((status, message)),
                Ok(_) | Err(_) => None,
            },
            authorized.is_ok(),
            matches!(unauthorized, Err(Error::Api { status: 401, .. })),
        ),
        (Some((404, "Resource not found".into())), true, true)
    );
}

#[tokio::test]
async fn tracks_and_closes_connections() {
    let Some(core) = Core::start().await else {
        return;
    };
    let client = core.client();
    let open = tunnel(&core).await;
    // The tunnel's own connection: the readiness probe went to the same target through the same
    // chain, and under load the core may still list it.
    let source_port = open.local_addr().unwrap().port().to_string();
    let connection = eventually("connection tracked", || async {
        client.connections().await.ok().and_then(|snapshot| {
            snapshot
                .connections
                .into_iter()
                .find(|connection| connection.metadata.source_port == source_port)
        })
    })
    .await;
    assert_eq!(
        (
            connection.chains.clone(),
            connection.metadata.destination_ip.clone(),
            connection.metadata.destination_port.clone(),
        ),
        (
            vec!["direct-a".to_owned(), "PROXY".to_owned()],
            core.target.ip().to_string(),
            core.target.port().to_string(),
        )
    );
    client.close_connection(&connection.id).await.unwrap();
    eventually("connection closed", || async {
        client.connections().await.ok().filter(|snapshot| {
            snapshot
                .connections
                .iter()
                .all(|listed| listed.id != connection.id)
        })
    })
    .await;
    client.close_all_connections().await.unwrap();
}

#[tokio::test]
async fn realtime_streams_deliver() {
    let Some(core) = Core::start().await else {
        return;
    };
    let client = core.client();
    // A stream connects when first polled, so drain the logs in a task before causing a line.
    let (lines, mut received) = tokio::sync::mpsc::unbounded_channel();
    let logs = client.logs(mihomo_client::LogLevel::Info);
    tokio::spawn(async move {
        let mut logs = Box::pin(logs);
        while let Some(line) = logs.next().await {
            let _ = lines.send(line);
        }
    });
    next_ok(&mut Box::pin(client.traffic())).await;
    next_ok(&mut Box::pin(client.memory())).await;
    next_ok(&mut Box::pin(
        client.connection_updates(Duration::from_millis(500)),
    ))
    .await;
    let _open = tunnel(&core).await;
    let port = core.target.port().to_string();
    tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(line) = received.recv().await {
            match line {
                Ok(line) if line.payload.contains(&port) => return,
                Ok(_) | Err(_) => continue,
            }
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn streams_survive_a_core_restart() {
    let Some(mut core) = Core::start().await else {
        return;
    };
    let mut traffic = Box::pin(core.client().traffic());
    next_ok(&mut traffic).await;
    core.stop().await;
    let interrupted = tokio::time::timeout(Duration::from_secs(5), traffic.next())
        .await
        .unwrap();
    core.relaunch().await;
    next_ok(&mut traffic).await;
    assert!(matches!(interrupted, Some(Err(_))));
}

#[tokio::test]
async fn restarts_updates_geo_and_flushes_caches() {
    let Some(core) = Core::start().await else {
        return;
    };
    let client = core.client();
    client.update_geo().await.unwrap();
    client.flush_dns_cache().await.unwrap();
    client.flush_fakeip_cache().await.unwrap();
    client.restart().await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    core.wait_ready().await;
}
