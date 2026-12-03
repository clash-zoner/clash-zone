//! Backup: a file of the app's settings and profiles, kept by hand or on a WebDAV server.
//!
//! Anything that replaces what the app holds (importing a file, restoring a backup) or deletes a
//! backup asks first.

use std::{path::PathBuf, rc::Rc};

use gpui_kit::{
    AnyElement, App, Context, PathPromptOptions, SharedString, Window,
    component::{
        ActiveTheme as _, Sizable as _, StyledExt as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        v_virtual_list,
    },
    div,
    prelude::*,
    px, size,
};
use rust_i18n::t;
use zone_core::{BackupSchedule, RemoteBackup, WebDavSettings};

use super::widgets::{
    Binder, Choice, Kind, Pick, Text, field_row, pick_row, save, section, titled,
};
use crate::{
    app::AppView,
    bridge::{Command, Commands, Data},
    format,
    store::Store,
};

/// Rows of the server's backups shown before the list scrolls.
const VISIBLE_BACKUPS: usize = 5;
const BACKUP_ROW: f32 = 44.;

pub struct Controls {
    url: Text,
    username: Text,
    secret: Text,
    schedule: Pick<BackupSchedule>,
}

/// The server the controls describe; none while the address is empty.
fn webdav(controls: &Controls, cx: &App) -> Option<WebDavSettings> {
    Some(controls.url.value(cx).trim().to_owned())
        .filter(|url| !url.is_empty())
        .map(|url| WebDavSettings {
            url,
            username: controls.username.value(cx).trim().to_owned(),
            password: controls.secret.value(cx),
        })
}

/// Save the server the controls describe, and look at what it holds when that is a change.
fn commit_webdav(view: &mut AppView, cx: &mut Context<AppView>) {
    let described = view
        .pages
        .settings
        .as_ref()
        .and_then(|state| webdav(&state.backup, cx));
    let changed = view.store.read(cx).settings.backup.webdav != described;
    save(view, cx, |settings| settings.backup.webdav = described);
    if changed {
        view.commands.send(Command::Refresh(Data::Backups));
    }
}

/// Ask before `command` replaces or deletes something; `command` is sent only once confirmed.
fn confirm(
    window: &mut Window,
    cx: &mut App,
    commands: Commands,
    title: SharedString,
    body: SharedString,
    command: Command,
) {
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let (commands, command) = (commands.clone(), command.clone());
        dialog
            .title(title.clone())
            .description(body.clone())
            .confirm()
            .on_ok(move |_, _, _| {
                commands.send(command.clone());
                true
            })
    });
}

impl Controls {
    pub fn new(binder: &mut Binder) -> Self {
        Self {
            url: binder.field(
                Kind::Line,
                |settings| {
                    Some(
                        settings
                            .backup
                            .webdav
                            .as_ref()
                            .map(|webdav| webdav.url.clone())
                            .unwrap_or_default(),
                    )
                },
                |view, _, cx| {
                    commit_webdav(view, cx);
                    Ok(())
                },
            ),
            username: binder.field(
                Kind::Line,
                |settings| {
                    settings
                        .backup
                        .webdav
                        .as_ref()
                        .map(|webdav| webdav.username.clone())
                },
                |view, _, cx| {
                    commit_webdav(view, cx);
                    Ok(())
                },
            ),
            secret: binder.field(
                Kind::Secret,
                |settings| {
                    settings
                        .backup
                        .webdav
                        .as_ref()
                        .map(|webdav| webdav.password.clone())
                },
                |view, _, cx| {
                    commit_webdav(view, cx);
                    Ok(())
                },
            ),
            schedule: binder.pick(
                vec![
                    Choice::named("settings.backup.schedule_off", BackupSchedule::Off),
                    Choice::named("settings.backup.schedule_daily", BackupSchedule::Daily),
                    Choice::named("settings.backup.schedule_weekly", BackupSchedule::Weekly),
                ],
                |settings| Some(settings.backup.schedule),
                |view, schedule, cx| save(view, cx, |settings| settings.backup.schedule = schedule),
            ),
        }
    }
}

