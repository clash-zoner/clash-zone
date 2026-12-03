//! The core's state and the routing mode.

use gpui_kit::{
    Context, Div, SharedString, Stateful,
    component::{
        Disableable as _, Selectable as _, StyledExt as _,
        button::{Button, ButtonGroup},
    },
    div,
    prelude::*,
};
use mihomo_client::Mode;
use rust_i18n::t;
use zone_core::CoreState;

use super::card::{UNKNOWN, card, field, heading, hint};
use crate::{
    app::AppView,
    bridge::{Command, Commands},
    format,
    store::Store,
};

/// The core's state, version and memory, and the way to restart it.
pub(super) fn core(store: &Store, commands: &Commands, cx: &Context<AppView>) -> Stateful<Div> {
    let (state, version) = match &store.core {
        CoreState::Running { version } => (t!("home.core_running"), Some(version.clone())),
        CoreState::Attached { version } => (t!("home.core_attached"), Some(version.clone())),
        CoreState::Starting => (t!("home.core_starting"), None),
        CoreState::Restarting { attempt, .. } => {
            (t!("home.core_restarting", attempt = attempt), None)
        }
        CoreState::Failed { reason } => (t!("home.core_failed", reason = reason), None),
        CoreState::Stopped => (t!("home.core_stopped"), None),
    };
    let memory = store
        .memory
        .map_or_else(|| UNKNOWN.to_owned(), |memory| format::bytes(memory.inuse));
    let commands = commands.clone();
    card("home-core", cx)
        .child(heading(t!("home.core").into()))
        .child(field(
            "home-core-state",
            t!("home.core_state").into(),
            state.into(),
            cx,
        ))
        .child(field(
            "home-core-version",
            t!("home.core_version").into(),
            version.unwrap_or_else(|| UNKNOWN.to_owned()).into(),
            cx,
        ))
        .child(field(
            "home-core-memory",
            t!("home.core_memory").into(),
            memory.into(),
            cx,
        ))
        .child(
            div().h_flex().child(
                Button::new("home-restart-core")
                    .label(t!("home.core_restart"))
                    .on_click(move |_, _, _| commands.send(Command::RestartCore)),
            ),
        )
}

/// Rule, Global and Direct as one segmented control; the core must answer to switch it.
pub(super) fn mode(store: &Store, cx: &Context<AppView>) -> Stateful<Div> {
    let current = store.configs.as_ref().map(|configs| configs.mode);
    let running = store.core_running();
    let buttons = [Mode::Rule, Mode::Global, Mode::Direct].map(|mode| {
        let (id, label): (&'static str, SharedString) = match mode {
            Mode::Rule => ("home-mode-rule", t!("mode.rule").into()),
            Mode::Global => ("home-mode-global", t!("mode.global").into()),
            Mode::Direct => ("home-mode-direct", t!("mode.direct").into()),
        };
        Button::new(id)
            .label(label)
            .selected(current == Some(mode))
            .disabled(!running)
            .on_click(cx.listener(move |view, _, _, _| {
                view.commands.send(Command::SetMode(mode));
            }))
    });
    card("home-mode", cx)
        .child(heading(t!("home.mode").into()))
        .child(div().child(ButtonGroup::new("home-mode-group").children(buttons)))
        .child(hint(t!("home.mode_hint").into(), cx))
}
