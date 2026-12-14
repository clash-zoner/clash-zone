use std::{net::SocketAddr, path::PathBuf, time::Duration};

use gpui_kit::{
    AppContext as _, Pixels, Point, TestAppContext, point, px, size, test::TestWindowExt as _,
};
use mihomo_client::LogLevel;
use zone_core::{
    AttachEndpoint, BackupSchedule, BackupSettings, ConfigDelivery, ControllerSettings,
    CoreSettings, CoreSource, CoreState, HotkeySettings, Palette, ProfileSettings, RemoteBackup,
    Settings, Switch, SystemProxySettings, ThemeMode, TunSettings, TunStack, UiSettings,
    WebDavSettings,
};

use super::{SELECT_ALL, Ui, save};
use crate::bridge::{Command, Data, Event, Remedy};

/// Make the window tall enough to show all of the page, and active: a field that loses focus
/// only reports it, and so only commits, in an active window.
fn prepare(ui: &mut Ui) {
    ui.cx
        .simulate_window_resize(ui.window, size(px(1100.), px(6000.)));
    ui.act(|window, _| window.activate_window());
}

/// Open `subpage` of the settings page through the sidebar's settings menu, with `settings` as the
/// worker reported them, after the core's state as the worker does, and forget what opening it
/// asked for.
pub(super) fn open(ui: &mut Ui, settings: &Settings, subpage: &str) {
    prepare(ui);
    ui.receive(Event::Core(CoreState::Stopped));
    ui.receive(Event::Settings(Box::new(settings.clone())));
    ui.click("nav-settings");
    show(ui, subpage);
    ui.sent();
}

/// Show another subpage of the open settings page, from the settings menu.
fn show(ui: &mut Ui, subpage: &str) {
    ui.click(&format!("nav-settings-{subpage}"));
    ui.frames();
}

/// A save the page sent, given back to it as the worker does once it has applied it.
fn applied(ui: &mut Ui, save: Command) -> Settings {
    match save {
        Command::SaveSettings(change) => {
            ui.receive(Event::Settings(Box::new(change.next.clone())));
            ui.receive(Event::SaveAnswered);
            ui.frames();
            change.next
        }
        other => panic!("expected a SaveSettings, got {other:?}"),
    }
}

/// The one command the page sent, which must be a save.
pub(super) fn saved(ui: &mut Ui) -> Settings {
    match <[Command; 1]>::try_from(ui.sent()) {
        Ok([save]) => applied(ui, save),
        Err(sent) => panic!("expected one SaveSettings, got {sent:?}"),
    }
}

/// Open `select`, move its cursor with `keys` and confirm what it rests on: the rows of a select
/// are not observed, so the keyboard stands in for a click on one.
pub(super) fn choose(ui: &mut Ui, select: &str, keys: &[&str]) {
    ui.click(select);
    keys.iter().for_each(|key| ui.press(key));
    ui.press("enter");
}

/// Replace a field's text and commit it with Enter.
pub(super) fn enter(ui: &mut Ui, field: &str, text: &str) {
    ui.retype(field, text);
    ui.press("enter");
}

/// Edit a several-line field and leave it by clicking `to`, which commits it: Enter and Tab are
/// text in such a field.
fn leave(ui: &mut Ui, field: &str, text: &str, to: &str) {
    ui.retype(field, text);
    ui.click(to);
}

/// The middle of the hue slider's thumb in the open custom color panel, whose sliders are, top to
/// bottom, hue, saturation and lightness.
fn hue_thumb(ui: &mut Ui) -> Point<Pixels> {
    ui.cx
        .update_window(ui.window, |_, window, cx| {
            window.render_frame(cx);
            window.find_all(("slider-thumb", 0_u32))[0]
                .bounds()
                .center()
        })
        .expect("the window closed")
}

/// A save of the WebDAV server, which the page follows by looking at what the server holds.
fn saved_server(ui: &mut Ui) -> Settings {
    match <[Command; 2]>::try_from(ui.sent()) {
        Ok([save, Command::Refresh(Data::Backups)]) => applied(ui, save),
        other => panic!("expected a save and a refresh of the backups, got {other:?}"),
    }
}

