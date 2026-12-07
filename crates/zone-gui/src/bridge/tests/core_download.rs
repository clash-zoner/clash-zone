//! Core downloads through the worker, against a stand-in that is both a mirror of GitHub's
//! downloads and the download proxy, which refuses to tunnel to GitHub's API: what it serves
//! cannot be checked against a digest, and the user is asked first.

use std::{
    io::Write as _,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use flate2::{Compression, write::GzEncoder};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::Notify,
};
use zone_core::{
    AppPaths, CoreDownloadSettings, CoreSettings, CoreSource, CoreState, DownloadMirror,
    DownloadProxy, Settings,
};

use super::{Window, free_port, start};
use crate::bridge::{
    Command, Data, DownloadState, Event, Remedy, protocol::Afterwards, stop::Lifecycle,
};

/// The version of the devshell's mihomo, which the stand-in serves as the latest release.
const TAG: &str = "v1.19.34";

/// How the stand-in serves the asset.
#[derive(Clone, Copy)]
enum Asset {
    Whole,
    /// Half of it, and then nothing more.
    Stalled,
}

/// The stand-in's port, and what it notifies once it has started serving the asset.
async fn stand_in(core: Vec<u8>, asset: Asset) -> (u16, Arc<Notify>) {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(&core).unwrap();
    let packed = Arc::new(encoder.finish().unwrap());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let serving = Arc::new(Notify::new());
    let notify = Arc::clone(&serving);
    // Connections that stalled stay open until the test ends.
    let held = Arc::new(Mutex::new(Vec::<TcpStream>::new()));
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let (packed, notify, held) = (Arc::clone(&packed), Arc::clone(&notify), held.clone());
            tokio::spawn(async move {
                let mut head = Vec::new();
                let mut chunk = [0_u8; 1024];
                while !head.windows(4).any(|window| window == b"\r\n\r\n") {
                    match stream.read(&mut chunk).await {
                        Ok(0) | Err(_) => return,
                        Ok(read) => head.extend_from_slice(&chunk[..read]),
                    }
                }
                let head = String::from_utf8_lossy(&head).into_owned();
                let target = head.split(' ').nth(1).unwrap_or_default().to_owned();
                let respond = |status: &str, body: &[u8]| {
                    let mut response = format!(
                        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    )
                    .into_bytes();
                    response.extend_from_slice(body);
                    response
                };
                let response = match (
                    head.starts_with("CONNECT "),
                    target.ends_with("/releases/latest/download/version.txt"),
                    target.contains(&format!("/releases/download/{TAG}/"))
                        && target.ends_with(".gz"),
                ) {
                    (true, _, _) => respond("403 Forbidden", b""),
                    (false, true, _) => respond("200 OK", format!("{TAG}\n").as_bytes()),
                    (false, false, true) => {
                        notify.notify_one();
                        match asset {
                            Asset::Whole => respond("200 OK", &packed),
                            Asset::Stalled => {
                                let whole = respond("200 OK", &packed);
                                let _ = stream.write_all(&whole[..whole.len() / 2]).await;
                                held.lock().unwrap().push(stream);
                                return;
                            }
                        }
                    }
                    (false, false, false) => respond("404 Not Found", b""),
                };
                let _ = stream.write_all(&response).await;
                let _ = stream.shutdown().await;
            });
        }
    });
    (port, serving)
}

/// A home whose settings run the downloaded core, which is not there, and download through the
/// stand-in at `port`; and a stale file a download that never finished left.
fn home_without_its_core(dir: &std::path::Path, port: u16) -> AppPaths {
    let paths = AppPaths::at(dir);
    let bin = paths.downloaded_core().parent().unwrap().to_owned();
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join(".mihomo-0123456789abcdef.part"), "left").unwrap();
    Settings {
        core: CoreSettings {
            source: CoreSource::Managed {
                binary: Some(paths.downloaded_core()),
            },
            mixed_port: free_port(),
            unlock_port: free_port(),
            download: CoreDownloadSettings {
                mirror: Some(
                    DownloadMirror::try_new(format!("http://127.0.0.1:{port}/{{path}}")).unwrap(),
                ),
                proxy: Some(DownloadProxy::try_new(format!("http://127.0.0.1:{port}")).unwrap()),
            },
            ..CoreSettings::default()
        },
        ..Settings::default()
    }
    .save(&paths.settings_file())
    .unwrap();
    paths
}

