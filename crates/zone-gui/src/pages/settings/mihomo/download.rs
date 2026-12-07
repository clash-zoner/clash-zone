//! A managed core's download, on the Core settings: which core runs, the actions that download the
//! latest release, update the downloaded copy or go back to the installed core, how far a download
//! has come, and the mirror and proxy it goes through. An attached core is never downloaded, and
//! shows none of it.
//!
//! The screen shown when the core did not start offers the same download ([`offer`]).

use gpui_kit::{
    AnyElement, Context, IntoElement, SharedString,
    base::TestSupportExt as _,
    component::{
        ActiveTheme as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        progress::Progress,
    },
    div,
    prelude::*,
    px,
};
use rust_i18n::t;
use zone_core::{CoreSource, Cores, DownloadMirror, DownloadProxy, Settings};

use super::super::widgets::{Binder, Invalid, Kind, Text, field_row, save, setting};
use crate::{
    app::AppView,
    bridge::{Afterwards, Command, DownloadState},
    format,
    store::Store,
};

pub struct Controls {
    mirror: Text,
    proxy: Text,
}

impl Controls {
    pub fn new(binder: &mut Binder) -> Self {
        Self {
            mirror: binder.field(
                Kind::Line,
                |settings| {
                    Some(
                        settings
                            .core
                            .download
                            .mirror
                            .as_ref()
                            .map_or_else(String::new, |mirror| mirror.as_ref().to_owned()),
                    )
                },
                |view, text, cx| match text.trim() {
                    "" => {
                        save(view, cx, |settings| settings.core.download.mirror = None);
                        Ok(())
                    }
                    text => DownloadMirror::try_new(text)
                        .map(|mirror| {
                            save(view, cx, |settings| {
                                settings.core.download.mirror = Some(mirror)
                            })
                        })
                        .map_err(|_| Invalid),
                },
            ),
            proxy: binder.field(
                Kind::Line,
                |settings| {
                    Some(
                        settings
                            .core
                            .download
                            .proxy
                            .as_ref()
                            .map_or_else(String::new, |proxy| proxy.as_ref().to_owned()),
                    )
                },
                |view, text, cx| match text.trim() {
                    "" => {
                        save(view, cx, |settings| settings.core.download.proxy = None);
                        Ok(())
                    }
                    text => DownloadProxy::try_new(text)
                        .map(|proxy| {
                            save(view, cx, |settings| {
                                settings.core.download.proxy = Some(proxy)
                            })
                        })
                        .map_err(|_| Invalid),
                },
            ),
        }
    }
}

/// Which core the settings run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InUse {
    /// The one found without a path in the settings.
    Installed,
    /// The app's own download.
    Downloaded,
    /// The file the user set as the binary; also any path while the cores are not reported yet.
    Chosen,
}

fn in_use(settings: &Settings, cores: Option<&Cores>) -> InUse {
    match (&settings.core.source, cores) {
        (CoreSource::Managed { binary: None } | CoreSource::Attach { .. }, _) => InUse::Installed,
        (
            CoreSource::Managed {
                binary: Some(binary),
            },
            Some(cores),
        ) if *binary == cores.download_path => InUse::Downloaded,
        (CoreSource::Managed { binary: Some(_) }, Some(_) | None) => InUse::Chosen,
    }
}

/// What the binary row shows in place of the path when it is the app's own download, such as
/// `Downloaded core v1.19.40`.
pub fn downloaded_binary(settings: &Settings, store: &Store) -> Option<String> {
    let cores = store.cores.as_ref()?;
    match in_use(settings, Some(cores)) {
        InUse::Downloaded => Some(
            t!(
                "settings.core.downloaded_core",
                version = version_text(cores.downloaded.as_ref())
            )
            .to_string(),
        ),
        InUse::Installed | InUse::Chosen => None,
    }
}

/// `v1.19.34`, or that the version is not known.
fn version_text(version: Option<&zone_core::CoreVersion>) -> String {
    version.map_or_else(
        || t!("settings.core.version_unknown").to_string(),
        ToString::to_string,
    )
}

