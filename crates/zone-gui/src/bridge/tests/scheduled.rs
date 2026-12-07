//! Subscriptions the worker updates on their own schedule, against the devshell's mihomo.

use std::{path::PathBuf, time::Duration};

use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::TcpListener,
};
use zone_core::{AppPaths, CoreSettings, CoreSource, Settings};

use super::{free_port, start};
use crate::bridge::{Event, stop::Lifecycle};

/// A subscription with one node, which takes `domain`.
fn subscription(domain: &str) -> String {
    format!(
        "proxies:\n  - {{ name: node, type: direct }}\nrules:\n  - DOMAIN,{domain},node\n  - MATCH,DIRECT\n"
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_scheduled_update_of_the_running_profile_shows_its_new_rules() {
    let Some(binary) = std::env::var_os("MIHOMO_BIN").map(PathBuf::from) else {
        eprintln!("MIHOMO_BIN is unset; skipping");
        return;
    };
    // The provider now serves a rule for another domain.
    let provider = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/sub", provider.local_addr().unwrap());
    let serving = tokio::spawn(async move {
        let body = subscription("new.example");
        while let Ok((mut stream, _)) = provider.accept().await {
            let mut request = [0; 4096];
            let _ = stream.read(&mut request).await;
            let length = body.len();
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/yaml\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}"
            );
            let _ = stream.write_all(reply.as_bytes()).await;
            let _ = stream.shutdown().await;
        }
    });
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
    // The running profile was downloaded long ago and is updated hourly, so it is due at once.
    std::fs::create_dir_all(paths.profiles_dir()).unwrap();
    std::fs::write(
        paths.profiles_dir().join("sub.yaml"),
        subscription("old.example"),
    )
    .unwrap();
    std::fs::write(
        paths.profiles_index(),
        format!(
            "active = \"sub\"\n\n[[profiles]]\nid = \"sub\"\nname = \"Sub\"\nupdated-at = 1\n\n\
             [profiles.source]\nkind = \"remote\"\nurl = \"{url}\"\n\n\
             [profiles.source.update]\nkind = \"every\"\nminutes = 60\n"
        ),
    )
    .unwrap();
    let (worker, mut window) = start(&paths).await;
    let script = async {
        // The rules the window was last sent, and whether it heard of the update.
        let (mut shown, mut updated) = (Vec::new(), false);
        let _ = tokio::time::timeout(Duration::from_secs(10), async {
            while let Some(event) = window.events.recv().await {
                match event {
                    Event::Rules(rules) => {
                        shown = rules.into_iter().map(|rule| rule.payload).collect();
                    }
                    Event::Profiles { profiles, .. } => {
                        updated = profiles.iter().any(|profile| profile.updated_at > 1);
                    }
                    _ => {}
                }
                if updated && shown.iter().any(|payload| payload == "new.example") {
                    return;
                }
            }
        })
        .await;
        window.lifecycle.send(Lifecycle::Stopping).unwrap();
        while window.events.recv().await.is_some() {}
        (updated, shown)
    };
    let (finished, (updated, shown)) = tokio::join!(worker, script);
    serving.abort();
    assert_eq!(
        (finished.is_ok(), updated, shown),
        (true, true, vec!["new.example".to_owned(), String::new()])
    );
}
