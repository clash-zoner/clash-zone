//! The store end to end: files in a temporary directory, subscriptions from a local fixture server.

use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, UNIX_EPOCH},
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use tempfile::TempDir;
use tokio::net::TcpListener;

use super::{
    fixture_server::{FixtureServer, ok, respond},
    *,
};
use crate::{AppPaths, DeepLink, ProfileSettings, ProxyAddress};

const START: u64 = 1_700_000_000;
const CONFIG: &str = "proxies:\n  - {name: hk, type: ss, server: 1.2.3.4, port: 443, cipher: aes-128-gcm, password: x}\n";
const OTHER_CONFIG: &str = "proxies:\n  - {name: jp, type: ss, server: 5.6.7.8, port: 443, cipher: aes-128-gcm, password: y}\n";

fn settings() -> ProfileSettings {
    ProfileSettings {
        user_agent: "clash-zone-test/1".into(),
        default_update_minutes: 1440,
    }
}

/// A store in a fresh temporary directory whose clock reads `now` seconds since the epoch.
fn open(dir: &TempDir, now: &Arc<AtomicU64>) -> ProfileStore {
    let now = Arc::clone(now);
    ProfileStore::open_with_clock(
        AppPaths::at(dir.path()),
        Box::new(move || UNIX_EPOCH + Duration::from_secs(now.load(Ordering::SeqCst))),
    )
    .unwrap()
}

/// A port whose server hangs up on every connection, so any request to it fails at once.
///
/// The listener stays open, unlike a port that was bound and released, so a server another test
/// starts in parallel cannot be handed the same port.
async fn dead_end_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { while listener.accept().await.is_ok() {} });
    port
}

#[tokio::test]
async fn import_reads_every_announced_header() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir, &Arc::new(AtomicU64::new(START)));
    let server = FixtureServer::start(vec![ok(
        &[
            (
                "subscription-userinfo",
                "upload=1; download=2; total=30; expire=1893456000",
            ),
            ("profile-update-interval", "12"),
            (
                "content-disposition",
                "attachment; filename=\"ignored.yaml\"; filename*=UTF-8''%E6%B5%8B%E8%AF%95.yaml",
            ),
            ("profile-web-page-url", "https://example.com/panel"),
        ],
        CONFIG,
    )])
    .await;
    let url = server.url("sub?token=abc");

    let profile = store
        .import_remote(
            &url,
            ProfileName::Announced,
            &settings(),
            FetchRoute::Direct,
        )
        .await
        .unwrap();

    assert_eq!(
        profile,
        Profile {
            id: profile.id.clone(),
            name: "测试".into(),
            updated_at: START,
            web_page: Some("https://example.com/panel".into()),
            source: ProfileSource::Remote {
                url,
                update: UpdatePolicy::Every { minutes: 720 },
            },
            usage: Some(SubscriptionUsage {
                upload: 1,
                download: 2,
                total: 30,
                expire: Some(1_893_456_000),
            }),
        }
    );
    assert_eq!(
        (store.content(&profile.id).unwrap(), store.list()),
        (CONFIG.to_owned(), vec![profile])
    );
    let requests = server.requests();
    assert!(
        requests[0].contains("user-agent: clash-zone-test/1"),
        "{requests:?}"
    );
}

#[tokio::test]
async fn import_without_headers_falls_back_to_the_host_and_default_interval() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir, &Arc::new(AtomicU64::new(START)));
    let server = FixtureServer::start(vec![ok(&[], CONFIG)]).await;
    let url = server.url("sub");

    let profile = store
        .import_remote(
            &url,
            ProfileName::Announced,
            &settings(),
            FetchRoute::Direct,
        )
        .await
        .unwrap();

    assert_eq!(
        profile,
        Profile {
            id: profile.id.clone(),
            name: "127.0.0.1".into(),
            updated_at: START,
            web_page: None,
            source: ProfileSource::Remote {
                url,
                update: UpdatePolicy::Every { minutes: 1440 },
            },
            usage: None,
        }
    );
}

#[tokio::test]
async fn a_link_that_names_the_subscription_names_the_profile() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir, &Arc::new(AtomicU64::new(START)));
    let server = FixtureServer::start(vec![ok(
        &[(
            "content-disposition",
            "attachment; filename=\"provider.yaml\"",
        )],
        CONFIG,
    )])
    .await;
    let url = server.url("sub");

    let mut imported = Vec::new();
    for link in [
        format!("clash://install-config?url={url}&name=Home"),
        format!("clash://install-config?url={url}"),
    ] {
        let Some(DeepLink::InstallConfig { url, name }) = DeepLink::parse(&link) else {
            panic!("{link} is no install-config link");
        };
        imported.push(
            store
                .import_remote(&url, name, &settings(), FetchRoute::Direct)
                .await
                .unwrap(),
        );
    }

    let profile = |imported: &Profile, name: &str| Profile {
        id: imported.id.clone(),
        name: name.into(),
        updated_at: START,
        web_page: None,
        source: ProfileSource::Remote {
            url: url.clone(),
            update: UpdatePolicy::Every { minutes: 1440 },
        },
        usage: None,
    };
    assert_eq!(
        store.list(),
        vec![
            profile(&imported[0], "Home"),
            profile(&imported[1], "provider")
        ]
    );
}

