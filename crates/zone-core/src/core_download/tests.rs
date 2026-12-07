//! Downloads from a fake GitHub on this machine, of a stand-in core: a script that reports a
//! version for `-v`, takes any config for `-t` or refuses it, and fails to run as a core. The
//! end-to-end tests at the bottom run a real mihomo (`MIHOMO_BIN`) and skip without it.

use std::{
    fs,
    io::Write as _,
    path::{Path, PathBuf},
    sync::Arc,
};

use aws_lc_rs::digest::{SHA256, digest};
use flate2::{Compression, write::GzEncoder};

use super::{
    Checksum, CoreDownloadError, DownloadMirror, DownloadProxy, Progress, Release, Source, Version,
    asset::Target, download, latest, release, source::Limits, sweep,
};
use crate::{
    AppPaths, CoreState, DesktopIntegration, FetchRoute, ProxyAddress, Session, TookOver,
    fake_http::{FakeRequest, FakeResponse, FakeServer},
    settings::{CoreDownloadSettings, CoreSettings, CoreSource, Settings},
};

/// The release the fake GitHub has.
const TAG: &str = "v1.19.99";
/// Small enough for the cases that go over them.
const LIMITS: Limits = Limits {
    download: 64 * 1024 * 1024,
    core: 128 * 1024 * 1024,
};

/// A stand-in core of `version` that exits with `check` for `mihomo -t`.
fn stand_in(version: &str, check: u8) -> Vec<u8> {
    format!(
        "#!/bin/sh\n\
         case \"$1\" in -v) echo \"Mihomo Meta {version} linux amd64 with go1.26.0 test\"; exit 0 ;; esac\n\
         case \" $* \" in *\" -t \"*) exit {check} ;; esac\n\
         exit 1\n"
    )
    .into_bytes()
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(bytes).unwrap();
    encoder.finish().unwrap()
}

/// GitHub's `sha256:<hex>` for `bytes`.
fn listed_digest(bytes: &[u8]) -> String {
    digest(&SHA256, bytes)
        .as_ref()
        .iter()
        .fold("sha256:".to_owned(), |hex, byte| format!("{hex}{byte:02x}"))
}

fn asset() -> String {
    Target::current()
        .unwrap()
        .asset(&Version::from_tag(TAG).unwrap())
}

/// What the fake GitHub serves: `version.txt`, the API's listing of the release, and the asset.
#[derive(Clone)]
struct Github {
    packed: Vec<u8>,
    /// The listing's digest; `None` for an API that does not answer.
    listed: Option<String>,
}

impl Github {
    fn of(core: &[u8]) -> Self {
        let packed = gzip(core);
        Self {
            listed: Some(listed_digest(&packed)),
            packed,
        }
    }

    /// The answer to `request`, which a mirror or a proxy may have passed on: only the end of the
    /// path counts.
    fn answer(&self, request: &FakeRequest) -> FakeResponse {
        let target = &request.target;
        let asset = asset();
        match (
            target.ends_with("/releases/latest/download/version.txt"),
            target.ends_with(&format!("/repos/MetaCubeX/mihomo/releases/tags/{TAG}")),
            target.ends_with(&format!("/releases/download/{TAG}/{asset}")),
            &self.listed,
        ) {
            (true, _, _, _) => FakeResponse::new(200, format!("{TAG}\n")),
            (_, true, _, Some(listed)) => FakeResponse::new(
                200,
                serde_json::json!({
                    "assets": [
                        {"name": "mihomo-linux-386-v1.19.99.gz", "size": 1, "digest": "sha256:00"},
                        {"name": asset, "size": self.packed.len(), "digest": listed},
                    ]
                })
                .to_string(),
            ),
            (_, true, _, None) => FakeResponse::new(503, "rate limited"),
            (_, _, true, _) => FakeResponse::new(200, self.packed.clone()),
            (false, false, false, _) => FakeResponse::new(404, "not found"),
        }
    }

