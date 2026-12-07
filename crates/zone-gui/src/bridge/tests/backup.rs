//! Restoring a backup into a home the core did not start from, against stand-ins for an attached
//! core and a WebDAV server.

use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use zone_core::{
    AppPaths, BackupSettings, CoreSettings, CoreState, Settings, ThemeMode, WebDavSettings,
    export_backup,
};

use super::{FakeCore, Window, free_port, start};
use crate::bridge::{Command, Data, Event, stop::Lifecycle};

const RESTORED_INDEX: &str = "profiles = []\n";

/// A home with `settings` and a profile index that does not load, so no session starts; and the
/// backup of a working home whose settings are `settings` in the dark theme, written to
/// `archive`. Returns the home's paths and the backed-up settings.
fn broken_home_and_backup(
    home: &Path,
    settings: &Settings,
    archive: &Path,
) -> (AppPaths, Settings) {
    let working = tempfile::tempdir().unwrap();
    let working = AppPaths::at(working.path());
    let mut backed_up = settings.clone();
    backed_up.ui.theme = ThemeMode::Dark;
    backed_up.save(&working.settings_file()).unwrap();
    std::fs::write(working.profiles_index(), RESTORED_INDEX).unwrap();
    export_backup(&working, archive).unwrap();
    let paths = AppPaths::at(home);
    settings.save(&paths.settings_file()).unwrap();
    std::fs::write(paths.profiles_index(), "profiles = [not toml").unwrap();
    (paths, backed_up)
}

/// What the window sees after the start failed and it sent `commands`, up to the core attached;
/// then the worker is stopped.
async fn after_a_failed_start(window: &mut Window, commands: Vec<Command>) -> Vec<Event> {
    window
        .until(|event| matches!(event, Event::StartFailed(..)))
        .await;
    commands
        .into_iter()
        .for_each(|command| window.commands.send(command).unwrap());
    let mut seen = Vec::new();
    loop {
        match window.events.recv().await {
            Some(Event::Core(CoreState::Attached { .. })) => break,
            Some(event) => seen.push(event),
            None => panic!("the worker stopped before the core attached, having reported {seen:?}"),
        }
    }
    window.lifecycle.send(Lifecycle::Stopping).unwrap();
    while window.events.recv().await.is_some() {}
    seen
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn importing_a_backup_file_repairs_a_home_the_core_did_not_start_from() {
    let core = FakeCore::start(r#"{"proxies":{}}"#, Duration::ZERO).await;
    let home = tempfile::tempdir().unwrap();
    let archive = home.path().join("backup.zip");
    let settings = Settings {
        core: CoreSettings {
            source: core.attached(),
            mixed_port: free_port(),
            ..CoreSettings::default()
        },
        ..Settings::default()
    };
    let (paths, backed_up) = broken_home_and_backup(home.path(), &settings, &archive);
    let (worker, mut window) = start(&paths).await;
    let script = after_a_failed_start(&mut window, vec![Command::ImportBackup(archive.clone())]);
    let (finished, _) = tokio::join!(worker, script);
    assert_eq!(
        (
            finished.is_ok(),
            Settings::load(&paths.settings_file()).unwrap(),
            std::fs::read_to_string(paths.profiles_index()).unwrap(),
        ),
        (true, backed_up, RESTORED_INDEX.to_owned())
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_webdav_restore_repairs_a_home_the_core_did_not_start_from() {
    let core = FakeCore::start(r#"{"proxies":{}}"#, Duration::ZERO).await;
    let home = tempfile::tempdir().unwrap();
    let archive = home.path().join("backup.zip");
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let settings = Settings {
        core: CoreSettings {
            source: core.attached(),
            mixed_port: free_port(),
            ..CoreSettings::default()
        },
        backup: BackupSettings {
            webdav: Some(WebDavSettings {
                url: format!("http://{}/", server.local_addr().unwrap()),
                username: "user".into(),
                password: "password".into(),
            }),
            ..BackupSettings::default()
        },
        ..Settings::default()
    };
    let (paths, backed_up) = broken_home_and_backup(home.path(), &settings, &archive);
    let served = Arc::<Mutex<Vec<String>>>::default();
    let webdav = tokio::spawn({
        let (bytes, served) = (std::fs::read(&archive).unwrap(), Arc::clone(&served));
        async move {
            while let Ok((stream, _)) = server.accept().await {
                serve_one_backup(stream, &bytes, &served).await;
            }
        }
    });
    let (worker, mut window) = start(&paths).await;
    // The settings page lists the server's backups when it opens, and the user restores one.
    let script = after_a_failed_start(
        &mut window,
        vec![
            Command::Refresh(Data::Backups),
            Command::RestoreBackup("backup.zip".into()),
        ],
    );
    let (finished, seen) = tokio::join!(worker, script);
    webdav.abort();
    let listed = seen
        .iter()
        .find(|event| matches!(event, Event::Backups(_)))
        .cloned();
    assert_eq!(
        (
            finished.is_ok(),
            listed,
            served.lock().unwrap().clone(),
            Settings::load(&paths.settings_file()).unwrap(),
            std::fs::read_to_string(paths.profiles_index()).unwrap(),
        ),
        (
            true,
            Some(Event::Backups(Vec::new())),
            vec!["PROPFIND /".to_owned(), "GET /backup.zip".to_owned()],
            backed_up,
            RESTORED_INDEX.to_owned(),
        )
    );
}

/// Answer one request as a WebDAV server holding only `backup.zip`, with `bytes`, that has no
/// listing to give; logs the method and path.
async fn serve_one_backup(mut stream: TcpStream, bytes: &[u8], served: &Mutex<Vec<String>>) {
    let mut received = Vec::new();
    let head_end = loop {
        match received.windows(4).position(|window| window == b"\r\n\r\n") {
            Some(end) => break end + 4,
            None => {
                let mut chunk = [0; 1024];
                match stream.read(&mut chunk).await {
                    Ok(0) | Err(_) => return,
                    Ok(read) => received.extend_from_slice(&chunk[..read]),
                }
            }
        }
    };
    let head = String::from_utf8_lossy(&received[..head_end]).into_owned();
    let length = head
        .lines()
        .find_map(|line| {
            line.to_ascii_lowercase()
                .strip_prefix("content-length:")
                .and_then(|length| length.trim().parse::<usize>().ok())
        })
        .unwrap_or(0);
    // The body is read too: a socket closed on unread bytes resets the connection.
    while received.len() < head_end + length {
        let mut chunk = [0; 1024];
        match stream.read(&mut chunk).await {
            Ok(0) | Err(_) => return,
            Ok(read) => received.extend_from_slice(&chunk[..read]),
        }
    }
    let request: Vec<&str> = head
        .lines()
        .next()
        .unwrap_or_default()
        .split(' ')
        .take(2)
        .collect();
    served.lock().unwrap().push(request.join(" "));
    let (status, body) = match request.as_slice() {
        ["GET", "/backup.zip"] => ("200 OK", bytes),
        _ => ("404 Not Found", &[][..]),
    };
    let length = body.len();
    let head =
        format!("HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n");
    let _ = stream.write_all(head.as_bytes()).await;
    let _ = stream.write_all(body).await;
    let _ = stream.shutdown().await;
}
