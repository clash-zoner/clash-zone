//! The dialogs behind a card's menu: renaming a profile, picking its update interval, and
//! confirming its deletion.

use std::{cell::Cell, rc::Rc};

use gpui_kit::{
    Context, Window,
    base::TestSupportExt as _,
    component::{
        ActiveTheme as _, StyledExt as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        dialog::DialogFooter,
        input::Input,
        select::Select,
    },
    div,
    prelude::*,
    px,
};
use rust_i18n::t;
use zone_core::{Profile, UpdatePolicy};

use super::interval::{self, Interval};
use crate::{app::AppView, bridge::Command};

/// A dialog's cancel button: it closes the dialog and does nothing else.
fn cancel(id: &'static str) -> Button {
    Button::new(id)
        .accessibility_id(id)
        .label(t!("profiles.dialog.cancel").to_string())
        .on_click(|_, window, cx| window.close_dialog(cx))
}

/// Ask for a new name for `profile`, starting from the one it has.
pub fn rename(
    view: &mut AppView,
    profile: &Profile,
    window: &mut Window,
    cx: &mut Context<AppView>,
) {
    let Some(state) = view.pages.profiles.as_mut() else {
        return;
    };
    state.renaming = Some(profile.id.clone());
    let input = state.rename.clone();
    input.update(cx, |input, cx| {
        input.set_value(profile.name.clone(), window, cx);
    });
    let (acting, first_open) = (cx.entity().downgrade(), Cell::new(true));
    window.open_dialog(cx, move |dialog, window, cx| {
        // The field takes the focus once, when the dialog opens, not each time it is rebuilt.
        let _ = first_open.replace(false).then(|| {
            input.update(cx, |input, cx| {
                input.focus(window, cx);
                input.select_all(window, cx);
            })
        });
        let acting = acting.clone();
        dialog
            .title(t!("profiles.rename.title").to_string())
            .w(px(380.))
            .child(
                Input::new(&input)
                    .id("profiles-rename-input")
                    .accessibility_id("profiles-rename-input")
                    .aria_label(t!("profiles.rename.title").to_string()),
            )
            .footer(
                DialogFooter::new()
                    .child(cancel("profiles-rename-cancel"))
                    .child(
                        Button::new("profiles-rename-confirm")
                            .accessibility_id("profiles-rename-confirm")
                            .primary()
                            .label(t!("profiles.rename.confirm").to_string())
                            .on_click(move |_, window, cx| {
                                let _ =
                                    acting.update(cx, |view, cx| commit_rename(view, window, cx));
                            }),
                    ),
            )
    });
}

/// Rename the profile the dialog was opened for to what is typed, unless that is nothing or is
/// the name it has, and close the dialog.
pub fn commit_rename(view: &mut AppView, window: &mut Window, cx: &mut Context<AppView>) {
    let Some(state) = view.pages.profiles.as_mut() else {
        return;
    };
    let name = state.rename.read(cx).value().trim().to_owned();
    let renamed = state.renaming.take().and_then(|id| {
        let current = view
            .store
            .read(cx)
            .profiles
            .iter()
            .find(|profile| profile.id == id)
            .map(|profile| profile.name.clone());
        match (name.is_empty(), current.as_deref() == Some(name.as_str())) {
            (true, _) | (false, true) => None,
            (false, false) => Some((id, name)),
        }
    });
    renamed.into_iter().for_each(|(id, name)| {
        view.commands.send(Command::RenameProfile(id, name));
    });
    window.close_dialog(cx);
    cx.notify();
}

/// Ask how often `profile` updates itself, starting from its `current` interval; picking one
/// applies it and closes the dialog.
pub fn interval(
    view: &mut AppView,
    profile: &Profile,
    current: UpdatePolicy,
    window: &mut Window,
    cx: &mut Context<AppView>,
) {
    let Some(state) = view.pages.profiles.as_mut() else {
        return;
    };
    state.retiming = Some(profile.id.clone());
    let select = state.interval.clone();
    select.update(cx, |select, cx| {
        select.set_selected_value(&interval::listed(current), window, cx);
    });
    let hint = t!("profiles.interval.hint", name = profile.name).to_string();
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(t!("profiles.interval.title").to_string())
            .w(px(380.))
            .child(
                div()
                    .v_flex()
                    .gap_3()
                    .child(div().text_sm().child(hint.clone()))
                    .child(
                        Select::new(&select)
                            .id("profiles-interval-select")
                            .accessibility_label(t!("profiles.interval.title").to_string()),
                    ),
            )
            .footer(DialogFooter::new().child(cancel("profiles-interval-cancel")))
    });
}

/// Apply the interval picked in the dialog to the profile it was opened for, and close it.
pub fn commit_interval(
    view: &mut AppView,
    choice: Interval,
    window: &mut Window,
    cx: &mut Context<AppView>,
) {
    view.pages
        .profiles
        .as_mut()
        .and_then(|state| state.retiming.take())
        .into_iter()
        .for_each(|id| {
            view.commands.send(Command::SetUpdatePolicy(id, choice.0));
        });
    window.close_dialog(cx);
    cx.notify();
}

/// Ask whether to delete `profile`; confirming removes it.
pub fn delete(
    view: &mut AppView,
    profile: &Profile,
    window: &mut Window,
    cx: &mut Context<AppView>,
) {
    let (commands, id) = (view.commands.clone(), Rc::new(profile.id.clone()));
    let message = t!("profiles.delete.message", name = profile.name).to_string();
    window.open_dialog(cx, move |dialog, _, cx| {
        let (commands, id) = (commands.clone(), Rc::clone(&id));
        dialog
            .title(t!("profiles.delete.title").to_string())
            .w(px(380.))
            .child(
                div()
                    .id("profiles-delete-message")
                    .test_support()
                    .accessibility_id("profiles-delete-message")
                    .aria_label(message.clone())
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(message.clone()),
            )
            .footer(
                DialogFooter::new()
                    .child(cancel("profiles-delete-cancel"))
                    .child(
                        Button::new("profiles-delete-confirm")
                            .accessibility_id("profiles-delete-confirm")
                            .danger()
                            .label(t!("profiles.menu.delete").to_string())
                            .on_click(move |_, window, cx| {
                                commands.send(Command::RemoveProfile(id.as_ref().clone()));
                                window.close_dialog(cx);
                            }),
                    ),
            )
    });
}
