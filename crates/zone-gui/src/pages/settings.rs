//! Settings: core, network, subscriptions, appearance, start at login, backup and about, as
//! cards on one scrolling page.
//!
//! The page keeps no copy of the settings. Every control is filled from the settings a change
//! builds on ([`Store::settings_to_change`]): the last ones sent while the worker has not answered,
//! else the ones in effect. A change goes back to the worker as a copy of them in a
//! [`Command::SaveSettings`]; the worker answers with the settings it applied, which fill the
//! controls again, so a change it refuses springs back. That also holds while the
//! core failed to start: the worker then reports what is on disk, and saving tries to start the
//! core again, which is how a wrong core setting gets fixed.

mod about;
mod appearance;
mod backup;
mod login;
mod mihomo;
mod network;
mod shortcuts;
mod subscriptions;
mod tun;
mod widgets;

use std::rc::Rc;

use gpui_kit::{
    AnyElement, Context, Subscription, Window,
    component::{StyledExt as _, scroll::ScrollableElement as _},
    div,
    prelude::*,
};
use rust_i18n::t;
use zone_core::Settings;

use self::widgets::{Binder, Fill};
use crate::{
    app::AppView,
    bridge::{Command, Commands, Data, Feed},
    store::Store,
};

/// What this page keeps while it is open: its controls, and the settings they were last filled
/// from.
pub struct State {
    mihomo: mihomo::Controls,
    tun: tun::Controls,
    network: network::Controls,
    subscriptions: subscriptions::Controls,
    appearance: appearance::Controls,
    shortcuts: shortcuts::Controls,
    backup: backup::Controls,
    fills: Rc<Vec<Fill>>,
    /// The settings the controls were last filled from; `None` before the first fill.
    filled: Option<Settings>,
    _subscriptions: Vec<Subscription>,
}

impl State {
    pub fn new(window: &mut Window, cx: &mut Context<AppView>) -> Self {
        let mut binder = Binder::new(window, cx);
        let mihomo = mihomo::Controls::new(&mut binder);
        let tun = tun::Controls::new(&mut binder);
        let network = network::Controls::new(&mut binder);
        let subscriptions = subscriptions::Controls::new(&mut binder);
        let appearance = appearance::Controls::new(&mut binder);
        let shortcuts = shortcuts::Controls::new(&mut binder);
        let backup = backup::Controls::new(&mut binder);
        Self {
            mihomo,
            tun,
            network,
            subscriptions,
            appearance,
            shortcuts,
            backup,
            fills: Rc::new(binder.fills),
            filled: None,
            _subscriptions: binder.subscriptions,
        }
    }
}

/// The realtime streams this page needs while it is open.
pub fn feeds(_store: &Store) -> Vec<Feed> {
    vec![]
}

/// What to load when the page opens.
pub fn on_enter(commands: &Commands) {
    [Data::Backups, Data::Autostart]
        .into_iter()
        .for_each(|data| commands.send(Command::Refresh(data)));
}

pub fn render(
    state: &mut State,
    store: &Store,
    _commands: &Commands,
    window: &mut Window,
    cx: &Context<AppView>,
) -> AnyElement {
    // Controls are filled between frames, where they can be updated; the one that has the focus
    // is left alone so typing is not overwritten.
    let shown = store.settings_to_change();
    match state.filled.as_ref() == Some(shown) {
        true => {}
        false => {
            state.filled = Some(shown.clone());
            let (fills, settings) = (Rc::clone(&state.fills), shown.clone());
            window.on_next_frame(move |window, cx| {
                fills.iter().for_each(|fill| fill(&settings, window, cx))
            });
        }
    }
    div()
        .id("settings-page")
        .size_full()
        .overflow_y_scrollbar()
        .child(
            div()
                .v_flex()
                .gap_6()
                .p_6()
                .child(super::title(t!("nav.settings")))
                .child(mihomo::render(&state.mihomo, shown, cx))
                .child(tun::render(&state.tun, shown, cx))
                .child(network::render(&state.network, store, cx))
                .child(subscriptions::render(&state.subscriptions, cx))
                .child(appearance::render(&state.appearance, shown, cx))
                .child(shortcuts::render(&state.shortcuts, cx))
                .children(login::render(store, cx))
                .child(backup::render(&state.backup, store, cx))
                .child(about::render(store, cx)),
        )
        .into_any_element()
}