#[gpui_kit::test]
fn opening_asks_for_the_backups_the_login_entry_and_the_cores(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.sent();
    ui.click("nav-settings");
    ui.click("nav-settings-core");
    let mut sent = ui.sent();
    sent.sort_by_key(|command| format!("{command:?}"));
    assert_eq!(
        sent,
        vec![
            Command::Refresh(Data::Autostart),
            Command::Refresh(Data::Backups),
            Command::Refresh(Data::CoreRelease),
            Command::Watch(crate::bridge::Feed::Memory, Switch::Off),
        ]
    );
}

#[gpui_kit::test]
fn the_controls_show_the_settings_the_worker_reported(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    let settings = Settings {
        core: CoreSettings {
            mixed_port: 7899,
            unlock_port: 17889,
            ..CoreSettings::default()
        },
        profiles: ProfileSettings {
            user_agent: "clash-verge".into(),
            ..ProfileSettings::default()
        },
        ..Settings::default()
    };
    open(&mut ui, &settings, "core");
    let ports = ["settings-core-port", "settings-core-unlock-port"]
        .map(|id| ui.find(id).value().map(str::to_owned));
    show(&mut ui, "data");
    let user_agent = ui.find("settings-user-agent").value().map(str::to_owned);
    assert_eq!(
        (ports, user_agent),
        (
            [Some("7899".to_owned()), Some("17889".to_owned())],
            Some("clash-verge".to_owned())
        )
    );
}

#[gpui_kit::test]
fn the_core_controls_save_the_settings(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    open(&mut ui, &Settings::default(), "core");
    enter(&mut ui, "settings-core-port", "8080");
    let port = saved(&mut ui);
    enter(&mut ui, "settings-core-unlock-port", "8079");
    let unlock_port = saved(&mut ui);
    ui.click("settings-core-allow-lan");
    let lan = saved(&mut ui);
    ui.click("settings-core-ipv6");
    let ipv6 = saved(&mut ui);
    choose(&mut ui, "settings-core-log-level", &["down", "down"]);
    let level = saved(&mut ui);
    let expected = |unlock_port: u16, allow_lan: bool, ipv6: bool, log_level: LogLevel| Settings {
        core: CoreSettings {
            mixed_port: 8080,
            unlock_port,
            allow_lan,
            ipv6,
            log_level,
            ..CoreSettings::default()
        },
        ..Settings::default()
    };
    let default_unlock = CoreSettings::default().unlock_port;
    assert_eq!(
        [port, unlock_port, lan, ipv6, level],
        [
            expected(default_unlock, false, false, LogLevel::Info),
            expected(8079, false, false, LogLevel::Info),
            expected(8079, true, false, LogLevel::Info),
            expected(8079, true, true, LogLevel::Info),
            expected(8079, true, true, LogLevel::Error),
        ]
    );
}

#[gpui_kit::test]
fn a_change_made_before_the_worker_answers_the_last_keeps_it(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    open(&mut ui, &Settings::default(), "core");
    ui.click("settings-core-allow-lan");
    ui.click("settings-core-ipv6");
    let settings = |allow_lan: bool, ipv6: bool| Settings {
        core: CoreSettings {
            allow_lan,
            ipv6,
            ..CoreSettings::default()
        },
        ..Settings::default()
    };
    assert_eq!(
        ui.sent(),
        vec![
            save(settings(false, false), settings(true, false)),
            save(settings(true, false), settings(true, true)),
        ]
    );
}

#[gpui_kit::test]
fn a_switch_shows_what_was_sent_so_a_second_click_turns_it_back(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    open(&mut ui, &Settings::default(), "core");
    ui.click("settings-core-allow-lan");
    ui.frames();
    let shown = ui.find("settings-core-allow-lan").checked();
    ui.click("settings-core-allow-lan");
    let settings = |allow_lan: bool| Settings {
        core: CoreSettings {
            allow_lan,
            ..CoreSettings::default()
        },
        ..Settings::default()
    };
    assert_eq!(
        (shown, ui.sent()),
        (
            Some(true),
            vec![
                save(settings(false), settings(true)),
                save(settings(true), settings(false))
            ]
        )
    );
}

