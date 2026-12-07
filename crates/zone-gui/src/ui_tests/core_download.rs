//! The core download: on the Core settings of a managed core, and on the screen shown when no core
//! was found to start.

use std::path::PathBuf;

use gpui_kit::TestAppContext;
use zone_core::{
    AttachEndpoint, ConfigDelivery, CoreDownloadSettings, CoreSettings, CoreSource, CoreVersion,
    Cores, DownloadMirror, DownloadProxy, Settings,
};

use super::{
    SELECT_ALL, Ui,
    settings::{enter, open, saved},
};
use crate::bridge::{Afterwards, Command, DownloadState, Event, Remedy};

/// Where the app keeps its download in these tests.
const DOWNLOADED: &str = "/home/me/.local/share/clash-zone/bin/mihomo";

fn version(tag: &str) -> CoreVersion {
    CoreVersion::try_new(tag).unwrap()
}

/// The installed core 1.19.34, and a download of `downloaded`.
fn cores(downloaded: Option<&str>) -> Event {
    Event::Cores(Cores {
        installed: Some(version("v1.19.34")),
        downloaded: downloaded.map(version),
        download_path: PathBuf::from(DOWNLOADED),
        tun_wrapper: false,
    })
}

/// What the element `id` is labelled, if it is there.
fn label(ui: &mut Ui, id: &str) -> Option<String> {
    ui.try_find(id)
        .and_then(|found| found.label().map(str::to_owned))
}

#[gpui_kit::test]
fn only_a_managed_core_offers_the_download(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    open(&mut ui, &Settings::default(), "core");
    ui.receive(cores(None));
    ui.receive(Event::LatestCore(Ok(version("v1.19.40"))));
    ui.frames();
    let shown = |ui: &mut Ui| {
        [
            "settings-core-download",
            "settings-core-mirror",
            "settings-core-proxy",
        ]
        .map(|id| ui.try_find(id).is_some())
    };
    let managed = shown(&mut ui);
    ui.receive(Event::Settings(Box::new(Settings {
        core: CoreSettings {
            source: CoreSource::Attach {
                endpoint: AttachEndpoint::Unix {
                    path: "/run/mihomo.sock".into(),
                },
                delivery: ConfigDelivery::Payload,
            },
            ..CoreSettings::default()
        },
        ..Settings::default()
    })));
    ui.frames();
    ui.frames();
    assert_eq!((managed, shown(&mut ui)), ([true; 3], [false; 3]));
}

#[gpui_kit::test]
fn the_download_sends_its_commands_and_shows_how_far_it_has_come(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    open(&mut ui, &Settings::default(), "core");
    ui.receive(cores(Some("v1.19.34")));
    ui.frames();
    ui.click("settings-core-download");
    ui.click("settings-core-update-copy");
    let asked = ui.sent();
    ui.receive(Event::CoreDownload(DownloadState::Downloading {
        received: 12 * 1024 * 1024,
        total: Some(24 * 1024 * 1024),
    }));
    ui.frames();
    let downloading = (
        label(&mut ui, "core-download-state"),
        ui.try_find("settings-core-download").is_some(),
    );
    ui.click("core-download-cancel");
    let cancelled = ui.sent();
    ui.receive(Event::CoreDownload(DownloadState::NeedsConfirmation {
        version: version("v1.19.40"),
    }));
    ui.frames();
    let asking = label(&mut ui, "core-download-state");
    ui.click("core-download-install");
    assert_eq!(
        (asked, downloading, cancelled, asking, ui.sent()),
        (
            vec![
                Command::DownloadCore(Afterwards::UseIt),
                Command::DownloadCore(Afterwards::KeepCurrent),
            ],
            (
                Some("Downloading the core: 12.0 MB / 24.0 MB".to_owned()),
                false
            ),
            vec![Command::CancelCoreDownload],
            Some(
                "GitHub's checksum could not be fetched, so v1.19.40 cannot be checked. \
                 Install it anyway?"
                    .to_owned()
            ),
            vec![Command::ConfirmUnverifiedCore],
        )
    );
}