    async fn serve(self) -> FakeServer {
        FakeServer::start(move |request| self.answer(request)).await
    }
}

/// A source with GitHub and its API both at `server`.
fn source_at(server: &FakeServer, settings: &CoreDownloadSettings, limits: Limits) -> Source {
    Source::new(settings, FetchRoute::Direct).unwrap().at(
        &server.url("/"),
        &server.url("/"),
        limits,
    )
}

/// A home whose runtime config `mihomo -t` gets to check.
fn home() -> (tempfile::TempDir, AppPaths) {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(dir.path());
    fs::create_dir_all(paths.core_home()).unwrap();
    fs::write(paths.runtime_config(), "mixed-port: 0\n").unwrap();
    (dir, paths)
}

/// The names in `<home>/bin`, sorted.
fn bin(paths: &AppPaths) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(paths.downloaded_core().parent().unwrap())
        .map(|listing| {
            listing
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

/// The latest release from `source`, downloaded into `paths` and unpacked.
async fn fetch(source: &Source, paths: &AppPaths) -> Result<super::Staged, CoreDownloadError> {
    let version = latest(source).await?;
    let release = release(source, version).await?;
    download(source, paths, &release, |_| {}).await
}

/// [`fetch`], and the core run for its version and the runtime config.
async fn fetch_checked(
    source: &Source,
    paths: &AppPaths,
) -> Result<super::Checked, CoreDownloadError> {
    fetch(source, paths).await?.check(paths).await
}

#[tokio::test]
async fn a_download_is_checked_and_swapped_in_keeping_the_core_before() {
    let (_dir, paths) = home();
    let first = stand_in(TAG, 0);
    let server = Github::of(&first).serve().await;
    let source = source_at(&server, &CoreDownloadSettings::default(), LIMITS);
    let staged = fetch(&source, &paths).await.unwrap();
    let staged_as = (staged.version().tag(), staged.checksum(), bin(&paths).len());
    let installed = staged.check(&paths).await.unwrap().install(&paths).unwrap();
    let after_first = (fs::read(paths.downloaded_core()).unwrap(), bin(&paths));
    // The same release again stands in for a newer one: the core before is kept, and comes back.
    let second = fetch_checked(&source, &paths)
        .await
        .unwrap()
        .install(&paths)
        .unwrap();
    let after_second = bin(&paths);
    second.roll_back(&paths).unwrap();
    assert_eq!(
        (
            staged_as,
            installed.version.tag(),
            after_first,
            after_second,
            fs::read(paths.downloaded_core()).unwrap(),
            bin(&paths),
        ),
        (
            (TAG.to_owned(), Checksum::Matched, 1),
            TAG.to_owned(),
            (first.clone(), vec!["mihomo".to_owned()]),
            vec!["mihomo".to_owned(), "mihomo.previous".to_owned()],
            first,
            vec!["mihomo".to_owned()],
        )
    );
}

#[tokio::test]
async fn a_mirror_gets_githubs_downloads_but_not_its_api() {
    let github = Github::of(&stand_in(TAG, 0));
    let (api, mirror) = (github.clone().serve().await, github.serve().await);
    let downloaded = |mirror: String| {
        let api = api.url("/");
        async move {
            let (_dir, paths) = home();
            let settings = CoreDownloadSettings {
                mirror: Some(DownloadMirror::try_new(mirror).unwrap()),
                proxy: None,
            };
            // Requests that still went to GitHub would fail: nothing answers there.
            let source = Source::new(&settings, FetchRoute::Direct).unwrap().at(
                "http://127.0.0.1:1/",
                &api,
                LIMITS,
            );
            fetch(&source, &paths).await.map(|staged| staged.checksum())
        }
    };
    let prefixed = downloaded(mirror.url("/")).await.unwrap();
    let templated = downloaded(mirror.url("/github/{path}")).await.unwrap();
    let asked = |server: &FakeServer| {
        server
            .requests()
            .into_iter()
            .map(|request| request.target)
            .collect::<Vec<_>>()
    };
    let asset = asset();
    assert_eq!(
        (prefixed, templated, asked(&mirror), asked(&api)),
        (
            Checksum::Matched,
            Checksum::Matched,
            vec![
                "/http://127.0.0.1:1/MetaCubeX/mihomo/releases/latest/download/version.txt"
                    .to_owned(),
                format!("/http://127.0.0.1:1/MetaCubeX/mihomo/releases/download/{TAG}/{asset}"),
                "/github/MetaCubeX/mihomo/releases/latest/download/version.txt".to_owned(),
                format!("/github/MetaCubeX/mihomo/releases/download/{TAG}/{asset}"),
            ],
            vec![format!("/repos/MetaCubeX/mihomo/releases/tags/{TAG}"); 2],
        )
    );
}

#[tokio::test]
async fn a_proxy_takes_every_request_and_without_one_the_mixed_port_takes_what_fails_directly() {
    // As a proxy, the fake GitHub is asked for whole URLs, which end as GitHub's paths do.
    let proxy = Github::of(&stand_in(TAG, 0)).serve().await;
    let address = ProxyAddress::loopback(url::Url::parse(&proxy.url("/")).unwrap().port().unwrap());
    // GitHub and its API where nothing answers: a direct request fails.
    let through = |settings: CoreDownloadSettings, route: FetchRoute| async move {
        let (_dir, paths) = home();
        let source = Source::new(&settings, route).unwrap().at(
            "http://127.0.0.1:1/",
            "http://127.0.0.1:1/api/",
            LIMITS,
        );
        fetch(&source, &paths).await.map(|staged| staged.checksum())
    };
    let set = through(
        CoreDownloadSettings {
            mirror: None,
            proxy: Some(DownloadProxy::try_new(address.http_url()).unwrap()),
        },
        FetchRoute::Direct,
    )
    .await
    .unwrap();
    let asked_when_set = proxy.requests().len();
    let fallen_back = through(
        CoreDownloadSettings::default(),
        FetchRoute::ThenViaMixedPort(address),
    )
    .await
    .unwrap();
    let asset = asset();
    let once = [
        "http://127.0.0.1:1/MetaCubeX/mihomo/releases/latest/download/version.txt".to_owned(),
        format!("http://127.0.0.1:1/api/repos/MetaCubeX/mihomo/releases/tags/{TAG}"),
        format!("http://127.0.0.1:1/MetaCubeX/mihomo/releases/download/{TAG}/{asset}"),
    ];
    assert_eq!(
        (
            set,
            fallen_back,
            asked_when_set,
            proxy
                .requests()
                .into_iter()
                .map(|request| request.target)
                .collect::<Vec<_>>(),
        ),
        (
            Checksum::Matched,
            Checksum::Matched,
            3,
            once.iter().chain(&once).cloned().collect::<Vec<_>>(),
        )
    );
}

#[tokio::test]
async fn a_download_that_fails_a_check_leaves_the_core_before_and_nothing_else() {
    let good = stand_in(TAG, 0);
    let packed = gzip(&good);
    let cases = [
        (
            "digest",
            Github {
                listed: Some(listed_digest(b"something else")),
                ..Github::of(&good)
            },
            LIMITS,
        ),
        (
            "truncated",
            Github {
                packed: packed[..packed.len() / 2].to_vec(),
                listed: None,
            },
            LIMITS,
        ),
        (
            "not gzip",
            Github {
                packed: b"<html>blocked</html>".to_vec(),
                listed: None,
            },
            LIMITS,
        ),
        (
            "download too large",
            Github::of(&good),
            Limits {
                download: 16,
                ..LIMITS
            },
        ),
        (
            "core too large",
            Github::of(&good),
            Limits { core: 16, ..LIMITS },
        ),
        (
            "other version",
            Github::of(&stand_in("v1.19.98", 0)),
            LIMITS,
        ),
        ("config refused", Github::of(&stand_in(TAG, 1)), LIMITS),
    ];
    let mut outcomes = Vec::new();
    for (case, github, limits) in cases {
        let (_dir, paths) = home();
        fs::create_dir_all(paths.downloaded_core().parent().unwrap()).unwrap();
        fs::write(paths.downloaded_core(), b"the core before").unwrap();
        let server = github.serve().await;
        let failed = fetch_checked(
            &source_at(&server, &CoreDownloadSettings::default(), limits),
            &paths,
        )
        .await;
        let kind = match failed {
            Err(CoreDownloadError::DigestMismatch) => "digest",
            Err(CoreDownloadError::NotGzip(_)) => "not gzip",
            Err(CoreDownloadError::TooLarge(16)) => "too large",
            Err(CoreDownloadError::OtherVersion { .. }) => "other version",
            Err(CoreDownloadError::Rejected(_)) => "config refused",
            Err(_) | Ok(_) => "other",
        };
        outcomes.push((
            case,
            kind,
            fs::read(paths.downloaded_core()).unwrap(),
            bin(&paths),
        ));
    }
    let left = |case, kind| {
        (
            case,
            kind,
            b"the core before".to_vec(),
            vec!["mihomo".to_owned()],
        )
    };
    assert_eq!(
        outcomes,
        [
            left("digest", "digest"),
            left("truncated", "not gzip"),
            left("not gzip", "not gzip"),
            left("download too large", "too large"),
            left("core too large", "too large"),
            left("other version", "other version"),
            left("config refused", "config refused"),
        ]
    );
}

/// A server that writes `answer`'s bytes for each request head as they are, then closes the
/// connection: what the fake HTTP server, which always sends whole bodies of a known length,
/// cannot. Returns its URL and the request heads it got.
async fn raw(
    answer: impl Fn(&str) -> Vec<u8> + Send + Sync + 'static,
) -> (String, Arc<std::sync::Mutex<Vec<String>>>) {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let (answer, heads) = (
        Arc::new(answer),
        Arc::new(std::sync::Mutex::new(Vec::new())),
    );
    let asked = Arc::clone(&heads);
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let (answer, asked) = (Arc::clone(&answer), Arc::clone(&asked));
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
                let _ = stream.write_all(&answer(&head)).await;
                asked.lock().unwrap().push(head);
                let _ = stream.shutdown().await;
            });
        }
    });
    (url, heads)
}