#[tokio::test]
async fn bodies_that_are_not_configs_are_rejected_and_nothing_is_stored() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir, &Arc::new(AtomicU64::new(START)));
    let links = "ss://YWVzLTEyOC1nY206cGFzcw@1.2.3.4:443#hk\nvmess://eyJ2IjoiMiJ9\n";
    let server = FixtureServer::start(vec![
        ok(&[], "port: 7890\nrules: []\n"),
        ok(&[], &STANDARD.encode(links)),
        ok(&[], links),
    ])
    .await;

    let mut verdicts = Vec::new();
    for _ in 0..3 {
        verdicts.push(
            match store
                .import_remote(
                    &server.url("sub"),
                    ProfileName::Announced,
                    &settings(),
                    FetchRoute::Direct,
                )
                .await
            {
                Err(ProfileError::NotAConfig(_)) => "not a config",
                Err(ProfileError::UnsupportedFormat) => "unsupported",
                Ok(_) | Err(_) => "something else",
            },
        );
    }

    assert_eq!(verdicts, ["not a config", "unsupported", "unsupported"]);
    assert_eq!(
        (
            store.list(),
            AppPaths::at(dir.path()).profiles_index().exists()
        ),
        (vec![], false)
    );
}

#[tokio::test]
async fn update_refreshes_usage_and_content_but_keeps_the_users_choices() {
    let dir = tempfile::tempdir().unwrap();
    let now = Arc::new(AtomicU64::new(START));
    let store = open(&dir, &now);
    let server = FixtureServer::start(vec![
        ok(
            &[
                ("subscription-userinfo", "upload=1; download=2; total=30"),
                ("profile-web-page-url", "https://example.com/panel"),
            ],
            CONFIG,
        ),
        ok(
            &[(
                "subscription-userinfo",
                "upload=10; download=20; total=30; expire=1893456000",
            )],
            OTHER_CONFIG,
        ),
    ])
    .await;
    let url = server.url("sub");
    let imported = store
        .import_remote(
            &url,
            ProfileName::Announced,
            &settings(),
            FetchRoute::Direct,
        )
        .await
        .unwrap();
    store.rename(&imported.id, "Mine").unwrap();
    store
        .set_update_policy(&imported.id, UpdatePolicy::Manual)
        .unwrap();
    now.store(START + 3600, Ordering::SeqCst);

    // Spawned so the compiler checks that the update future is `Send`.
    let updated = tokio::spawn({
        let (store, id) = (store.clone(), imported.id.clone());
        async move { store.update(&id, &settings(), FetchRoute::Direct).await }
    })
    .await
    .unwrap()
    .unwrap();

    assert_eq!(
        updated,
        Profile {
            id: imported.id.clone(),
            name: "Mine".into(),
            updated_at: START + 3600,
            web_page: None,
            source: ProfileSource::Remote {
                url,
                update: UpdatePolicy::Manual,
            },
            usage: Some(SubscriptionUsage {
                upload: 10,
                download: 20,
                total: 30,
                expire: Some(1_893_456_000),
            }),
        }
    );
    assert_eq!(
        (
            store.get(&imported.id),
            store.content(&imported.id).unwrap()
        ),
        (Some(updated), OTHER_CONFIG.to_owned())
    );
}

#[tokio::test]
async fn a_failed_update_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir, &Arc::new(AtomicU64::new(START)));
    let server = FixtureServer::start(vec![
        ok(&[], CONFIG),
        respond("500 Internal Server Error", &[], ""),
        ok(&[], "port: 7890\n"),
    ])
    .await;
    let imported = store
        .import_remote(
            &server.url("sub"),
            ProfileName::Announced,
            &settings(),
            FetchRoute::Direct,
        )
        .await
        .unwrap();

    let failures = [
        store
            .update(&imported.id, &settings(), FetchRoute::Direct)
            .await
            .unwrap_err(),
        store
            .update(&imported.id, &settings(), FetchRoute::Direct)
            .await
            .unwrap_err(),
    ];

    assert!(matches!(
        failures,
        [ProfileError::Status(_), ProfileError::NotAConfig(_)]
    ));
    assert_eq!(
        (store.list(), store.content(&imported.id).unwrap()),
        (vec![imported], CONFIG.to_owned())
    );
}