/// One of the server's backups: its name and size, and what can be done with it.
fn backup_row(backup: &RemoteBackup, cx: &mut Context<AppView>) -> AnyElement {
    let name = backup.name.clone();
    let restore_id = SharedString::from(format!("settings-backup-restore-{name}"));
    let delete_id = SharedString::from(format!("settings-backup-delete-{name}"));
    let size = backup.size.map(format::bytes).unwrap_or_default();
    div()
        .id(SharedString::from(format!("settings-backup-{name}")))
        .h(px(BACKUP_ROW))
        .h_flex()
        .items_center()
        .gap_3()
        .px_5()
        .border_t_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_sm()
                .child(name.clone()),
        )
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(size),
        )
        .child(
            Button::new(restore_id.clone())
                .accessibility_id(restore_id)
                .small()
                .label(t!("settings.backup.restore"))
                .on_click({
                    let name = name.clone();
                    cx.listener(move |view, _, window, cx| {
                        confirm(
                            window,
                            cx,
                            view.commands.clone(),
                            t!("settings.backup.restore_title").into(),
                            t!("settings.backup.restore_body", name = name).into(),
                            Command::RestoreBackup(name.clone()),
                        )
                    })
                }),
        )
        .child(
            Button::new(delete_id.clone())
                .accessibility_id(delete_id)
                .small()
                .ghost()
                .label(t!("settings.backup.delete"))
                .on_click(cx.listener(move |view, _, window, cx| {
                    confirm(
                        window,
                        cx,
                        view.commands.clone(),
                        t!("settings.backup.delete_title").into(),
                        t!("settings.backup.delete_body", name = name).into(),
                        Command::DeleteBackup(name.clone()),
                    )
                })),
        )
        .into_any_element()
}

pub fn render(controls: &Controls, store: &Store, cx: &Context<AppView>) -> AnyElement {
    let remote = match store.backups.len() {
        0 => div()
            .id("settings-backups-empty")
            .px_5()
            .py_3()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(t!("settings.backup.none").to_string()),
        count => div()
            .id("settings-backups")
            .border_color(cx.theme().border)
            .h(px(BACKUP_ROW * count.min(VISIBLE_BACKUPS) as f32))
            .child(v_virtual_list(
                cx.entity(),
                "settings-backups-list",
                Rc::new(vec![size(px(1.), px(BACKUP_ROW)); count]),
                |view: &mut AppView, range, _, cx| {
                    let backups = view.store.read(cx).backups.clone();
                    backups
                        .iter()
                        .skip(range.start)
                        .take(range.len())
                        .map(|backup| backup_row(backup, cx))
                        .collect()
                },
            )),
    };
    section(
        "settings-backup",
        t!("settings.backup.title"),
        [
            field_row(
                t!("settings.backup.url"),
                t!("settings.backup.url_hint"),
                &controls.url,
                "settings-backup-url",
                cx,
            ),
            field_row(
                t!("settings.backup.username"),
                t!("settings.backup.username_hint"),
                &controls.username,
                "settings-backup-username",
                cx,
            ),
            field_row(
                t!("settings.backup.secret"),
                t!("settings.backup.secret_hint"),
                &controls.secret,
                "settings-backup-secret",
                cx,
            ),
            pick_row(
                t!("settings.backup.schedule"),
                t!("settings.backup.schedule_hint"),
                &controls.schedule,
                "settings-backup-schedule",
                cx,
            ),
            titled(
                t!("settings.backup.actions"),
                div()
                    .h_flex()
                    .gap_2()
                    .child(
                        Button::new("settings-backup-upload")
                            .accessibility_id("settings-backup-upload")
                            .primary()
                            .label(t!("settings.backup.upload"))
                            .on_click(cx.listener(|view, _, _, _| {
                                view.commands.send(Command::UploadBackup)
                            })),
                    )
                    .child(
                        Button::new("settings-backup-export")
                            .accessibility_id("settings-backup-export")
                            .label(t!("settings.backup.export"))
                            .on_click(cx.listener(|_, _, window, cx| {
                                let start = std::env::var_os("HOME")
                                    .map(PathBuf::from)
                                    .unwrap_or_else(std::env::temp_dir);
                                let chosen =
                                    cx.prompt_for_new_path(&start, Some("clash-zone-backup.zip"));
                                cx.spawn_in(window, async move |view, cx| {
                                    if let Ok(Ok(Some(path))) = chosen.await {
                                        let _ = view.update(cx, |view, _| {
                                            view.commands.send(Command::ExportBackup(path))
                                        });
                                    }
                                })
                                .detach();
                            })),
                    )
                    .child(
                        Button::new("settings-backup-import")
                            .accessibility_id("settings-backup-import")
                            .label(t!("settings.backup.import"))
                            .on_click(cx.listener(|_, _, window, cx| {
                                let chosen = cx.prompt_for_paths(PathPromptOptions {
                                    files: true,
                                    directories: false,
                                    multiple: false,
                                    prompt: None,
                                });
                                cx.spawn_in(window, async move |view, cx| {
                                    if let Ok(Ok(Some(paths))) = chosen.await
                                        && let Some(path) = paths.into_iter().next()
                                    {
                                        let _ = view.update_in(cx, |view, window, cx| {
                                            confirm(
                                                window,
                                                cx,
                                                view.commands.clone(),
                                                t!("settings.backup.import_title").into(),
                                                t!("settings.backup.import_body").into(),
                                                Command::ImportBackup(path),
                                            )
                                        });
                                    }
                                })
                                .detach();
                            })),
                    ),
                cx,
            ),
            div().border_color(cx.theme().border).child(remote),
        ],
        cx,
    )
}
