//! What the sections are made of: cards and rows, and the controls each tied to one value in the
//! settings (see [`controls`]).
//!
//! Every control follows the same cycle. It is filled from the settings the worker reported
//! (`read`), and a change by the user goes back as a copy of those settings in a
//! `Command::SaveSettings` (`save`); the control itself keeps no other state of the setting.

mod controls;

use gpui_kit::{
    AnyElement, App, Context, IntoElement, SharedString,
    component::{ActiveTheme as _, StyledExt as _, select::Select, switch::Switch as Toggle},
    div,
    prelude::*,
    px,
};
use zone_core::{Settings, Switch};

pub use self::controls::{Binder, Choice, Fill, Invalid, Kind, Pick, Text, picked};
use crate::{app::AppView, bridge::Command};

/// Ask the worker to save the current settings with `edit` applied, unless that changes nothing.
pub fn save(view: &AppView, cx: &App, edit: impl FnOnce(&mut Settings)) {
    let current = &view.store.read(cx).settings;
    let mut next = current.clone();
    edit(&mut next);
    match &next == current {
        true => {}
        false => view.commands.send(Command::SaveSettings(Box::new(next))),
    }
}

/// A titled group of rows with a hairline between each two.
pub fn section(
    id: &'static str,
    title: impl Into<SharedString>,
    rows: impl IntoIterator<Item = gpui_kit::Div>,
    cx: &App,
) -> AnyElement {
    div()
        .id(id)
        .v_flex()
        .gap_2()
        .child(
            div()
                .text_sm()
                .font_medium()
                .text_color(cx.theme().muted_foreground)
                .child(title.into()),
        )
        .child(
            div()
                .v_flex()
                .rounded_xl()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().muted)
                .children(
                    rows.into_iter()
                        .enumerate()
                        .map(|(index, row)| match index {
                            0 => row,
                            _ => row.border_t_1(),
                        }),
                ),
        )
        .into_any_element()
}

/// `label` beside `control`, which wraps below it when the row is narrow.
fn row(label: gpui_kit::Div, control: impl IntoElement, cx: &App) -> gpui_kit::Div {
    div()
        .h_flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_x_6()
        .gap_y_3()
        .px_5()
        .py_3()
        .border_color(cx.theme().border)
        .child(label)
        .child(div().flex_shrink_0().child(control))
}

/// A row with a title and a line saying what the setting does.
pub fn setting(
    title: impl Into<SharedString>,
    hint: impl Into<SharedString>,
    control: impl IntoElement,
    cx: &App,
) -> gpui_kit::Div {
    row(
        div()
            .v_flex()
            .flex_1()
            .min_w(px(200.))
            .gap_0p5()
            .text_sm()
            .font_medium()
            .child(title.into())
            .child(
                div()
                    .text_xs()
                    .font_normal()
                    .text_color(cx.theme().muted_foreground)
                    .child(hint.into()),
            ),
        control,
        cx,
    )
}

/// A row whose title says it all.
pub fn titled(
    title: impl Into<SharedString>,
    control: impl IntoElement,
    cx: &App,
) -> gpui_kit::Div {
    row(
        div()
            .flex_1()
            .min_w(px(200.))
            .text_sm()
            .font_medium()
            .child(title.into()),
        control,
        cx,
    )
}

/// The entries of a one-per-line field, without blanks.
pub fn lines(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

/// On or off as the settings' booleans, for controls that must not take a bare `bool`.
pub fn toggled(on: bool) -> Switch {
    match on {
        true => Switch::On,
        false => Switch::Off,
    }
}

/// A row with a text field.
pub fn field_row(
    title: impl Into<SharedString>,
    hint: impl Into<SharedString>,
    text: &Text,
    id: &'static str,
    cx: &App,
) -> gpui_kit::Div {
    let title = title.into();
    setting(
        title.clone(),
        hint,
        div().w(px(260.)).child(text.render(id, title)),
        cx,
    )
}

/// A row with a select.
pub fn pick_row<T: Clone + PartialEq + 'static>(
    title: impl Into<SharedString>,
    hint: impl Into<SharedString>,
    pick: &Pick<T>,
    id: &'static str,
    cx: &App,
) -> gpui_kit::Div {
    let title = title.into();
    setting(
        title.clone(),
        hint,
        div().w(px(220.)).child(
            Select::new(pick)
                .id(id)
                .accessibility_label(title)
                .menu_max_h(px(320.)),
        ),
        cx,
    )
}

/// A row with an on/off switch; flipping it saves the settings with `edit` applied.
pub fn switch_row(
    title: impl Into<SharedString>,
    hint: impl Into<SharedString>,
    id: &'static str,
    state: Switch,
    edit: fn(&mut Settings, Switch),
    cx: &Context<AppView>,
) -> gpui_kit::Div {
    let title = title.into();
    setting(
        title.clone(),
        hint,
        Toggle::new(id)
            .checked(state == Switch::On)
            .accessibility_label(title)
            .on_click(cx.listener(move |view, checked: &bool, _, cx| {
                save(view, cx, |settings| edit(settings, toggled(*checked)))
            })),
        cx,
    )
}