#[gpui_kit::test]
fn changes_build_on_what_the_worker_put_back_once_it_answered_them_all(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    open(&mut ui, &Settings::default(), "core");
    let settings = |allow_lan: bool, ipv6: bool, log_level: LogLevel| Settings {
        core: CoreSettings {
            allow_lan,
            ipv6,
            log_level,
            ..CoreSettings::default()
        },
        ..Settings::default()
    };
    // The worker refuses each change and puts the old settings back.
    let refused = |ui: &mut Ui| {
        ui.receive(Event::Settings(Box::default()));
        ui.receive(Event::SaveAnswered);
        ui.frames();
    };
    ui.click("settings-core-allow-lan");
    ui.click("settings-core-ipv6");
    let two = ui.sent();
    refused(&mut ui);
    // One save is still unanswered, so a change still builds on it.
    choose(&mut ui, "settings-core-log-level", &["down", "down"]);
    let third = ui.sent();
    refused(&mut ui);
    refused(&mut ui);
    // All answered: the next change builds on what the worker put back.
    ui.click("settings-core-ipv6");
    assert_eq!(
        (two, third, ui.sent()),
        (
            vec![
                save(
                    settings(false, false, LogLevel::Info),
                    settings(true, false, LogLevel::Info)
                ),
                save(
                    settings(true, false, LogLevel::Info),
                    settings(true, true, LogLevel::Info)
                ),
            ],
            vec![save(
                settings(true, true, LogLevel::Info),
                settings(true, true, LogLevel::Error)
            )],
            vec![save(
                settings(false, false, LogLevel::Info),
                settings(false, true, LogLevel::Info)
            )],
        )
    );
}

#[gpui_kit::test]
fn an_invalid_port_is_put_back_and_nothing_is_saved(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    open(&mut ui, &Settings::default(), "core");
    enter(&mut ui, "settings-core-port", "http");
    let sent = ui.sent();
    assert_eq!(
        (
            sent,
            ui.find("settings-core-port").value().map(str::to_owned)
        ),
        (vec![], Some("7890".to_owned()))
    );
}

/// What the page sent and what the port field shows after the worker refused a port typed into it
/// and put the old settings back, then after the field lost the focus.
#[gpui_kit::test]
fn a_port_the_worker_refused_goes_back_while_the_field_has_the_focus(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    open(&mut ui, &Settings::default(), "core");
    enter(&mut ui, "settings-core-port", "8080");
    let sent = ui.sent();
    ui.receive(Event::Settings(Box::default()));
    ui.receive(Event::SaveAnswered);
    ui.frames();
    let shown = ui.find("settings-core-port").value().map(str::to_owned);
    ui.click("settings-core-unlock-port");
    let after_blur = ui.sent();
    let port = |mixed_port: u16| Settings {
        core: CoreSettings {
            mixed_port,
            ..CoreSettings::default()
        },
        ..Settings::default()
    };
    assert_eq!(
        (sent, shown, after_blur),
        (
            vec![save(port(7890), port(8080))],
            Some("7890".to_owned()),
            vec![]
        )
    );
}

/// What the port field shows when the worker reports another setting while the user types a port
/// after a refused one was put back.
#[gpui_kit::test]
fn typing_after_a_refused_port_is_not_overwritten(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    open(&mut ui, &Settings::default(), "core");
    enter(&mut ui, "settings-core-port", "8080");
    ui.receive(Event::Settings(Box::default()));
    ui.receive(Event::SaveAnswered);
    ui.frames();
    ui.press(SELECT_ALL);
    ui.input("90");
    ui.receive(Event::Settings(Box::new(Settings {
        core: CoreSettings {
            mixed_port: 7899,
            ..CoreSettings::default()
        },
        ..Settings::default()
    })));
    ui.frames();
    assert_eq!(
        ui.find("settings-core-port").value().map(str::to_owned),
        Some("90".to_owned())
    );
}

#[gpui_kit::test]
fn the_managed_binary_is_typed_or_picked(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    open(&mut ui, &Settings::default(), "core");
    enter(&mut ui, "settings-core-binary", "/opt/mihomo/mihomo");
    let typed = saved(&mut ui);
    ui.click("settings-core-browse");
    ui.cx
        .simulate_path_prompt_response(|_| Some(vec![PathBuf::from("/usr/bin/mihomo")]));
    ui.settle();
    let picked = saved(&mut ui);
    let managed = |binary: &str| Settings {
        core: CoreSettings {
            source: CoreSource::Managed {
                binary: Some(PathBuf::from(binary)),
            },
            ..CoreSettings::default()
        },
        ..Settings::default()
    };
    assert_eq!(
        [typed, picked],
        [managed("/opt/mihomo/mihomo"), managed("/usr/bin/mihomo")]
    );
}

