use std::{
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use gpui_kit::{
    AppContext as _, ExternalPaths, FileDropEvent, PlatformInput, TestAppContext,
    test::TestWindowExt as _,
};
use zone_core::{Profile, ProfileId, ProfileName, ProfileSource, SubscriptionUsage, UpdatePolicy};

use super::Ui;
use crate::bridge::{Command, EditTarget, Event};

const TOKEN_LINK: &str = "https://sub.example.com/api/v1/subscribe?token=s3cr3t";

fn id(raw: &str) -> ProfileId {
    raw.parse().expect("a valid id")
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the clock is past 1970")
        .as_secs()
}

fn remote(raw: &str, name: &str, update: UpdatePolicy) -> Profile {
    Profile {
        id: id(raw),
        name: name.into(),
        updated_at: now() - 2 * 3_600,
        web_page: None,
        source: ProfileSource::Remote {
            url: TOKEN_LINK.into(),
            update,
        },
        usage: None,
    }
}

fn local(raw: &str, name: &str) -> Profile {
    Profile {
        id: id(raw),
        name: name.into(),
        updated_at: now() - 90,
        web_page: None,
        source: ProfileSource::Local,
        usage: None,
    }
}

/// The page open on `profiles`, with `active` the one in use, and the commands opening it sent
/// read already.
fn open_with<'a>(
    cx: &'a mut TestAppContext,
    profiles: Vec<Profile>,
    active: Option<&str>,
) -> Ui<'a> {
    let mut ui = Ui::open(cx);
    ui.click("nav-profiles");
    ui.receive(Event::Profiles {
        profiles,
        active: active.map(id),
    });
    ui.sent();
    ui
}

/// Three profiles in the order a, b, c: a remote one in use, a local one, and a remote one.
fn three(cx: &mut TestAppContext) -> Ui<'_> {
    open_with(
        cx,
        vec![
            remote("a", "Work", UpdatePolicy::Every { minutes: 1_440 }),
            local("b", "Home"),
            remote("c", "Travel", UpdatePolicy::Manual),
        ],
        Some("a"),
    )
}

fn press(ui: &mut Ui, key: &str) {
    ui.cx
        .update_window(ui.window, |_, window, cx| window.press(key, cx))
        .expect("the window closed");
    ui.settle();
}

/// Type into whatever has the focus, then settle.
fn type_text(ui: &mut Ui, text: &str) {
    ui.cx
        .update_window(ui.window, |_, window, cx| window.input(text, cx))
        .expect("the window closed");
    ui.settle();
}

/// Open the menu of profile `profile` and pick `item`.
fn from_menu(ui: &mut Ui, profile: &str, item: &str) {
    ui.click(&format!("profile-{profile}-menu"));
    ui.click(&format!("menu-{item}-{profile}"));
}

fn label(ui: &mut Ui, element: &str) -> Option<String> {
    ui.try_find(element)
        .and_then(|found| found.label().map(str::to_owned))
}