/// The rows of a managed core's download, under its binary.
pub fn rows(
    controls: &Controls,
    settings: &Settings,
    store: &Store,
    cx: &Context<AppView>,
) -> Vec<gpui_kit::Div> {
    let cores = store.cores.as_ref();
    let used = in_use(settings, cores);
    let running = match (used, cores) {
        (
            InUse::Installed,
            Some(Cores {
                installed: None, ..
            }),
        ) => t!("settings.core.no_core").to_string(),
        (InUse::Installed, _) => t!(
            "settings.core.installed_core",
            version = version_text(cores.and_then(|cores| cores.installed.as_ref()))
        )
        .to_string(),
        (InUse::Downloaded, _) => t!(
            "settings.core.downloaded_core",
            version = version_text(cores.and_then(|cores| cores.downloaded.as_ref()))
        )
        .to_string(),
        (InUse::Chosen, _) => t!("settings.core.chosen_core").to_string(),
    };
    let hint = match &store.latest_core {
        Some(Ok(latest)) => format!(
            "{running} · {}",
            t!("settings.core.latest", version = latest.to_string())
        ),
        Some(Err(_)) | None => running,
    };
    let busy = busy(&store.core_download);
    let primary = match used {
        InUse::Downloaded => (
            "settings-core-check-update",
            t!("settings.core.check_update"),
        ),
        InUse::Installed | InUse::Chosen => {
            ("settings-core-download", t!("settings.core.download"))
        }
    };
    let has_copy = cores.is_some_and(|cores| cores.downloaded.is_some());
    let actions = (!busy).then(|| {
        div()
            .h_flex()
            .flex_wrap()
            .gap_2()
            .child(
                Button::new(primary.0)
                    .accessibility_id(primary.0)
                    .primary()
                    .label(primary.1)
                    .on_click(cx.listener(|view, _, _, _| {
                        view.commands.send(Command::DownloadCore(Afterwards::UseIt))
                    })),
            )
            .children(match (used, has_copy) {
                (InUse::Installed | InUse::Chosen, true) => Some(
                    Button::new("settings-core-update-copy")
                        .accessibility_id("settings-core-update-copy")
                        .label(t!("settings.core.update_copy"))
                        .on_click(cx.listener(|view, _, _, _| {
                            view.commands
                                .send(Command::DownloadCore(Afterwards::KeepCurrent))
                        })),
                ),
                (InUse::Installed | InUse::Chosen, false) | (InUse::Downloaded, _) => None,
            })
            .children(match used {
                InUse::Downloaded | InUse::Chosen => Some(
                    Button::new("settings-core-use-installed")
                        .accessibility_id("settings-core-use-installed")
                        .label(t!("settings.core.use_installed"))
                        .on_click(cx.listener(|view, _, _, cx| {
                            save(view, cx, |settings| {
                                settings.core.source = CoreSource::Managed { binary: None }
                            })
                        })),
                ),
                InUse::Installed => None,
            })
    });
    let note = match (used, cores) {
        (
            InUse::Downloaded,
            Some(Cores {
                tun_wrapper: true, ..
            }),
        ) => Some(setting(
            t!("settings.core.tun_title"),
            t!("settings.core.tun_note"),
            div(),
            cx,
        )),
        (InUse::Downloaded, Some(_) | None) | (InUse::Installed | InUse::Chosen, _) => None,
    };
    [setting(
        t!("settings.core.in_use"),
        hint,
        div()
            .v_flex()
            .items_end()
            .gap_2()
            .children(actions)
            .children(status(&store.core_download, cx)),
        cx,
    )]
    .into_iter()
    .chain(note)
    .chain([
        field_row(
            t!("settings.core.mirror"),
            t!("settings.core.mirror_hint"),
            &controls.mirror,
            "settings-core-mirror",
            cx,
        ),
        field_row(
            t!("settings.core.proxy"),
            t!("settings.core.proxy_hint"),
            &controls.proxy,
            "settings-core-proxy",
            cx,
        ),
    ])
    .collect()
}

/// Whether a download runs, or waits for the user.
fn busy(state: &DownloadState) -> bool {
    match state {
        DownloadState::Checking
        | DownloadState::Downloading { .. }
        | DownloadState::Verifying
        | DownloadState::NeedsConfirmation { .. } => true,
        DownloadState::Idle
        | DownloadState::Installed { .. }
        | DownloadState::UpToDate { .. }
        | DownloadState::Failed(_) => false,
    }
}