#[gpui_kit::test]
fn an_attached_core_is_saved_once_its_endpoint_is_complete(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    open(&mut ui, &Settings::default(), "core");
    choose(&mut ui, "settings-core-source", &["down"]);
    let unfinished = ui.sent();
    enter(&mut ui, "settings-core-socket", "/run/mihomo/mihomo.sock");
    let socket = saved(&mut ui);
    choose(&mut ui, "settings-core-delivery", &["down"]);
    let still_unfinished = ui.sent();
    enter(&mut ui, "settings-core-shared-dir", "/var/lib/mihomo");
    let shared = saved(&mut ui);
    let attached = |delivery: ConfigDelivery| Settings {
        core: CoreSettings {
            source: CoreSource::Attach {
                endpoint: AttachEndpoint::Unix {
                    path: PathBuf::from("/run/mihomo/mihomo.sock"),
                },
                delivery,
            },
            ..CoreSettings::default()
        },
        ..Settings::default()
    };
    assert_eq!(
        (unfinished, socket, still_unfinished, shared),
        (
            vec![],
            attached(ConfigDelivery::Payload),
            vec![],
            attached(ConfigDelivery::SharedDir {
                path: PathBuf::from("/var/lib/mihomo")
            }),
        )
    );
}

#[gpui_kit::test]
fn the_tun_and_controller_controls_save_the_settings(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    open(&mut ui, &Settings::default(), "core");
    ui.click("settings-tun-enable");
    let enabled = saved(&mut ui);
    choose(&mut ui, "settings-tun-stack", &["up"]);
    let stack = saved(&mut ui);
    leave(
        &mut ui,
        "settings-tun-dns-hijack",
        "any:53\n\n tcp://1.1.1.1:53 ",
        "settings-tun-tcp",
    );
    let hijack = saved(&mut ui);
    enter(&mut ui, "settings-tun-tcp", "127.0.0.1:9090");
    let tcp = saved(&mut ui);
    let tun = TunSettings {
        enable: true,
        stack: TunStack::Gvisor,
        dns_hijack: vec!["any:53".into(), "tcp://1.1.1.1:53".into()],
        ..TunSettings::default()
    };
    let expected = |tun: TunSettings, tcp: Option<SocketAddr>| Settings {
        core: CoreSettings {
            tun,
            controller: ControllerSettings { tcp, secret: None },
            ..CoreSettings::default()
        },
        ..Settings::default()
    };
    assert_eq!(
        [enabled, stack, hijack, tcp],
        [
            expected(
                TunSettings {
                    enable: true,
                    ..TunSettings::default()
                },
                None
            ),
            expected(
                TunSettings {
                    enable: true,
                    stack: TunStack::Gvisor,
                    ..TunSettings::default()
                },
                None
            ),
            expected(
                TunSettings {
                    dns_hijack: tun.dns_hijack.clone(),
                    ..tun.clone()
                },
                None
            ),
            expected(tun, Some("127.0.0.1:9090".parse().expect("an address"))),
        ]
    );
}

#[gpui_kit::test]
fn the_core_actions_send_their_commands(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    open(&mut ui, &Settings::default(), "core");
    let sent = [
        "settings-restart-core",
        "settings-flush-dns",
        "settings-flush-fakeip",
    ]
    .map(|id| {
        ui.click(id);
        ui.sent()
    });
    assert_eq!(
        sent,
        [
            vec![Command::RestartCore],
            vec![Command::FlushDns],
            vec![Command::FlushFakeIp],
        ]
    );
}