/// A directory of its own holding these files, removed when the test is done.
fn with_files<T>(name: &str, files: &[(&str, &str)], test: impl FnOnce(&Path) -> T) -> T {
    let dir = std::env::temp_dir().join(format!("zone-gui-profiles-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create the test directory");
    files
        .iter()
        .for_each(|(file, text)| std::fs::write(dir.join(file), text).expect("write a file"));
    let outcome = test(&dir);
    let _ = std::fs::remove_dir_all(&dir);
    outcome
}

fn drop_files(ui: &mut Ui, paths: &[PathBuf]) {
    let position = ui.find("profiles-page").bounds().center();
    let paths = ExternalPaths(paths.iter().cloned().collect());
    ui.cx
        .update_window(ui.window, |_, window, cx| {
            window.dispatch_event(
                PlatformInput::FileDrop(FileDropEvent::Entered { position, paths }),
                cx,
            );
            window.dispatch_event(
                PlatformInput::FileDrop(FileDropEvent::Submit { position }),
                cx,
            );
        })
        .expect("the window closed");
    ui.settle();
}

#[gpui_kit::test]
fn opening_the_page_asks_for_the_profiles(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.sent();
    ui.click("nav-profiles");
    assert_eq!(
        ui.sent(),
        vec![
            Command::Refresh(crate::bridge::Data::Profiles),
            Command::Watch(crate::bridge::Feed::Memory, zone_core::Switch::Off),
        ]
    );
}

#[gpui_kit::test]
fn a_link_is_imported_and_the_field_emptied(cx: &mut TestAppContext) {
    let mut ui = open_with(cx, vec![], None);
    ui.click("profiles-url");
    type_text(&mut ui, " https://sub.example.com/a?token=1 ");
    ui.click("profiles-import");
    let by_button = (ui.sent(), link_field(&mut ui));
    type_text(&mut ui, "http://203.0.113.7/b");
    press(&mut ui, "enter");
    let by_enter = (ui.sent(), link_field(&mut ui));
    assert_eq!(
        (by_button, by_enter, ui.try_find("profiles-error").is_some()),
        (
            (
                vec![Command::ImportProfile {
                    url: "https://sub.example.com/a?token=1".into(),
                    name: ProfileName::Announced,
                }],
                String::new()
            ),
            (
                vec![Command::ImportProfile {
                    url: "http://203.0.113.7/b".into(),
                    name: ProfileName::Announced,
                }],
                String::new()
            ),
            false
        )
    );
}

/// What the link field holds.
fn link_field(ui: &mut Ui) -> String {
    ui.find("profiles-url")
        .value()
        .unwrap_or_default()
        .to_owned()
}

#[gpui_kit::test]
fn a_text_that_is_no_link_is_not_sent(cx: &mut TestAppContext) {
    let mut ui = open_with(cx, vec![], None);
    ui.click("profiles-url");
    type_text(&mut ui, "ftp://example.com/sub");
    ui.click("profiles-import");
    let refused = (
        ui.sent(),
        label(&mut ui, "profiles-error"),
        link_field(&mut ui),
    );
    // Typing again takes the complaint back.
    type_text(&mut ui, "x");
    assert_eq!(
        (refused, ui.try_find("profiles-error").is_some()),
        (
            (
                vec![],
                Some("Enter a link that starts with http:// or https://.".to_owned()),
                "ftp://example.com/sub".to_owned()
            ),
            false
        )
    );
}

#[gpui_kit::test]
fn clicking_a_card_activates_its_profile_unless_it_is_in_use(cx: &mut TestAppContext) {
    let mut ui = three(cx);
    ui.click("profile-b");
    let other = ui.sent();
    ui.click("profile-a");
    assert_eq!(
        (other, ui.sent()),
        (vec![Command::ActivateProfile(id("b"))], vec![])
    );
}

#[gpui_kit::test]
fn the_active_mark_follows_the_profiles_the_worker_reports(cx: &mut TestAppContext) {
    let mut ui = three(cx);
    let marks = |ui: &mut Ui| {
        ["a", "b", "c"].map(|profile| ui.try_find(&format!("profile-{profile}-active")).is_some())
    };
    let first = marks(&mut ui);
    ui.receive(Event::Profiles {
        profiles: vec![
            remote("a", "Work", UpdatePolicy::Manual),
            local("b", "Home"),
            remote("c", "Travel", UpdatePolicy::Manual),
        ],
        active: Some(id("c")),
    });
    let second = marks(&mut ui);
    ui.receive(Event::Profiles {
        profiles: vec![local("b", "Home")],
        active: None,
    });
    assert_eq!(
        (first, second, marks(&mut ui)),
        (
            [true, false, false],
            [false, false, true],
            [false, false, false]
        )
    );
}

#[gpui_kit::test]
fn a_card_shows_where_the_profile_comes_from_and_never_its_token(cx: &mut TestAppContext) {
    let mut ui = three(cx);
    let seen = |ui: &mut Ui, card: &str| {
        ["kind", "host", "updated", "interval"]
            .map(|part| label(ui, &format!("profile-{card}-{part}")))
    };
    assert_eq!(
        (seen(&mut ui, "a"), seen(&mut ui, "b"), seen(&mut ui, "c")),
        (
            [
                Some("Remote".to_owned()),
                Some("sub.example.com".to_owned()),
                Some("Updated 2 h ago".to_owned()),
                Some("Update: 24 h".to_owned()),
            ],
            [
                Some("Local".to_owned()),
                None,
                Some("Updated 1 min ago".to_owned()),
                None
            ],
            [
                Some("Remote".to_owned()),
                Some("sub.example.com".to_owned()),
                Some("Updated 2 h ago".to_owned()),
                Some("Update: Manual".to_owned()),
            ],
        )
    );
}

#[gpui_kit::test]
fn usage_and_expiry_are_shown_for_remote_profiles(cx: &mut TestAppContext) {
    let gib = 1024 * 1024 * 1024;
    let with_usage = |raw: &str, name: &str, usage: SubscriptionUsage| Profile {
        usage: Some(usage),
        ..remote(raw, name, UpdatePolicy::Manual)
    };
    let mut ui = open_with(
        cx,
        vec![
            with_usage(
                "a",
                "Plan",
                SubscriptionUsage {
                    upload: gib / 2,
                    download: gib,
                    total: 10 * gib,
                    expire: Some(4_102_444_800),
                },
            ),
            with_usage(
                "b",
                "Old",
                SubscriptionUsage {
                    upload: 0,
                    download: 3 * gib,
                    total: 0,
                    expire: Some(1_700_000_000),
                },
            ),
            remote("c", "Plain", UpdatePolicy::Manual),
            Profile {
                usage: Some(SubscriptionUsage::default()),
                ..local("d", "Local")
            },
        ],
        None,
    );
    let shown = |ui: &mut Ui, card: &str| {
        (
            label(ui, &format!("profile-{card}-usage")),
            label(ui, &format!("profile-{card}-expiry")),
            ui.try_find(&format!("profile-{card}-usage-bar")).is_some(),
        )
    };
    assert_eq!(
        (
            shown(&mut ui, "a"),
            shown(&mut ui, "b"),
            shown(&mut ui, "c"),
            shown(&mut ui, "d")
        ),
        (
            (
                Some("1.5 GB of 10.0 GB used".to_owned()),
                Some("Expires 2100-01-01".to_owned()),
                true
            ),
            (
                Some("3.0 GB used".to_owned()),
                Some("Expired 2023-11-14".to_owned()),
                false
            ),
            (None, None, false),
            (None, None, false),
        )
    );
}

#[gpui_kit::test]
fn an_empty_list_hints_at_how_to_add_profiles(cx: &mut TestAppContext) {
    let mut ui = open_with(cx, vec![], None);
    let empty = ui.try_find("profiles-empty").is_some();
    let update_all_when_empty = ui.try_find("profiles-update-all").is_some();
    ui.receive(Event::Profiles {
        profiles: vec![local("b", "Home")],
        active: None,
    });
    assert_eq!(
        (
            empty,
            update_all_when_empty,
            ui.try_find("profiles-empty").is_some(),
            ui.try_find("profiles-update-all").is_some(),
            ui.try_find("profile-b").is_some(),
        ),
        (true, false, false, false, true)
    );
}

#[gpui_kit::test]
fn the_menu_leaves_out_what_does_not_apply(cx: &mut TestAppContext) {
    const ENTRIES: [&str; 9] = [
        "update",
        "reload",
        "edit-yaml",
        "edit-overlay",
        "rename",
        "interval",
        "move-up",
        "move-down",
        "delete",
    ];
    let mut ui = three(cx);
    let mut offered = |profile: &str| {
        ui.click(&format!("profile-{profile}-menu"));
        let offered: Vec<&str> = ENTRIES
            .into_iter()
            .filter(|entry| ui.try_find(&format!("menu-{entry}-{profile}")).is_some())
            .collect();
        press(&mut ui, "escape");
        offered
    };
    assert_eq!(
        (offered("a"), offered("b"), offered("c")),
        (
            vec![
                "update",
                "reload",
                "edit-yaml",
                "edit-overlay",
                "rename",
                "interval",
                "move-down",
                "delete"
            ],
            vec![
                "edit-yaml",
                "edit-overlay",
                "rename",
                "move-up",
                "move-down",
                "delete"
            ],
            vec![
                "update",
                "edit-yaml",
                "edit-overlay",
                "rename",
                "interval",
                "move-up",
                "delete"
            ],
        )
    );
}

#[gpui_kit::test]
fn the_menus_actions_send_their_commands_and_not_the_cards(cx: &mut TestAppContext) {
    let mut ui = three(cx);
    from_menu(&mut ui, "c", "update");
    from_menu(&mut ui, "b", "edit-yaml");
    from_menu(&mut ui, "b", "edit-overlay");
    from_menu(&mut ui, "a", "reload");
    ui.click("profiles-update-all");
    assert_eq!(
        ui.sent(),
        vec![
            Command::UpdateProfile(id("c")),
            Command::EditProfile(id("b"), EditTarget::Profile),
            Command::EditProfile(id("b"), EditTarget::Overlay),
            Command::ReloadConfig,
            Command::UpdateAllProfiles,
        ]
    );
}

#[gpui_kit::test]
fn renaming_asks_for_a_name_and_sends_it(cx: &mut TestAppContext) {
    let mut ui = three(cx);
    from_menu(&mut ui, "b", "rename");
    let asked = ui.find("profiles-rename-input").value().map(str::to_owned);
    // The name is selected, so typing replaces it.
    type_text(&mut ui, "  Cabin ");
    ui.click("profiles-rename-confirm");
    let renamed = ui.sent();
    // Cancelling, an empty name and the same name send nothing.
    from_menu(&mut ui, "b", "rename");
    ui.click("profiles-rename-cancel");
    from_menu(&mut ui, "b", "rename");
    press(&mut ui, "enter");
    assert_eq!(
        (
            asked,
            renamed,
            ui.sent(),
            ui.try_find("profiles-rename-input").is_some()
        ),
        (
            Some("Home".to_owned()),
            vec![Command::RenameProfile(id("b"), "Cabin".into())],
            vec![],
            false
        )
    );
}

#[gpui_kit::test]
fn the_update_interval_is_picked_from_a_list(cx: &mut TestAppContext) {
    let mut ui = three(cx);
    from_menu(&mut ui, "c", "interval");
    // Manual is listed first, and is where the list opens; three down is 12 h.
    ui.click("profiles-interval-select");
    (0..3).for_each(|_| press(&mut ui, "down"));
    press(&mut ui, "enter");
    assert_eq!(
        (ui.sent(), ui.try_find("profiles-interval-select").is_some()),
        (
            vec![Command::SetUpdatePolicy(
                id("c"),
                UpdatePolicy::Every { minutes: 720 }
            )],
            false
        )
    );
}

#[gpui_kit::test]
fn deleting_waits_for_the_confirmation(cx: &mut TestAppContext) {
    let mut ui = three(cx);
    from_menu(&mut ui, "b", "delete");
    let asked = label(&mut ui, "profiles-delete-message");
    ui.click("profiles-delete-cancel");
    let cancelled = ui.sent();
    from_menu(&mut ui, "b", "delete");
    ui.click("profiles-delete-confirm");
    assert_eq!(
        (
            asked,
            cancelled,
            ui.sent(),
            ui.try_find("profiles-delete-confirm").is_some()
        ),
        (
            Some("Delete Home? Its config and overlay are removed from this computer.".to_owned()),
            vec![],
            vec![Command::RemoveProfile(id("b"))],
            false
        )
    );
}

#[gpui_kit::test]
fn a_card_dragged_onto_another_takes_its_place(cx: &mut TestAppContext) {
    let mut ui = three(cx);
    ui.cx
        .update_window(ui.window, |_, window, cx| {
            window.drag_to("profile-a", "profile-c", cx)
        })
        .expect("the window closed");
    ui.settle();
    let down = ui.sent();
    ui.cx
        .update_window(ui.window, |_, window, cx| {
            window.drag_to("profile-c", "profile-a", cx)
        })
        .expect("the window closed");
    ui.settle();
    assert_eq!(
        (down, ui.sent()),
        (
            vec![Command::ReorderProfiles(vec![id("b"), id("c"), id("a")])],
            vec![Command::ReorderProfiles(vec![id("c"), id("a"), id("b")])]
        )
    );
}

#[gpui_kit::test]
fn moving_up_and_down_from_the_menu_swaps_with_the_neighbour(cx: &mut TestAppContext) {
    let mut ui = three(cx);
    from_menu(&mut ui, "b", "move-up");
    from_menu(&mut ui, "b", "move-down");
    assert_eq!(
        ui.sent(),
        vec![
            Command::ReorderProfiles(vec![id("b"), id("a"), id("c")]),
            Command::ReorderProfiles(vec![id("a"), id("c"), id("b")]),
        ]
    );
}

const YAML: &str = "mixed-port: 7890\nproxies: []\n";

#[gpui_kit::test]
fn yaml_files_chosen_in_the_picker_become_local_profiles(cx: &mut TestAppContext) {
    let mut ui = open_with(cx, vec![], None);
    with_files(
        "picker",
        &[
            ("Office.yaml", YAML),
            ("notes.txt", "hello"),
            ("lab.YML", "a: 1\n"),
        ],
        |dir| {
            ui.click("profiles-import-file");
            let chosen = ["Office.yaml", "notes.txt", "lab.YML"].map(|file| dir.join(file));
            ui.cx
                .simulate_path_prompt_response(move |_| Some(chosen.to_vec()));
            ui.settle();
        },
    );
    let mut sent = ui.sent();
    sent.sort_by_key(|command| format!("{command:?}"));
    assert_eq!(
        (sent, label(&mut ui, "profiles-error")),
        (
            vec![
                Command::AddLocalProfile {
                    name: "Office".into(),
                    yaml: YAML.into()
                },
                Command::AddLocalProfile {
                    name: "lab".into(),
                    yaml: "a: 1\n".into()
                },
            ],
            Some("Not a YAML file: notes.txt".to_owned())
        )
    );
}

#[gpui_kit::test]
fn yaml_files_dropped_on_the_page_become_local_profiles(cx: &mut TestAppContext) {
    let mut ui = three(cx);
    with_files("drop", &[("Dropped.yml", YAML)], |dir| {
        drop_files(&mut ui, &[dir.join("Dropped.yml")]);
    });
    assert_eq!(
        ui.sent(),
        vec![Command::AddLocalProfile {
            name: "Dropped".into(),
            yaml: YAML.into()
        }]
    );
}

#[gpui_kit::test]
fn a_config_typed_in_becomes_a_local_profile(cx: &mut TestAppContext) {
    let mut ui = open_with(cx, vec![], None);
    ui.click("profiles-new-local");
    // Without a name, or without YAML, nothing is sent and the form says what is missing.
    ui.click("profiles-local-create");
    let no_name = label(&mut ui, "profiles-error");
    ui.click("profiles-local-name");
    type_text(&mut ui, "Home");
    ui.click("profiles-local-create");
    let no_yaml = label(&mut ui, "profiles-error");
    ui.click("profiles-local-yaml");
    type_text(&mut ui, "mixed-port: 7890");
    ui.click("profiles-local-create");
    let sent = ui.sent();
    // Until the worker added it, the draft stays: one it refused can be fixed and sent again.
    let (waiting, shown) = (
        ui.try_find("profiles-local-create").is_some(),
        ui.find("profiles-local-name").value().map(str::to_owned),
    );
    ui.receive(Event::LocalProfileAdded {
        name: "Home".into(),
        yaml: "mixed-port: 7890".into(),
    });
    ui.frames();
    let after = ui.try_find("profiles-local-create").is_some();
    ui.click("profiles-new-local");
    let reopened = ui.find("profiles-local-name").value().map(str::to_owned);
    assert_eq!(
        (
            no_name,
            no_yaml,
            sent,
            waiting,
            shown,
            ui.try_find("profiles-error").is_some(),
            after,
            reopened,
        ),
        (
            Some("Give the profile a name.".to_owned()),
            Some("Paste the profile's YAML.".to_owned()),
            vec![Command::AddLocalProfile {
                name: "Home".into(),
                yaml: "mixed-port: 7890".into()
            }],
            true,
            Some("Home".to_owned()),
            false,
            false,
            Some(String::new()),
        )
    );
}
