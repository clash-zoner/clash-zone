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

/// Two members of a shared directory deliver at once, from two app homes: the first one's reload
/// is slow and then fails. The second waits for it, so the first one's rollback cannot put the
/// file before them both back over the config the second handed the service.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn members_of_a_shared_directory_deliver_one_at_a_time() {
    let reloads = Arc::new(AtomicUsize::new(0));
    let server = FakeServer::start({
        let reloads = reloads.clone();
        move |request| match (request.method.as_str(), request.target.split('?').next()) {
            ("GET", Some("/version")) => FakeResponse::new(200, r#"{"version":"fake"}"#),
            ("PUT", Some("/configs")) => match reloads.fetch_add(1, Ordering::SeqCst) {
                0 => FakeResponse::new(400, r#"{"message":"refused"}"#)
                    .delayed(std::time::Duration::from_millis(500)),
                _ => FakeResponse::new(204, ""),
            },
            (_, _) => FakeResponse::new(404, ""),
        }
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let shared = dir.path().join("shared");
    std::fs::create_dir(&shared).unwrap();
    std::fs::write(shared.join("config.yaml"), config(0)).unwrap();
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
    let [first, second] = ["first", "second"].map(|home| AppPaths::at(dir.path().join(home)));
    let first_core = Supervisor::launch(&first, &settings.core).await.unwrap();
    let second_core = Supervisor::launch(&second, &settings.core).await.unwrap();
    let (one, two) = (config(1), config(2));
    let refused = deliver(&first, &settings, &first_core, &one);
    let taken = async {
        // Once the first has written its file and is waiting for the core's answer.
        while reloads.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        deliver(&second, &settings, &second_core, &two).await
    };
    let (refused, taken) = tokio::join!(refused, taken);
    assert_eq!(
        (
            refused.is_err(),
            taken.map_err(|error| error.to_string()),
            std::fs::read_to_string(shared.join("config.yaml")).unwrap()
        ),
        (true, Ok(()), config(2))
    );
}