#[gpui_kit::test]
fn the_system_proxy_switch_sends_the_switch_and_the_bypass_list_saves(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    open(&mut ui, &Settings::default(), "core");
    ui.receive(Event::SystemProxy(Switch::Off));
    ui.click("settings-system-proxy");
    let on = ui.sent();
    ui.receive(Event::SystemProxy(Switch::On));
    ui.click("settings-system-proxy");
    let off = ui.sent();
    leave(
        &mut ui,
        "settings-network-bypass",
        "localhost\n10.0.0.0/8\n",
        // Leaving the subpage unmounts the field, which commits it as leaving it for another does.
        "nav-settings-about",
    );
    let bypass = saved(&mut ui);
    assert_eq!(
        (on, off, bypass),
        (
            vec![Command::SetSystemProxy(Switch::On)],
            vec![Command::SetSystemProxy(Switch::Off)],
            Settings {
                system_proxy: SystemProxySettings {
                    bypass: vec!["localhost".into(), "10.0.0.0/8".into()],
                    ..SystemProxySettings::default()
                },
                ..Settings::default()
            }
        )
    );
}

#[gpui_kit::test]
fn the_subscription_controls_save_the_settings(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    open(&mut ui, &Settings::default(), "data");
    enter(&mut ui, "settings-user-agent", "clash-verge/v2");
    let user_agent = saved(&mut ui);
    enter(&mut ui, "settings-update-minutes", "90");
    let minutes = saved(&mut ui);
    assert_eq!(
        [user_agent, minutes],
        [
            Settings {
                profiles: ProfileSettings {
                    user_agent: "clash-verge/v2".into(),
                    ..ProfileSettings::default()
                },
                ..Settings::default()
            },
            Settings {
                profiles: ProfileSettings {
                    user_agent: "clash-verge/v2".into(),
                    default_update_minutes: 90,
                },
                ..Settings::default()
            },
        ]
    );
}

#[gpui_kit::test]
fn the_font_select_goes_back_to_the_default_font(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    let custom = Settings {
        ui: UiSettings {
            font_family: Some("Example Sans".into()),
            ..UiSettings::default()
        },
        ..Settings::default()
    };
    open(&mut ui, &custom, "general");
    // The test platform lists no installed fonts, so "Default" is the select's one row; picking
    // an installed family cannot be driven here. A saved family it does not list leaves no row
    // selected, so the cursor moves onto "Default" first.
    choose(&mut ui, "settings-font", &["down"]);
    assert_eq!(ui.sent(), vec![save(custom, Settings::default())]);
}

#[gpui_kit::test]
fn the_theme_and_language_selects_save_the_settings(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    open(&mut ui, &Settings::default(), "general");
    choose(&mut ui, "settings-theme", &["down", "down"]);
    let theme = saved(&mut ui);
    choose(&mut ui, "settings-language", &["down", "down"]);
    let language = saved(&mut ui);
    choose(&mut ui, "settings-language", &["up", "up"]);
    let system = saved(&mut ui);
    let ui_settings = |theme: ThemeMode, language: Option<&str>| Settings {
        ui: UiSettings {
            theme,
            language: language.map(str::to_owned),
            ..UiSettings::default()
        },
        ..Settings::default()
    };
    assert_eq!(
        [theme, language, system],
        [
            ui_settings(ThemeMode::Dark, None),
            ui_settings(ThemeMode::Dark, Some("zh-CN")),
            ui_settings(ThemeMode::Dark, None),
        ]
    );
}

#[gpui_kit::test]
fn the_blue_swatch_clears_the_accent_and_closing_to_the_tray_switches(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    let customized = Settings {
        ui: UiSettings {
            accent: Some("#3366cc".into()),
            ..UiSettings::default()
        },
        ..Settings::default()
    };
    open(&mut ui, &customized, "general");
    ui.click("settings-accent-slate");
    let reset = saved(&mut ui);
    ui.click("settings-close-to-tray");
    let tray = saved(&mut ui);
    assert_eq!(
        [reset, tray],
        [
            Settings::default(),
            Settings {
                ui: UiSettings {
                    close_to_tray: false,
                    ..UiSettings::default()
                },
                ..Settings::default()
            },
        ]
    );
}

