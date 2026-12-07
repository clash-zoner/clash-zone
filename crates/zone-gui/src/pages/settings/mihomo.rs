//! The core: where it comes from, its mixed port, LAN and IPv6, log level, and the actions that act
//! on the running core.
//!
//! The core's source is several controls that only mean something together (an attached core
//! needs an endpoint). They are saved as one `CoreSource` composed from what the controls hold,
//! and only once it is complete, so choosing "Attach" before typing an endpoint does not try to
//! attach to nothing; the controls hold the unfinished form meanwhile.

mod download;

use std::{num::NonZeroU16, path::PathBuf};

use gpui_kit::{
    AnyElement, App, Context, PathPromptOptions,
    base::TestSupportExt as _,
    component::{StyledExt as _, button::Button},
    div,
    prelude::*,
    px,
};
use mihomo_client::LogLevel;
use rust_i18n::t;
use zone_core::{AttachEndpoint, ConfigDelivery, CoreSource, Settings, Switch};

pub use self::download::offer as download_offer;
use super::widgets::{
    Binder, Choice, Invalid, Kind, Pick, Text, field_row, pick_row, picked, save, section, setting,
    switch_row, titled, toggled,
};
use crate::{app::AppView, bridge::Command, store::Store};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SourceKind {
    Managed,
    Attach,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EndpointKind {
    Unix,
    Http,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeliveryKind {
    Payload,
    SharedDir,
}

pub struct Controls {
    source: Pick<SourceKind>,
    binary: Text,
    endpoint: Pick<EndpointKind>,
    socket: Text,
    url: Text,
    secret: Text,
    delivery: Pick<DeliveryKind>,
    shared_dir: Text,
    port: Text,
    unlock_port: Text,
    log_level: Pick<LogLevel>,
    download: download::Controls,
}

/// The source the controls describe, or `None` while it is unfinished.
fn source(controls: &Controls, cx: &App) -> Option<CoreSource> {
    let path = |text: &Text| {
        Some(PathBuf::from(text.value(cx).trim())).filter(|path| !path.as_os_str().is_empty())
    };
    match picked(&controls.source, cx)? {
        SourceKind::Managed => Some(CoreSource::Managed {
            binary: path(&controls.binary),
        }),
        SourceKind::Attach => {
            let endpoint = match picked(&controls.endpoint, cx)? {
                EndpointKind::Unix => AttachEndpoint::Unix {
                    path: path(&controls.socket)?,
                },
                EndpointKind::Http => AttachEndpoint::Http {
                    url: Some(controls.url.value(cx).trim().to_owned())
                        .filter(|url| !url.is_empty())?,
                    secret: Some(controls.secret.value(cx)).filter(|secret| !secret.is_empty()),
                },
            };
            let delivery = match picked(&controls.delivery, cx)? {
                DeliveryKind::Payload => ConfigDelivery::Payload,
                DeliveryKind::SharedDir => ConfigDelivery::SharedDir {
                    path: path(&controls.shared_dir)?,
                },
            };
            Some(CoreSource::Attach { endpoint, delivery })
        }
    }
}

/// Save the source the controls describe if it is complete, and redraw for the form it asks for.
fn commit_source(view: &mut AppView, cx: &mut Context<AppView>) {
    let described = view
        .pages
        .settings
        .as_ref()
        .and_then(|state| source(&state.mihomo, cx));
    if let Some(described) = described {
        save(view, cx, |settings| settings.core.source = described);
    }
    cx.notify();
}

impl Controls {
    pub fn new(binder: &mut Binder) -> Self {
        Self {
            download: download::Controls::new(binder),
            source: binder.pick(
                vec![
                    Choice::named("settings.core.source_managed", SourceKind::Managed),
                    Choice::named("settings.core.source_attach", SourceKind::Attach),
                ],
                |settings| {
                    Some(match settings.core.source {
                        CoreSource::Managed { .. } => SourceKind::Managed,
                        CoreSource::Attach { .. } => SourceKind::Attach,
                    })
                },
                |view, _, cx| commit_source(view, cx),
            ),
            binary: binder.field(
                Kind::Line,
                |settings| match &settings.core.source {
                    CoreSource::Managed { binary } => Some(
                        binary
                            .as_ref()
                            .map(|binary| binary.display().to_string())
                            .unwrap_or_default(),
                    ),
                    CoreSource::Attach { .. } => None,
                },
                |view, _, cx| {
                    commit_source(view, cx);
                    Ok(())
                },
            ),
            endpoint: binder.pick(
                vec![
                    Choice::named("settings.core.endpoint_unix", EndpointKind::Unix),
                    Choice::named("settings.core.endpoint_http", EndpointKind::Http),
                ],
                |settings| match &settings.core.source {
                    CoreSource::Attach {
                        endpoint: AttachEndpoint::Unix { .. },
                        ..
                    } => Some(EndpointKind::Unix),
                    CoreSource::Attach {
                        endpoint: AttachEndpoint::Http { .. },
                        ..
                    } => Some(EndpointKind::Http),
                    CoreSource::Managed { .. } => None,
                },
                |view, _, cx| commit_source(view, cx),
            ),
            socket: binder.field(
                Kind::Line,
                |settings| match &settings.core.source {
                    CoreSource::Attach {
                        endpoint: AttachEndpoint::Unix { path },
                        ..
                    } => Some(path.display().to_string()),
                    CoreSource::Attach { .. } | CoreSource::Managed { .. } => None,
                },
                |view, _, cx| {
                    commit_source(view, cx);
                    Ok(())
                },
            ),
            url: binder.field(
                Kind::Line,
                |settings| match &settings.core.source {
                    CoreSource::Attach {
                        endpoint: AttachEndpoint::Http { url, .. },
                        ..
                    } => Some(url.clone()),
                    CoreSource::Attach { .. } | CoreSource::Managed { .. } => None,
                },
                |view, _, cx| {
                    commit_source(view, cx);
                    Ok(())
                },
            ),
            secret: binder.field(
                Kind::Secret,
                |settings| match &settings.core.source {
                    CoreSource::Attach {
                        endpoint: AttachEndpoint::Http { secret, .. },
                        ..
                    } => Some(secret.clone().unwrap_or_default()),
                    CoreSource::Attach { .. } | CoreSource::Managed { .. } => None,
                },
                |view, _, cx| {
                    commit_source(view, cx);
                    Ok(())
                },
            ),
            delivery: binder.pick(
                vec![
                    Choice::named("settings.core.delivery_payload", DeliveryKind::Payload),
                    Choice::named("settings.core.delivery_shared_dir", DeliveryKind::SharedDir),
                ],
                |settings| match &settings.core.source {
                    CoreSource::Attach {
                        delivery: ConfigDelivery::Payload,
                        ..
                    } => Some(DeliveryKind::Payload),
                    CoreSource::Attach {
                        delivery: ConfigDelivery::SharedDir { .. },
                        ..
                    } => Some(DeliveryKind::SharedDir),
                    CoreSource::Managed { .. } => None,
                },
                |view, _, cx| commit_source(view, cx),
            ),
            shared_dir: binder.field(
                Kind::Line,
                |settings| match &settings.core.source {
                    CoreSource::Attach {
                        delivery: ConfigDelivery::SharedDir { path },
                        ..
                    } => Some(path.display().to_string()),
                    CoreSource::Attach { .. } | CoreSource::Managed { .. } => None,
                },
                |view, _, cx| {
                    commit_source(view, cx);
                    Ok(())
                },
            ),
            port: binder.field(
                Kind::Line,
                |settings| Some(settings.core.mixed_port.to_string()),
                |view, text, cx| {
                    text.trim()
                        .parse::<NonZeroU16>()
                        .map(|port| {
                            save(view, cx, |settings| settings.core.mixed_port = port.get())
                        })
                        .map_err(|_| Invalid)
                },
            ),
            // The core refuses to start while another program holds this port, so it must be
            // changeable here, where the settings can still be saved after a failed start.
            unlock_port: binder.field(
                Kind::Line,
                |settings| Some(settings.core.unlock_port.to_string()),
                |view, text, cx| {
                    text.trim()
                        .parse::<NonZeroU16>()
                        .map(|port| {
                            save(view, cx, |settings| settings.core.unlock_port = port.get())
                        })
                        .map_err(|_| Invalid)
                },
            ),
            log_level: binder.pick(
                vec![
                    Choice::named("settings.core.log_debug", LogLevel::Debug),
                    Choice::named("settings.core.log_info", LogLevel::Info),
                    Choice::named("settings.core.log_warning", LogLevel::Warning),
                    Choice::named("settings.core.log_error", LogLevel::Error),
                    Choice::named("settings.core.log_silent", LogLevel::Silent),
                ],
                |settings| Some(settings.core.log_level),
                |view, level, cx| save(view, cx, |settings| settings.core.log_level = level),
            ),
        }
    }
}

pub fn render(
    controls: &Controls,
    settings: &Settings,
    store: &Store,
    cx: &Context<AppView>,
) -> AnyElement {
    let source_rows = match picked(&controls.source, cx).unwrap_or(SourceKind::Managed) {
        // The binary to run, typed or picked in the system's file dialog; the app's own download
        // is shown by name, not by its path in the app's home. Then the download's rows.
        SourceKind::Managed => [setting(
            t!("settings.core.binary"),
            t!("settings.core.binary_hint"),
            div()
                .h_flex()
                .gap_2()
                .child(
                    div()
                        .w(px(260.))
                        .child(match download::downloaded_binary(settings, store) {
                            Some(name) => div()
                                .id("settings-core-binary-downloaded")
                                .test_support()
                                .accessibility_id("settings-core-binary-downloaded")
                                .aria_label(name.clone())
                                .text_sm()
                                .child(name)
                                .into_any_element(),
                            None => controls
                                .binary
                                .render("settings-core-binary", t!("settings.core.binary")),
                        }),
                )
                .child(
                    Button::new("settings-core-browse")
                        .accessibility_id("settings-core-browse")
                        .label(t!("settings.core.browse"))
                        .on_click(cx.listener(|_, _, window, cx| {
                            let chosen = cx.prompt_for_paths(PathPromptOptions {
                                files: true,
                                directories: false,
                                multiple: false,
                                prompt: None,
                            });
                            cx.spawn_in(window, async move |view, cx| {
                                if let Ok(Ok(Some(paths))) = chosen.await {
                                    let _ = view.update_in(cx, |view, window, cx| {
                                        let binary = view
                                            .pages
                                            .settings
                                            .as_ref()
                                            .map(|state| state.mihomo.binary.clone());
                                        if let (Some(binary), Some(path)) = (binary, paths.first())
                                        {
                                            binary.set(path.display().to_string(), window, cx);
                                            commit_source(view, cx);
                                        }
                                    });
                                }
                            })
                            .detach();
                        })),
                ),
            cx,
        )]
        .into_iter()
        .chain(download::rows(&controls.download, settings, store, cx))
        .collect::<Vec<_>>(),
        SourceKind::Attach => {
            let endpoint = picked(&controls.endpoint, cx).unwrap_or(EndpointKind::Unix);
            let delivery = picked(&controls.delivery, cx).unwrap_or(DeliveryKind::Payload);
            let endpoint_rows = match endpoint {
                EndpointKind::Unix => vec![field_row(
                    t!("settings.core.socket"),
                    t!("settings.core.socket_hint"),
                    &controls.socket,
                    "settings-core-socket",
                    cx,
                )],
                EndpointKind::Http => vec![
                    field_row(
                        t!("settings.core.url"),
                        t!("settings.core.url_hint"),
                        &controls.url,
                        "settings-core-url",
                        cx,
                    ),
                    field_row(
                        t!("settings.core.secret"),
                        t!("settings.core.secret_hint"),
                        &controls.secret,
                        "settings-core-secret",
                        cx,
                    ),
                ],
            };
            let delivery_rows = match delivery {
                DeliveryKind::Payload => vec![],
                DeliveryKind::SharedDir => vec![field_row(
                    t!("settings.core.shared_dir"),
                    t!("settings.core.shared_dir_hint"),
                    &controls.shared_dir,
                    "settings-core-shared-dir",
                    cx,
                )],
            };
            [pick_row(
                t!("settings.core.endpoint"),
                t!("settings.core.endpoint_hint"),
                &controls.endpoint,
                "settings-core-endpoint",
                cx,
            )]
            .into_iter()
            .chain(endpoint_rows)
            .chain([pick_row(
                t!("settings.core.delivery"),
                t!("settings.core.delivery_hint"),
                &controls.delivery,
                "settings-core-delivery",
                cx,
            )])
            .chain(delivery_rows)
            .collect()
        }
    };
    let core = &settings.core;
    let rows = [pick_row(
        t!("settings.core.source"),
        t!("settings.core.source_hint"),
        &controls.source,
        "settings-core-source",
        cx,
    )]
    .into_iter()
    .chain(source_rows)
    .chain([
        field_row(
            t!("settings.core.port"),
            t!("settings.core.port_hint"),
            &controls.port,
            "settings-core-port",
            cx,
        ),
        field_row(
            t!("settings.core.unlock_port"),
            t!("settings.core.unlock_port_hint"),
            &controls.unlock_port,
            "settings-core-unlock-port",
            cx,
        ),
        switch_row(
            t!("settings.core.allow_lan"),
            t!("settings.core.allow_lan_hint"),
            "settings-core-allow-lan",
            toggled(core.allow_lan),
            |settings, switch| settings.core.allow_lan = switch == Switch::On,
            cx,
        ),
        switch_row(
            t!("settings.core.ipv6"),
            t!("settings.core.ipv6_hint"),
            "settings-core-ipv6",
            toggled(core.ipv6),
            |settings, switch| settings.core.ipv6 = switch == Switch::On,
            cx,
        ),
        pick_row(
            t!("settings.core.log_level"),
            t!("settings.core.log_level_hint"),
            &controls.log_level,
            "settings-core-log-level",
            cx,
        ),
        titled(
            t!("settings.core.actions"),
            div()
                .h_flex()
                .gap_2()
                .child(
                    Button::new("settings-restart-core")
                        .accessibility_id("settings-restart-core")
                        .label(t!("settings.core.restart"))
                        .on_click(
                            cx.listener(|view, _, _, _| view.commands.send(Command::RestartCore)),
                        ),
                )
                .child(
                    Button::new("settings-flush-dns")
                        .accessibility_id("settings-flush-dns")
                        .label(t!("settings.core.flush_dns"))
                        .on_click(
                            cx.listener(|view, _, _, _| view.commands.send(Command::FlushDns)),
                        ),
                )
                .child(
                    Button::new("settings-flush-fakeip")
                        .accessibility_id("settings-flush-fakeip")
                        .label(t!("settings.core.flush_fakeip"))
                        .on_click(
                            cx.listener(|view, _, _, _| view.commands.send(Command::FlushFakeIp)),
                        ),
                ),
            cx,
        ),
    ]);
    section("settings-core", rows, cx)
}
