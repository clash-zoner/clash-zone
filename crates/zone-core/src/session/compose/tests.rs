//! Handing configs to an attached core that takes them as payloads, behind a fake controller.

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use super::deliver;
use crate::{
    AppPaths,
    fake_http::{FakeResponse, FakeServer},
    settings::{AttachEndpoint, ConfigDelivery, CoreSettings, CoreSource, Settings},
    supervisor::Supervisor,
};

/// A config mihomo accepts, standing for profile `n`'s.
fn config(n: u8) -> String {
    format!("geo-auto-update: false\nrules:\n  - DOMAIN,{n}.test,DIRECT\n  - MATCH,DIRECT\n")
}

#[tokio::test]
async fn a_payload_that_fails_is_followed_by_the_last_one_the_core_took() {
    // A core that takes the first payload, fails the second, as when its answer is lost on the
    // way, and takes the rest.
    let reloads = Arc::new(AtomicUsize::new(0));
    let server = FakeServer::start({
        let reloads = reloads.clone();
        move |request| match (request.method.as_str(), request.target.split('?').next()) {
            ("GET", Some("/version")) => FakeResponse::new(200, r#"{"version":"fake"}"#),
            ("PUT", Some("/configs")) => match reloads.fetch_add(1, Ordering::SeqCst) {
                1 => FakeResponse::new(500, r#"{"message":"no answer"}"#),
                _ => FakeResponse::new(204, ""),
            },
            (_, _) => FakeResponse::new(404, ""),
        }
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(dir.path());
    let settings = Settings {
        core: CoreSettings {
            source: CoreSource::Attach {
                endpoint: AttachEndpoint::Http {
                    url: server.url(""),
                    secret: None,
                },
                delivery: ConfigDelivery::Payload,
            },
            ..CoreSettings::default()
        },
        ..Settings::default()
    };
    let supervisor = Supervisor::launch(&paths, &settings.core).await.unwrap();
    let mut outcomes = Vec::new();
    for n in [1, 2] {
        outcomes.push(
            deliver(&paths, &settings, &supervisor, &config(n))
                .await
                .is_ok(),
        );
    }
    let payloads = server
        .requests()
        .iter()
        .filter(|request| request.method == "PUT")
        .map(|request| {
            serde_json::from_slice::<serde_json::Value>(&request.body).unwrap()["payload"]
                .as_str()
                .map(str::to_owned)
        })
        .collect::<Vec<_>>();
    assert_eq!(
        (outcomes, payloads),
        (
            vec![true, false],
            [config(1), config(2), config(1)].map(Some).to_vec()
        )
    );
}

#[tokio::test]
async fn a_config_in_a_shared_directory_is_left_readable_by_the_directory_group() {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};

    let server = FakeServer::start(|request| {
        match (request.method.as_str(), request.target.split('?').next()) {
            ("GET", Some("/version")) => FakeResponse::new(200, r#"{"version":"fake"}"#),
            ("PUT", Some("/configs")) => FakeResponse::new(204, ""),
            (_, _) => FakeResponse::new(404, ""),
        }
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(dir.path().join("home"));
    let shared = dir.path().join("shared");
    std::fs::create_dir(&shared).unwrap();
    let settings = Settings {
        core: CoreSettings {
            source: CoreSource::Attach {
                endpoint: AttachEndpoint::Http {
                    url: server.url(""),
                    secret: None,
                },
                delivery: ConfigDelivery::SharedDir {
                    path: shared.clone(),
                },
            },
            ..CoreSettings::default()
        },
        ..Settings::default()
    };
    let supervisor = Supervisor::launch(&paths, &settings.core).await.unwrap();
    let delivered = deliver(&paths, &settings, &supervisor, &config(1))
        .await
        .map_err(|error| error.to_string());
    let file = std::fs::metadata(shared.join("config.yaml")).unwrap();
    assert_eq!(
        (delivered, file.permissions().mode() & 0o777, file.gid()),
        (Ok(()), 0o640, std::fs::metadata(&shared).unwrap().gid())
    );
}