#[gpui_kit::test]
fn dragging_the_accent_saves_once_it_stands_still(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    let customized = Settings {
        ui: UiSettings {
            accent: Some("#3366cc".into()),
            ..UiSettings::default()
        },
        ..Settings::default()
    };
    open(&mut ui, &customized, "general");
    ui.click("settings-accent-pick");
    let hue = hue_thumb(&mut ui);
    // Past the end of the track, which takes the hue round to red.
    ui.act(|window, cx| window.drag(hue, point(hue.x + px(400.), hue.y), cx));
    let while_dragging = ui.sent();
    ui.advance(Duration::from_millis(900));
    assert_eq!(
        (while_dragging, ui.sent()),
        (
            vec![],
            vec![save(
                customized,
                Settings {
                    ui: UiSettings {
                        accent: Some("#cc3333".into()),
                        ..UiSettings::default()
                    },
                    ..Settings::default()
                }
            )]
        )
    );
}

#[gpui_kit::test]
fn the_autostart_switch_is_left_out_while_there_is_no_entry_to_switch(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    open(&mut ui, &Settings::default(), "general");
    let before_reported = ui.try_find("settings-autostart").is_some();
    ui.receive(Event::Autostart(Some(Switch::Off)));
    let reported = ui.try_find("settings-autostart").is_some();
    ui.receive(Event::Autostart(None));
    let unavailable = ui.try_find("settings-autostart").is_some();
    assert_eq!(
        (before_reported, reported, unavailable),
        (false, true, false)
    );
}

#[gpui_kit::test]
fn the_autostart_switch_sends_the_switch(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    open(&mut ui, &Settings::default(), "general");
    ui.receive(Event::Autostart(Some(Switch::Off)));
    ui.click("settings-autostart");
    let on = ui.sent();
    ui.receive(Event::Autostart(Some(Switch::On)));
    let shown = ui.find("settings-autostart").checked();
    ui.click("settings-autostart");
    let off = ui.sent();
    assert_eq!(
        (on, shown, off),
        (
            vec![Command::SetAutostart(Switch::On)],
            Some(true),
            vec![Command::SetAutostart(Switch::Off)],
        )
    );
}

#[gpui_kit::test]
fn the_webdav_server_and_schedule_save_the_settings(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    open(&mut ui, &Settings::default(), "data");
    enter(
        &mut ui,
        "settings-backup-url",
        "https://dav.example.com/zone/",
    );
    let url = saved_server(&mut ui);
    enter(&mut ui, "settings-backup-username", "me");
    let username = saved_server(&mut ui);
    enter(&mut ui, "settings-backup-secret", "hunter2");
    let secret = saved_server(&mut ui);
    choose(&mut ui, "settings-backup-schedule", &["down"]);
    let schedule = saved(&mut ui);
    let webdav = |username: &str, secret: &str, schedule: BackupSchedule| Settings {
        backup: BackupSettings {
            webdav: Some(WebDavSettings {
                url: "https://dav.example.com/zone/".into(),
                username: username.into(),
                password: secret.into(),
            }),
            schedule,
        },
        ..Settings::default()
    };
    assert_eq!(
        (url, username, secret, schedule),
        (
            webdav("", "", BackupSchedule::Off),
            webdav("me", "", BackupSchedule::Off),
            webdav("me", "hunter2", BackupSchedule::Off),
            webdav("me", "hunter2", BackupSchedule::Daily),
        )
    );
}

#[gpui_kit::test]
fn the_backup_actions_send_their_commands_once_confirmed(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    open(&mut ui, &Settings::default(), "data");
    ui.receive(Event::Backups(vec![RemoteBackup {
        name: "clash-zone-1.zip".into(),
        size: Some(2048),
        modified: None,
    }]));
    ui.click("settings-backup-upload");
    let upload = ui.sent();

    ui.click("settings-backup-export");
    ui.cx
        .simulate_new_path_selection(|_| Some(PathBuf::from("/tmp/backup.zip")));
    ui.settle();
    let export = ui.sent();

    ui.click("settings-backup-import");
    ui.cx
        .simulate_path_prompt_response(|_| Some(vec![PathBuf::from("/tmp/other.zip")]));
    ui.settle();
    let asked_to_import = ui.sent();
    ui.press("enter");
    let import = ui.sent();

    ui.click("settings-backup-restore-clash-zone-1.zip");
    let asked_to_restore = ui.sent();
    ui.press("enter");
    let restore = ui.sent();

    ui.click("settings-backup-delete-clash-zone-1.zip");
    let asked_to_delete = ui.sent();
    ui.press("enter");
    let delete = ui.sent();

    assert_eq!(
        (
            upload,
            export,
            asked_to_import,
            import,
            asked_to_restore,
            restore,
            asked_to_delete,
            delete
        ),
        (
            vec![Command::UploadBackup],
            vec![Command::ExportBackup(PathBuf::from("/tmp/backup.zip"))],
            vec![],
            vec![Command::ImportBackup(PathBuf::from("/tmp/other.zip"))],
            vec![],
            vec![Command::RestoreBackup("clash-zone-1.zip".into())],
            vec![],
            vec![Command::DeleteBackup("clash-zone-1.zip".into())],
        )
    );
}