/// GitHub at a server that answers without a length and closes the connection where the body
/// ends, as a mirror may: `version.txt`, and the release's asset, the `.gz` of `core`.
async fn without_length(core: &[u8]) -> String {
    let packed = gzip(core);
    let (url, _) = raw(move |head| {
        let body = match head.contains("/version.txt ") {
            true => format!("{TAG}\n").into_bytes(),
            false => packed.clone(),
        };
        [
            b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".as_slice(),
            &body,
        ]
        .concat()
    })
    .await;
    url
}

/// A server whose every answer promises a body of a kilobyte and breaks off after ten bytes.
async fn breaking_off() -> (String, Arc<std::sync::Mutex<Vec<String>>>) {
    raw(|_| {
        b"HTTP/1.1 200 OK\r\nContent-Length: 1024\r\nConnection: close\r\n\r\n0123456789".to_vec()
    })
    .await
}

#[tokio::test]
async fn an_answer_that_breaks_off_directly_is_fetched_again_through_the_mixed_port() {
    let (_dir, paths) = home();
    let (direct, asked_directly) = breaking_off().await;
    let proxy = Github::of(&stand_in(TAG, 0)).serve().await;
    let address = ProxyAddress::loopback(url::Url::parse(&proxy.url("/")).unwrap().port().unwrap());
    // GitHub and its API both answer directly, and break off every time.
    let source = Source::new(
        &CoreDownloadSettings::default(),
        FetchRoute::ThenViaMixedPort(address),
    )
    .unwrap()
    .at(&direct, &direct, LIMITS);
    let checksum = fetch(&source, &paths)
        .await
        .map(|staged| staged.checksum())
        .map_err(|error| error.to_string());
    assert_eq!(
        (
            checksum,
            asked_directly.lock().unwrap().len(),
            proxy.requests().len()
        ),
        (Ok(Checksum::Matched), 3, 3)
    );
}

