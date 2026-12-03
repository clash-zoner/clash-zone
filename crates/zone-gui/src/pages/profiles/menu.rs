//! A card's menu: what can be done with the profile, leaving out what does not apply to it.

use gpui_kit::{
    Context, IntoElement, Role, SharedString,
    assets::IconName,
    base::TestSupportExt as _,
    component::{
        Sizable as _,
        button::{Button, ButtonVariants as _},
        menu::{DropdownMenu as _, PopupMenuItem},
    },
    div,
    prelude::*,
    px,
};
use rust_i18n::t;
use zone_core::{Profile, ProfileId, ProfileSource, UpdatePolicy};

use super::{dialogs, order};
use crate::{
    app::AppView,
    bridge::{Command, EditTarget},
};

/// What an entry of the menu does.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Act {
    Update,
    EditProfile,
    EditOverlay,
    Reload,
    Rename,
    Interval(UpdatePolicy),
    /// Take the place of the profile beside this one.
    MoveOnto(ProfileId),
    Delete,
}

/// An entry of the menu: the end of its id, and what it says.
struct Entry {
    slug: &'static str,
    label: String,
    act: Act,
}

fn entry(slug: &'static str, key: &str, act: Act) -> Entry {
    Entry {
        slug,
        label: t!(key).to_string(),
        act,
    }
}

/// Do what the entry says, for the profile it was opened on.
fn run(
    act: &Act,
    profile: &Profile,
    view: &mut AppView,
    window: &mut gpui_kit::Window,
    cx: &mut Context<AppView>,
) {
    let id = profile.id.clone();
    match act {
        Act::Update => view.commands.send(Command::UpdateProfile(id)),
        Act::EditProfile => view
            .commands
            .send(Command::EditProfile(id, EditTarget::Profile)),
        Act::EditOverlay => view
            .commands
            .send(Command::EditProfile(id, EditTarget::Overlay)),
        Act::Reload => view.commands.send(Command::ReloadConfig),
        Act::Rename => dialogs::rename(view, profile, window, cx),
        Act::Interval(policy) => dialogs::interval(view, profile, *policy, window, cx),
        Act::MoveOnto(onto) => {
            let current: Vec<ProfileId> = view
                .store
                .read(cx)
                .profiles
                .iter()
                .map(|profile| profile.id.clone())
                .collect();
            view.commands
                .send(Command::ReorderProfiles(order::moved(&current, &id, onto)));
        }
        Act::Delete => dialogs::delete(view, profile, window, cx),
    }
}

/// The button that opens the menu of `profile`, whose neighbours in the list say where it can
/// move to.
pub fn button(
    profile: &Profile,
    active: bool,
    (previous, next): (Option<&Profile>, Option<&Profile>),
    cx: &Context<AppView>,
) -> impl IntoElement {
    let id = &profile.id;
    let (update, interval) = match &profile.source {
        ProfileSource::Remote { update, .. } => (
            Some(entry("update", "profiles.menu.update", Act::Update)),
            Some(entry(
                "interval",
                "profiles.menu.interval",
                Act::Interval(*update),
            )),
        ),
        ProfileSource::Local => (None, None),
    };
    let sections: Vec<Vec<Entry>> = [
        vec![
            update,
            active.then(|| entry("reload", "profiles.menu.reload", Act::Reload)),
        ],
        vec![
            Some(entry(
                "edit-yaml",
                "profiles.menu.edit_yaml",
                Act::EditProfile,
            )),
            Some(entry(
                "edit-overlay",
                "profiles.menu.edit_overlay",
                Act::EditOverlay,
            )),
        ],
        vec![
            Some(entry("rename", "profiles.menu.rename", Act::Rename)),
            interval,
        ],
        vec![
            previous.map(|above| {
                entry(
                    "move-up",
                    "profiles.menu.move_up",
                    Act::MoveOnto(above.id.clone()),
                )
            }),
            next.map(|below| {
                entry(
                    "move-down",
                    "profiles.menu.move_down",
                    Act::MoveOnto(below.id.clone()),
                )
            }),
        ],
        vec![Some(entry("delete", "profiles.menu.delete", Act::Delete))],
    ]
    .into_iter()
    .map(|section| section.into_iter().flatten().collect::<Vec<_>>())
    .filter(|section| !section.is_empty())
    .collect();
    let (profile, acting) = (profile.clone(), cx.entity().downgrade());
    let label = t!("profiles.menu.more").to_string();
    let button_id = SharedString::from(format!("profile-{id}-menu"));
    Button::new(button_id.clone())
        .accessibility_id(button_id)
        .ghost()
        .xsmall()
        .icon(IconName::Ellipsis)
        .tooltip(label)
        .dropdown_menu(move |menu, _, _| {
            sections
                .iter()
                .enumerate()
                .fold(menu.min_w(px(180.)), |menu, (index, section)| {
                    let menu = match index {
                        0 => menu,
                        _ => menu.separator(),
                    };
                    section.iter().fold(menu, |menu, entry| {
                        let key = SharedString::from(format!("menu-{}-{}", entry.slug, profile.id));
                        let label = SharedString::from(entry.label.clone());
                        let (act, profile, acting) =
                            (entry.act.clone(), profile.clone(), acting.clone());
                        menu.item(
                            // The kit's row around a label that tests and assistive technology
                            // find by the entry's id.
                            PopupMenuItem::element(move |_, _| {
                                div()
                                    .id(key.clone())
                                    .test_support()
                                    .accessibility_id(key.clone())
                                    .role(Role::Label)
                                    .aria_label(label.clone())
                                    .child(label.clone())
                            })
                            .on_click(move |_, window, cx| {
                                let _ = acting.update(cx, |view, cx| {
                                    run(&act, &profile, view, window, cx);
                                });
                            }),
                        )
                    })
                })
        })
}
