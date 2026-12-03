//! The pages, one module each, all with the same shape:
//!
//! - `State`: what the page keeps while it is open (inputs, tables, scroll positions), built by
//!   `State::new` on the first visit. Heavy pages are dropped when left.
//! - `feeds(store)`: the realtime streams the page needs while it is open.
//! - `on_enter(commands)`: the refreshes to request when the page opens.
//! - `render(state, store, commands, window, cx)`: draw from the store; send commands to act.

pub mod connections;
pub mod home;
pub mod logs;
pub mod profiles;
pub mod proxies;
pub mod rules;
pub mod settings;
pub mod unlock;

use gpui_kit::{
    Div, IntoElement, Role, SharedString, Stateful,
    base::{ObservedElement, TestSupportExt as _},
    div,
    prelude::*,
};

/// The page heading every page starts with.
pub fn title(text: impl Into<SharedString>) -> ObservedElement<Stateful<Div>> {
    let text = text.into();
    div()
        .id("page-title")
        .test_support()
        .accessibility_id("page-title")
        .role(Role::Heading)
        .aria_label(text.clone())
        .text_xl()
        .child(text)
}

/// Each page's open state; `None` until visited, or after a heavy page was left.
#[derive(Default)]
pub struct PageStates {
    pub home: Option<home::State>,
    pub proxies: Option<proxies::State>,
    pub profiles: Option<profiles::State>,
    pub connections: Option<connections::State>,
    pub logs: Option<logs::State>,
    pub rules: Option<rules::State>,
    pub unlock: Option<unlock::State>,
    pub settings: Option<settings::State>,
}

/// A page body before its module draws more: the title and a line of text.
pub fn placeholder(heading: SharedString, body: SharedString) -> gpui_kit::AnyElement {
    div()
        .flex()
        .flex_col()
        .gap_4()
        .p_6()
        .child(title(heading))
        .child(body)
        .into_any_element()
}