#[tokio::test]
async fn an_api_listing_that_breaks_off_leaves_the_download_unverified() {
    let (_dir, paths) = home();
    let github = Github::of(&stand_in(TAG, 0)).serve().await;
    let (api, _) = breaking_off().await;
    let source = Source::new(&CoreDownloadSettings::default(), FetchRoute::Direct)
        .unwrap()
        .at(&github.url("/"), &api, LIMITS);
    let staged = fetch(&source, &paths).await.unwrap();
    assert_eq!(
        (staged.version().tag(), staged.checksum()),
        (TAG.to_owned(), Checksum::Unknown)
    );
}

#[tokio::test]
async fn a_download_of_unknown_size_says_it_is_checked_once_all_of_it_came() {
    let (_dir, paths) = home();
    // Nothing answers for the API either: no size from there.
    let source = Source::new(&CoreDownloadSettings::default(), FetchRoute::Direct)
        .unwrap()
        .at(
            &without_length(&stand_in(TAG, 0)).await,
            "http://127.0.0.1:1/",
            LIMITS,
        );
    let heard = Arc::new(std::sync::Mutex::new(Vec::new()));
    let record = Arc::clone(&heard);
    let release = release(&source, latest(&source).await.unwrap())
        .await
        .unwrap();
    download(&source, &paths, &release, move |progress| {
        record.lock().unwrap().push(progress)
    })
    .await
    .unwrap();
    let heard = heard.lock().unwrap().clone();
    assert_eq!(
        (
            heard.first().copied(),
            heard.last().copied(),
            heard.iter().all(|progress| matches!(
                progress,
                Progress::Checking | Progress::Receiving { total: None, .. }
            )),
        ),
        (
            Some(Progress::Receiving {
                received: 0,
                total: None
            }),
            Some(Progress::Checking),
            true
        )
    );
}

