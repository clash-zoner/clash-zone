//! Proxies: groups and their members, selection, delay tests, providers.

use gpui_kit::{AnyElement, Context, Window};

#[allow(unused_imports)]
use crate::bridge::{Command, Data};
use crate::{
    app::AppView,
    bridge::{Commands, Feed},
    store::Store,
};

/// What this page keeps while it is open.
pub struct State;

impl State {
    pub fn new(_window: &mut Window, _cx: &mut Context<AppView>) -> Self {
        Self
    }
}

/// The realtime streams this page needs while it is open.
pub fn feeds(#[allow(unused_variables)] store: &Store) -> Vec<Feed> {
    vec![]
}

/// What to load when the page opens.
pub fn on_enter(#[allow(unused_variables)] commands: &Commands) {
    [Data::Proxies, Data::ProxyProviders, Data::Configs]
        .into_iter()
        .for_each(|data: Data| commands.send(Command::Refresh(data)));
}

pub fn render(
    _state: &mut State,
    _store: &Store,
    _commands: &Commands,
    _window: &mut Window,
    _cx: &Context<AppView>,
) -> AnyElement {
    super::placeholder(
        rust_i18n::t!("nav.proxies").into(),
        rust_i18n::t!("page.not_ready").into(),
    )
}