#[gpui_kit::test]
fn the_about_card_shows_the_versions(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    open(&mut ui, &Settings::default(), "about");
    ui.receive(Event::Core(zone_core::CoreState::Running {
        version: "1.19.34".into(),
    }));
    let versions = ["settings-app-version", "settings-core-version"]
        .map(|id| ui.find(id).label().map(str::to_owned));
    assert_eq!(
        versions,
        [
            Some(env!("CARGO_PKG_VERSION").to_owned()),
            Some("1.19.34".to_owned())
        ]
    );
}

/// The core did not start because its settings are wrong: the page shows what the worker read
/// from disk, and saving a fix goes through, since there is no session to refuse it.
#[gpui_kit::test]
fn settings_can_be_fixed_when_the_core_failed_to_start(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    let on_disk = Settings {
        core: CoreSettings {
            mixed_port: 7899,
            source: CoreSource::Managed {
                binary: Some(PathBuf::from("/nowhere/mihomo")),
            },
            ..CoreSettings::default()
        },
        ..Settings::default()
    };
    ui.receive(Event::Settings(Box::new(on_disk.clone())));
    ui.receive(Event::StartFailed(
        "no mihomo binary found".into(),
        Remedy::DownloadCore,
    ));
    prepare(&mut ui);
    ui.click("open-settings");
    ui.frames();
    ui.sent();
    let shown = ["settings-core-port", "settings-core-binary"]
        .map(|id| ui.find(id).value().map(str::to_owned));
    enter(&mut ui, "settings-core-binary", "/opt/mihomo/mihomo");
    let fix = saved(&mut ui);
    assert_eq!(
        (shown, fix),
        (
            [Some("7899".to_owned()), Some("/nowhere/mihomo".to_owned())],
            Settings {
                core: CoreSettings {
                    source: CoreSource::Managed {
                        binary: Some(PathBuf::from("/opt/mihomo/mihomo")),
                    },
                    ..on_disk.core
                },
                ..Settings::default()
            },
        )
    );
}

#[gpui_kit::test]
fn a_settings_file_the_worker_could_not_read_is_saved_over(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    // The settings file did not load, so the worker reports no settings, only the failure.
    ui.receive(Event::StartFailed(
        "settings file is not valid".into(),
        Remedy::Settings,
    ));
    prepare(&mut ui);
    ui.click("open-settings");
    ui.frames();
    ui.sent();
    ui.click("settings-core-allow-lan");
    let lan = Settings {
        core: CoreSettings {
            allow_lan: true,
            ..CoreSettings::default()
        },
        ..Settings::default()
    };
    assert_eq!(ui.sent(), vec![save(Settings::default(), lan)]);
}

#[gpui_kit::test]
fn shortcuts_save_set_and_cleared_and_reject_a_dangling_plus(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    open(&mut ui, &Settings::default(), "general");
    enter(&mut ui, "settings-shortcut-window", "Ctrl+Alt+P");
    let set = saved(&mut ui);
    enter(&mut ui, "settings-shortcut-system-proxy", "Ctrl++X");
    let rejected = ui.sent();
    ui.retype("settings-shortcut-window", "");
    ui.press("backspace");
    ui.press("enter");
    let cleared = saved(&mut ui);
    let with = |toggle_window: Option<&str>| Settings {
        ui: UiSettings {
            hotkeys: HotkeySettings {
                toggle_window: toggle_window.map(str::to_owned),
                toggle_system_proxy: None,
            },
            ..UiSettings::default()
        },
        ..Settings::default()
    };
    assert_eq!(
        (set, rejected, cleared),
        (with(Some("Ctrl+Alt+P")), Vec::new(), with(None))
    );
}