#[tokio::test]
async fn an_unverified_download_runs_only_once_it_is_checked() {
    let (dir, paths) = home();
    // A stand-in that leaves a mark wherever it runs.
    let mark = dir.path().join("ran");
    let core = [
        format!("#!/bin/sh\ntouch '{}'\n", mark.display()).as_bytes(),
        &stand_in(TAG, 0)["#!/bin/sh\n".len()..],
    ]
    .concat();
    let server = Github {
        listed: None,
        ..Github::of(&core)
    }
    .serve()
    .await;
    let source = source_at(&server, &CoreDownloadSettings::default(), LIMITS);
    let staged = fetch(&source, &paths).await.unwrap();
    let before = (staged.checksum(), mark.exists());
    let checked = staged
        .check(&paths)
        .await
        .map(|checked| checked.version().tag());
    assert_eq!(
        (
            before,
            checked.map_err(|error| error.to_string()),
            mark.exists()
        ),
        ((Checksum::Unknown, false), Ok(TAG.to_owned()), true)
    );
}

#[tokio::test]
async fn an_api_that_does_not_answer_leaves_the_download_unverified() {
    let (_dir, paths) = home();
    let server = Github {
        listed: None,
        ..Github::of(&stand_in(TAG, 0))
    }
    .serve()
    .await;
    let source = source_at(&server, &CoreDownloadSettings::default(), LIMITS);
    let staged = fetch(&source, &paths).await.unwrap();
    assert_eq!(
        (staged.version().tag(), staged.checksum()),
        (TAG.to_owned(), Checksum::Unknown)
    );
}