/// The names in `<home>/bin`, sorted.
fn bin(paths: &AppPaths) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(paths.downloaded_core().parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// What `pick` takes from the first event it takes anything from.
async fn first<T>(window: &mut Window, pick: impl Fn(Event) -> Option<T>) -> T {
    loop {
        match window.events.recv().await.map(&pick) {
            Some(Some(picked)) => return picked,
            Some(None) => {}
            None => panic!("the worker stopped before the event the test waits for"),
        }
    }
}

/// The download's states the window sees until `last`, one `Downloading` for all of them.
async fn states_until(window: &mut Window, last: fn(&DownloadState) -> bool) -> Vec<DownloadState> {
    let mut states: Vec<DownloadState> = Vec::new();
    loop {
        match window.events.recv().await {
            Some(Event::CoreDownload(state)) => {
                let done = last(&state);
                let shown = match state {
                    DownloadState::Downloading { .. } => DownloadState::Downloading {
                        received: 0,
                        total: None,
                    },
                    state => state,
                };
                if states.last() != Some(&shown) {
                    states.push(shown);
                }
                if done {
                    return states;
                }
            }
            Some(_) => {}
            None => panic!("the worker stopped after the download went through {states:?}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_home_without_its_core_downloads_one_and_starts_on_it_once_the_user_confirms() {
    let Some(binary) = std::env::var_os("MIHOMO_BIN").map(PathBuf::from) else {
        eprintln!("MIHOMO_BIN is unset; skipping");
        return;
    };
    let (port, _) = stand_in(std::fs::read(&binary).unwrap(), Asset::Whole).await;
    let home = tempfile::tempdir().unwrap();
    let paths = home_without_its_core(home.path(), port);
    let (worker, mut window) = start(&paths).await;
    let script = async {
        let remedy = first(&mut window, |event| match event {
            Event::StartFailed(_, offered) => Some(offered),
            _ => None,
        })
        .await;
        let swept = bin(&paths);
        window
            .commands
            .send(Command::Refresh(Data::CoreRelease))
            .unwrap();
        let latest = first(&mut window, |event| match event {
            Event::LatestCore(found) => Some(found.map(|version| version.to_string())),
            _ => None,
        })
        .await;
        window
            .commands
            .send(Command::DownloadCore(Afterwards::UseIt))
            .unwrap();
        let asked = states_until(&mut window, |state| {
            matches!(
                state,
                DownloadState::NeedsConfirmation { .. } | DownloadState::Failed(_)
            )
        })
        .await;
        window
            .commands
            .send(Command::ConfirmUnverifiedCore)
            .unwrap();
        let mut running = false;
        let mut installed = Vec::new();
        while !matches!(
            installed.last(),
            Some(DownloadState::Installed { .. } | DownloadState::Failed(_))
        ) {
            match window.events.recv().await {
                Some(Event::Core(CoreState::Running { .. })) => running = true,
                Some(Event::CoreDownload(state)) => installed.push(state),
                Some(_) => {}
                None => panic!("the worker stopped before the core was installed"),
            }
        }
        window.lifecycle.send(Lifecycle::Stopping).unwrap();
        while window.events.recv().await.is_some() {}
        (remedy, swept, latest, asked, installed, running)
    };
    let (finished, (remedy, swept, latest, asked, installed, running)) =
        tokio::join!(worker, script);
    let version = asked.last().and_then(|state| match state {
        DownloadState::NeedsConfirmation { version } => Some(version.clone()),
        _ => None,
    });
    assert_eq!(
        (
            finished.is_ok(),
            remedy,
            swept,
            latest,
            installed,
            running,
            bin(&paths),
            Settings::load(&paths.settings_file()).unwrap().core.source,
        ),
        (
            true,
            Remedy::DownloadCore,
            Vec::<String>::new(),
            Ok(TAG.to_owned()),
            vec![
                DownloadState::Verifying,
                DownloadState::Installed {
                    version: version.clone().unwrap()
                },
            ],
            true,
            vec!["mihomo".to_owned()],
            CoreSource::Managed {
                binary: Some(paths.downloaded_core())
            },
        )
    );
    assert_eq!(
        asked,
        [
            DownloadState::Checking,
            DownloadState::Downloading {
                received: 0,
                total: None
            },
            DownloadState::Verifying,
            DownloadState::NeedsConfirmation {
                version: version.unwrap()
            },
        ]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancelled_download_leaves_nothing_behind() {
    let (port, serving) = stand_in(vec![0; 4 * 1024 * 1024], Asset::Stalled).await;
    let home = tempfile::tempdir().unwrap();
    let paths = home_without_its_core(home.path(), port);
    let (worker, mut window) = start(&paths).await;
    let script = async {
        window
            .until(|event| matches!(event, Event::StartFailed(..)))
            .await;
        window
            .commands
            .send(Command::DownloadCore(Afterwards::UseIt))
            .unwrap();
        serving.notified().await;
        states_until(&mut window, |state| {
            matches!(state, DownloadState::Downloading { received: 1.., .. })
        })
        .await;
        let downloading = bin(&paths);
        window.commands.send(Command::CancelCoreDownload).unwrap();
        window
            .until(|event| *event == Event::CoreDownload(DownloadState::Idle))
            .await;
        // The download's task ends at its next await, and takes its file with it.
        let left = tokio::time::timeout(Duration::from_secs(5), async {
            while !bin(&paths).is_empty() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
        window.lifecycle.send(Lifecycle::Stopping).unwrap();
        // Nothing the cancelled download sent after it reaches the window.
        let mut after = Vec::new();
        while let Some(event) = window.events.recv().await {
            if let Event::CoreDownload(state) = event {
                after.push(state);
            }
        }
        (downloading.len(), left.is_ok(), after)
    };
    let (finished, (downloading, emptied, after)) = tokio::join!(worker, script);
    assert_eq!(
        (finished.is_ok(), downloading, emptied, after),
        (true, 1, true, vec![])
    );
}