#[gpui_kit::test]
fn the_exit_ip_switch_saves_the_setting(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    open(&mut ui, &Settings::default(), "core");
    ui.click("settings-exit-ip");
    let off = saved(&mut ui);
    assert_eq!(
        off,
        Settings {
            ui: UiSettings {
                show_exit_ip: false,
                ..UiSettings::default()
            },
            ..Settings::default()
        }
    );
}

/// The coral swatch saves its palette without an accent; a preset's saves the preset as the accent
/// and leaves the palette, whose grays an accent does not take.
#[gpui_kit::test]
fn a_swatch_saves_its_colors(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    open(&mut ui, &Settings::default(), "general");
    ui.click("settings-accent-clay");
    let coral = saved(&mut ui);
    ui.click("settings-accent-violet");
    let violet = saved(&mut ui);
    let colors = |palette: Palette, accent: Option<&str>| Settings {
        ui: UiSettings {
            palette,
            accent: accent.map(str::to_owned),
            ..UiSettings::default()
        },
        ..Settings::default()
    };
    assert_eq!(
        [coral, violet],
        [
            colors(Palette::Clay, None),
            colors(Palette::Clay, Some("#8057c7"))
        ]
    );
}

/// A color picked in the custom panel joins the swatches once the panel closes, even when it was
/// saved before: a swatch joining the row while the panel is open would move the plus button, and
/// the panel with it, under the pointer. It stays once a preset is chosen, so choosing it again
/// brings it back.
#[gpui_kit::test]
fn a_picked_color_joins_the_swatches_once_the_panel_closes(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    open(&mut ui, &Settings::default(), "general");
    let custom = |ui: &mut Ui| ui.try_find("settings-accent-custom").is_some();
    let before = custom(&mut ui);
    ui.click("settings-accent-pick");
    let hue = hue_thumb(&mut ui);
    // Past the end of the track, which takes the default blue round to red.
    ui.act(|window, cx| window.drag(hue, point(hue.x + px(400.), hue.y), cx));
    ui.advance(Duration::from_millis(900));
    let picked = saved(&mut ui);
    let while_open = custom(&mut ui);
    ui.click("settings-accent-pick");
    let closed = custom(&mut ui);
    ui.click("settings-accent-teal");
    let teal = saved(&mut ui);
    let kept = custom(&mut ui);
    ui.click("settings-accent-custom");
    let again = saved(&mut ui);
    let accent = |accent: &str| Settings {
        ui: UiSettings {
            accent: Some(accent.to_owned()),
            ..UiSettings::default()
        },
        ..Settings::default()
    };
    assert_eq!(
        ([before, while_open, closed, kept], [picked, teal, again]),
        (
            [false, false, true, true],
            [accent("#db3b3b"), accent("#268487"), accent("#db3b3b")]
        )
    );
}

/// Enter in the custom panel's hex field closes the panel and saves the color at once, which then
/// joins the swatches; Escape closes it and saves a drag at once too.
#[gpui_kit::test]
fn the_custom_panel_saves_as_enter_or_escape_closes_it(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    open(&mut ui, &Settings::default(), "general");
    ui.click("settings-accent-pick");
    enter(&mut ui, "settings-accent-hex", "#123456");
    let entered = saved(&mut ui);
    let shut = |ui: &mut Ui| ui.try_find("settings-accent-hex").is_none();
    let entered_shut = shut(&mut ui);
    let joined = ui.try_find("settings-accent-custom").is_some();
    ui.click("settings-accent-pick");
    let hue = hue_thumb(&mut ui);
    ui.act(|window, cx| window.drag(hue, point(hue.x + px(400.), hue.y), cx));
    ui.press("escape");
    let dragged = saved(&mut ui);
    let escaped_shut = shut(&mut ui);
    let accent = |accent: &str| Settings {
        ui: UiSettings {
            accent: Some(accent.to_owned()),
            ..UiSettings::default()
        },
        ..Settings::default()
    };
    assert_eq!(
        ([entered, dragged], [entered_shut, joined, escaped_shut]),
        ([accent("#123456"), accent("#561212")], [true, true, true])
    );
}