#[tokio::test]
async fn a_dropped_download_and_a_crashed_one_leave_nothing() {
    let (_dir, paths) = home();
    let server = Github::of(&stand_in(TAG, 0)).serve().await;
    let source = source_at(&server, &CoreDownloadSettings::default(), LIMITS);
    drop(fetch(&source, &paths).await.unwrap());
    let dropped = bin(&paths);
    let dir = paths.downloaded_core().parent().unwrap().to_owned();
    fs::write(dir.join(".mihomo-0123456789abcdef.part"), "").unwrap();
    fs::write(dir.join("mihomo"), "kept").unwrap();
    sweep(&paths);
    assert_eq!((dropped, bin(&paths)), (vec![], vec!["mihomo".to_owned()]));
}

/// The devshell's mihomo; the end-to-end tests skip without it.
fn mihomo() -> Option<PathBuf> {
    std::env::var_os("MIHOMO_BIN")
        .map(PathBuf::from)
        .or_else(|| {
            eprintln!("skipping: MIHOMO_BIN is not set; run the tests inside `nix develop`");
            None
        })
}

/// A session on a home whose settings run `binary`, on ports of its own.
async fn session_on(paths: &AppPaths, binary: &Path) -> Session {
    let port = || {
        std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    };
    Settings {
        core: CoreSettings {
            source: CoreSource::Managed {
                binary: Some(binary.to_owned()),
            },
            mixed_port: port(),
            unlock_port: port(),
            ..CoreSettings::default()
        },
        ..Settings::default()
    }
    .save(&paths.settings_file())
    .unwrap();
    Session::start(paths.clone(), DesktopIntegration::Disabled)
        .await
        .unwrap()
}

/// The release of the devshell's mihomo, served by a fake GitHub.
async fn real_release(binary: &Path) -> (FakeServer, Source, Release) {
    let reported = super::version::of(binary).await.unwrap();
    let packed = gzip(&fs::read(binary).unwrap());
    let tag = reported.tag();
    let asset = Target::current().unwrap().asset(&reported);
    let listed = listed_digest(&packed);
    let packed = Arc::new(packed);
    let server =
        FakeServer::start(
            move |request| match request.target.ends_with(&format!("/{asset}")) {
                true => FakeResponse::new(200, packed.as_ref().clone()),
                false => FakeResponse::new(
                    200,
                    serde_json::json!({
                        "assets": [{"name": asset, "size": packed.len(), "digest": listed}]
                    })
                    .to_string(),
                ),
            },
        )
        .await;
    let source = source_at(&server, &CoreDownloadSettings::default(), LIMITS);
    let release = release(&source, Version::from_tag(&tag).unwrap())
        .await
        .unwrap();
    (server, source, release)
}

#[tokio::test]
async fn the_downloaded_core_takes_over_from_the_installed_one() {
    let Some(binary) = mihomo() else { return };
    let (_dir, paths) = home();
    let mut session = session_on(&paths, &binary).await;
    let (_server, source, release) = real_release(&binary).await;
    let installed = download(&source, &paths, &release, |_| {})
        .await
        .unwrap()
        .check(&paths)
        .await
        .unwrap()
        .install(&paths)
        .unwrap();
    let ran = session
        .run_downloaded_core(&installed)
        .await
        .map(|took| matches!(took, TookOver::Cleanly))
        .map_err(|error| error.to_string());
    let running = matches!(*session.core_state().borrow(), CoreState::Running { .. });
    let source = session.settings().core.source.clone();
    session.shutdown().await;
    assert_eq!(
        (ran, running, source),
        (
            Ok(true),
            true,
            CoreSource::Managed {
                binary: Some(paths.downloaded_core())
            }
        )
    );
}