#[tokio::test]
async fn a_failed_direct_fetch_is_retried_through_the_mixed_port() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir, &Arc::new(AtomicU64::new(START)));
    let proxy = FixtureServer::start(vec![ok(&[], CONFIG)]).await;
    let dead_end = dead_end_port().await;
    let url = format!("http://127.0.0.1:{dead_end}/sub");

    let profile = store
        .import_remote(
            &url,
            ProfileName::Announced,
            &settings(),
            FetchRoute::ThenViaMixedPort(ProxyAddress::loopback(proxy.addr.port())),
        )
        .await
        .unwrap();

    assert_eq!(
        (
            proxy.requests()[0].lines().next().unwrap().to_owned(),
            store.content(&profile.id).unwrap()
        ),
        (format!("get {url} http/1.1"), CONFIG.to_owned())
    );
}

#[tokio::test]
async fn download_errors_name_both_attempts_but_never_the_url() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir, &Arc::new(AtomicU64::new(START)));
    let dead_end = dead_end_port().await;
    let url = format!("http://127.0.0.1:{dead_end}/sub?token=secret-token");

    let direct = store
        .import_remote(
            &url,
            ProfileName::Announced,
            &settings(),
            FetchRoute::Direct,
        )
        .await
        .unwrap_err();
    let both = store
        .import_remote(
            &url,
            ProfileName::Announced,
            &settings(),
            FetchRoute::ThenViaMixedPort(ProxyAddress::loopback(dead_end)),
        )
        .await
        .unwrap_err();

    assert!(matches!(direct, ProfileError::Request(_)), "{direct}");
    assert!(
        matches!(both, ProfileError::FallbackFailed { ref proxy, .. } if *proxy == ProxyAddress::loopback(dead_end)),
        "{both}"
    );
    let messages = [direct.to_string(), both.to_string()];
    assert!(
        messages
            .iter()
            .all(|message| !message.contains("secret-token")),
        "{messages:?}"
    );
}

#[tokio::test]
async fn only_http_urls_are_imported() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir, &Arc::new(AtomicU64::new(START)));
    let mut verdicts = Vec::new();
    for url in [
        "file:///etc/passwd",
        "ftp://example.com/sub",
        "not a url",
        "",
    ] {
        verdicts.push(matches!(
            store
                .import_remote(url, ProfileName::Announced, &settings(), FetchRoute::Direct)
                .await,
            Err(ProfileError::InvalidUrl)
        ));
    }
    assert_eq!(verdicts, [true; 4]);
}

#[tokio::test]
async fn store_round_trip_add_reorder_activate_edit_and_remove() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir, &Arc::new(AtomicU64::new(START)));
    assert_eq!(store.index(), ProfileIndex::default());

    let [a, b, c] = ["A", "B", "C"].map(|name| store.add_local(name, CONFIG).unwrap());
    assert_eq!(
        a,
        Profile {
            id: a.id.clone(),
            name: "A".into(),
            updated_at: START,
            web_page: None,
            source: ProfileSource::Local,
            usage: None,
        }
    );

    store
        .reorder(&[c.id.clone(), a.id.clone(), b.id.clone()])
        .unwrap();
    store.set_active(&a.id).unwrap();
    assert_eq!(
        (store.list(), store.active()),
        (vec![c.clone(), a.clone(), b.clone()], Some(a.clone()))
    );
    let reopened = open(&dir, &Arc::new(AtomicU64::new(START)));
    assert_eq!(reopened.index(), store.index());

    let bad_orders = [
        vec![a.id.clone()],
        vec![a.id.clone(), a.id.clone(), b.id.clone(), c.id.clone()],
        vec![a.id.clone(), b.id.clone(), ProfileId::generate().unwrap()],
    ];
    assert!(
        bad_orders
            .iter()
            .all(|order| matches!(store.reorder(order), Err(ProfileError::InvalidOrder)))
    );
    let stranger = ProfileId::generate().unwrap();
    assert!(matches!(
        store.set_active(&stranger),
        Err(ProfileError::UnknownProfile(_))
    ));
    assert!(matches!(
        store.update(&a.id, &settings(), FetchRoute::Direct).await,
        Err(ProfileError::NotRemote(_))
    ));
    assert!(matches!(
        store.set_update_policy(&a.id, UpdatePolicy::Manual),
        Err(ProfileError::NotRemote(_))
    ));

    store.replace_content(&b.id, OTHER_CONFIG).unwrap();
    assert!(matches!(
        store.replace_content(&b.id, "port: 7890\n"),
        Err(ProfileError::NotAConfig(_))
    ));
    assert_eq!(
        (store.content(&b.id).unwrap(), store.content(&a.id).unwrap()),
        (OTHER_CONFIG.to_owned(), CONFIG.to_owned())
    );

    let path = store.content_path(&a.id).unwrap();
    store.remove(&a.id).unwrap();
    assert_eq!(
        (store.list(), store.active(), path.exists()),
        (vec![c.clone(), b.clone()], None, false)
    );
    assert!(matches!(
        store.content_path(&a.id),
        Err(ProfileError::UnknownProfile(_))
    ));
    assert_eq!(
        open(&dir, &Arc::new(AtomicU64::new(START))).list(),
        vec![c, b]
    );
}