#[gpui_kit::test]
fn the_mirror_and_the_proxy_save_what_is_valid_and_put_back_the_rest(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    open(&mut ui, &Settings::default(), "core");
    enter(&mut ui, "settings-core-mirror", "https://gh-proxy.org/");
    let mirrored = saved(&mut ui);
    // Neither a prefix nor a URL with {path}: the field shows the saved mirror again.
    enter(&mut ui, "settings-core-mirror", "gh-proxy.org/");
    ui.frames();
    let mirror_refused = (
        ui.sent(),
        ui.find("settings-core-mirror").value().map(str::to_owned),
    );
    enter(&mut ui, "settings-core-proxy", "127.0.0.1:7890");
    ui.frames();
    let refused = (
        ui.sent(),
        ui.find("settings-core-proxy").value().map(str::to_owned),
    );
    enter(&mut ui, "settings-core-proxy", "socks5://127.0.0.1:1080");
    let proxied = saved(&mut ui);
    // Emptied, as typing nothing over the whole text does not.
    ui.click("settings-core-mirror");
    ui.press(SELECT_ALL);
    ui.press("backspace");
    ui.press("enter");
    let cleared = saved(&mut ui);
    let download = |mirror: Option<&str>, proxy: Option<&str>| CoreDownloadSettings {
        mirror: mirror.map(|mirror| DownloadMirror::try_new(mirror).unwrap()),
        proxy: proxy.map(|proxy| DownloadProxy::try_new(proxy).unwrap()),
    };
    assert_eq!(
        (
            mirrored.core.download,
            mirror_refused,
            refused,
            proxied.core.download,
            cleared.core.download
        ),
        (
            download(Some("https://gh-proxy.org/"), None),
            (vec![], Some("https://gh-proxy.org/".to_owned())),
            (vec![], Some(String::new())),
            download(
                Some("https://gh-proxy.org/"),
                Some("socks5://127.0.0.1:1080")
            ),
            download(None, Some("socks5://127.0.0.1:1080")),
        )
    );
}

#[gpui_kit::test]
fn the_downloaded_core_shows_by_name_and_the_installed_one_takes_over_again(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::open(cx);
    let downloaded = Settings {
        core: CoreSettings {
            source: CoreSource::Managed {
                binary: Some(PathBuf::from(DOWNLOADED)),
            },
            ..CoreSettings::default()
        },
        ..Settings::default()
    };
    open(&mut ui, &downloaded, "core");
    ui.receive(cores(Some("v1.19.40")));
    ui.frames();
    let shown = (
        label(&mut ui, "settings-core-binary-downloaded"),
        ui.try_find("settings-core-check-update").is_some(),
    );
    ui.click("settings-core-use-installed");
    assert_eq!(
        (shown, saved(&mut ui).core.source),
        (
            (Some("Downloaded core v1.19.40".to_owned()), true),
            CoreSource::Managed { binary: None },
        )
    );
}

#[gpui_kit::test]
fn a_start_that_found_no_core_offers_the_latest_release(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.receive(Event::StartFailed(
        "no mihomo binary found".into(),
        Remedy::DownloadCore,
    ));
    ui.frames();
    let before = label(&mut ui, "start-failed-download");
    ui.receive(Event::LatestCore(Ok(version("v1.19.40"))));
    ui.frames();
    let offered = label(&mut ui, "start-failed-download");
    ui.sent();
    ui.click("start-failed-download");
    let asked = ui.sent();
    ui.receive(Event::StartFailed(
        "settings file is not valid".into(),
        Remedy::Settings,
    ));
    ui.frames();
    assert_eq!(
        (
            before,
            offered,
            asked,
            ui.try_find("start-failed-download").is_some()
        ),
        (
            Some("Download mihomo".to_owned()),
            Some("Download mihomo v1.19.40".to_owned()),
            vec![Command::DownloadCore(Afterwards::UseIt)],
            false,
        )
    );
}