#[tokio::test]
async fn a_downloaded_core_that_does_not_start_puts_the_one_before_back() {
    let Some(binary) = mihomo() else { return };
    let (_dir, paths) = home();
    // The real core runs from the download's place, as one downloaded before.
    fs::create_dir_all(paths.downloaded_core().parent().unwrap()).unwrap();
    fs::copy(&binary, paths.downloaded_core()).unwrap();
    let mut session = session_on(&paths, &paths.downloaded_core()).await;
    let server = Github::of(&stand_in(TAG, 0)).serve().await;
    let source = source_at(&server, &CoreDownloadSettings::default(), LIMITS);
    let installed = fetch_checked(&source, &paths)
        .await
        .unwrap()
        .install(&paths)
        .unwrap();
    let ran = session.run_downloaded_core(&installed).await.is_ok();
    let running = matches!(*session.core_state().borrow(), CoreState::Running { .. });
    let back = fs::read(paths.downloaded_core()).unwrap() == fs::read(&binary).unwrap();
    session.shutdown().await;
    assert_eq!(
        (ran, running, back, bin(&paths)),
        (false, true, true, vec!["mihomo".to_owned()])
    );
}

#[tokio::test]
async fn a_downloaded_core_that_took_over_stays_when_the_system_proxy_cannot_follow_it() {
    use std::os::unix::fs::PermissionsExt as _;

    use crate::{
        DesktopProxy, GnomeProxy, ProcessRunner, ProxyOwner, settings::SystemProxySettings,
    };

    let Some(binary) = mihomo() else { return };
    let (dir, paths) = home();
    // A copy downloaded before, which is not the core that comes now: going back would show.
    fs::create_dir_all(paths.downloaded_core().parent().unwrap()).unwrap();
    fs::write(paths.downloaded_core(), stand_in(TAG, 0)).unwrap();
    // A desktop that refuses every proxy setting, so a system proxy wanted on stays off and
    // fails again once the new core runs.
    let refusing = dir.path().join("refusing");
    fs::create_dir_all(&refusing).unwrap();
    fs::write(refusing.join("gsettings"), "#!/bin/sh\nexit 1\n").unwrap();
    fs::set_permissions(
        refusing.join("gsettings"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let desktop = DesktopIntegration::Backend {
        proxy: DesktopProxy::Gnome(GnomeProxy::new(ProcessRunner::with_env([(
            "PATH",
            refusing.display().to_string(),
        )]))),
        owner: ProxyOwner::at(dir.path().join("desktop-proxy.owner")),
    };
    let port = || {
        std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    };
    Settings {
        core: CoreSettings {
            source: CoreSource::Managed {
                binary: Some(binary.clone()),
            },
            mixed_port: port(),
            unlock_port: port(),
            ..CoreSettings::default()
        },
        system_proxy: SystemProxySettings {
            enable: true,
            ..SystemProxySettings::default()
        },
        ..Settings::default()
    }
    .save(&paths.settings_file())
    .unwrap();
    let mut session = Session::start(paths.clone(), desktop).await.unwrap();
    let (_server, source, release) = real_release(&binary).await;
    let installed = download(&source, &paths, &release, |_| {})
        .await
        .unwrap()
        .check(&paths)
        .await
        .unwrap()
        .install(&paths)
        .unwrap();
    let ran = session
        .run_downloaded_core(&installed)
        .await
        .map(|took| matches!(took, TookOver::ButNotTheSystemProxy(_)))
        .map_err(|error| error.to_string());
    let running = matches!(*session.core_state().borrow(), CoreState::Running { .. });
    let named = session.settings().core.source.clone();
    let kept = fs::read(paths.downloaded_core()).unwrap() == fs::read(&binary).unwrap();
    session.shutdown().await;
    assert_eq!(
        (ran, running, named, kept),
        (
            Ok(true),
            true,
            CoreSource::Managed {
                binary: Some(paths.downloaded_core())
            },
            true
        )
    );
}