/// Where a download is, a bar of how far it has come, and what can be done about it: cancel it
/// while it runs, install one that waits for the user. `None` when none ran.
fn status(state: &DownloadState, cx: &Context<AppView>) -> Option<gpui_kit::Div> {
    let text: SharedString = match state {
        DownloadState::Idle => return None,
        DownloadState::Checking => t!("settings.core.checking"),
        DownloadState::Downloading { received, total } => t!(
            "settings.core.downloading",
            progress = match total {
                Some(total) => format!("{} / {}", format::bytes(*received), format::bytes(*total)),
                None => format::bytes(*received),
            }
        ),
        DownloadState::Verifying => t!("settings.core.verifying"),
        DownloadState::NeedsConfirmation { version } => {
            t!("settings.core.unverified", version = version.to_string())
        }
        DownloadState::Installed { version } => {
            t!("settings.core.installed", version = version.to_string())
        }
        DownloadState::UpToDate { version } => {
            t!("settings.core.up_to_date", version = version.to_string())
        }
        DownloadState::Failed(reason) => t!("settings.core.download_failed", reason = reason),
    }
    .into();
    let bar = match state {
        DownloadState::Downloading {
            received,
            total: Some(total @ 1..),
        } => Some(
            Progress::new("core-download-progress").value(*received as f32 * 100. / *total as f32),
        ),
        DownloadState::Checking | DownloadState::Downloading { .. } | DownloadState::Verifying => {
            Some(Progress::new("core-download-progress").loading(true))
        }
        DownloadState::Idle
        | DownloadState::NeedsConfirmation { .. }
        | DownloadState::Installed { .. }
        | DownloadState::UpToDate { .. }
        | DownloadState::Failed(_) => None,
    };
    let confirm = match state {
        DownloadState::NeedsConfirmation { .. } => Some(
            Button::new("core-download-install")
                .accessibility_id("core-download-install")
                .primary()
                .label(t!("settings.core.install_anyway"))
                .on_click(
                    cx.listener(|view, _, _, _| view.commands.send(Command::ConfirmUnverifiedCore)),
                ),
        ),
        DownloadState::Idle
        | DownloadState::Checking
        | DownloadState::Downloading { .. }
        | DownloadState::Verifying
        | DownloadState::Installed { .. }
        | DownloadState::UpToDate { .. }
        | DownloadState::Failed(_) => None,
    };
    let cancel = busy(state).then(|| {
        Button::new("core-download-cancel")
            .accessibility_id("core-download-cancel")
            .label(t!("settings.core.cancel"))
            .on_click(cx.listener(|view, _, _, _| view.commands.send(Command::CancelCoreDownload)))
    });
    let color = match state {
        DownloadState::Failed(_) => cx.theme().danger,
        DownloadState::Idle
        | DownloadState::Checking
        | DownloadState::Downloading { .. }
        | DownloadState::Verifying
        | DownloadState::NeedsConfirmation { .. }
        | DownloadState::Installed { .. }
        | DownloadState::UpToDate { .. } => cx.theme().muted_foreground,
    };
    Some(
        div()
            .v_flex()
            .w(px(320.))
            .gap_2()
            .child(
                div()
                    .id("core-download-state")
                    .test_support()
                    .accessibility_id("core-download-state")
                    .aria_label(text.clone())
                    .text_xs()
                    .text_color(color)
                    .child(text),
            )
            .children(bar)
            .children(match (&confirm, &cancel) {
                (None, None) => None,
                (Some(_), _) | (None, Some(_)) => Some(
                    div()
                        .h_flex()
                        .justify_end()
                        .gap_2()
                        .children(confirm)
                        .children(cancel),
                ),
            }),
    )
}

/// The download the screen shown when the core did not start offers: the latest release, when
/// it is known, and how far a download of it has come.
pub fn offer(store: &Store, cx: &Context<AppView>) -> AnyElement {
    let label = match &store.latest_core {
        Some(Ok(latest)) => t!("start_failed.download", version = latest.to_string()),
        Some(Err(_)) | None => t!("start_failed.download_any"),
    };
    div()
        .v_flex()
        .gap_3()
        .children((!busy(&store.core_download)).then(|| {
            Button::new("start-failed-download")
                .accessibility_id("start-failed-download")
                .primary()
                .label(label)
                .on_click(cx.listener(|view, _, _, _| {
                    view.commands.send(Command::DownloadCore(Afterwards::UseIt))
                }))
        }))
        .children(status(&store.core_download, cx))
        .into_any_element()
}
