//! Settings: core, TUN, network, subscriptions, backup, traffic statistics, appearance, start at login, shortcuts and
//! about, grouped into subpages. The page shows one subpage at a time, the one picked in the
//! sidebar's settings menu ([`Subpage`]). The controls of every section live as long as the
//! page's state, so a subpage picked again shows them as they were left.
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
mod sections;
mod shortcuts;
mod statistics;
mod subscriptions;
mod tun;
mod widgets;

use std::rc::Rc;

use gpui_kit::{
    AnyElement, Context, SharedString, Subscription, Window,
    component::{
        ActiveTheme as _, StyledExt as _,
        scroll::ScrollableElement as _,
        tab::{Tab, TabBar},
    },
    div,
    prelude::*,
};
use rust_i18n::t;
use zone_core::{Settings, SidebarLayout};

pub use self::{mihomo::download_offer, sections::Subpage};
use self::{
    sections::Section,
    widgets::{Binder, Fill},
};
use crate::{
    app::AppView,
    bridge::{Command, Commands, Data, Feed},
    store::Store,
};

/// What this page keeps while it is open: the subpage it shows, its controls, and the settings
/// they were last filled from.
pub struct State {
    pub subpage: Subpage,
    mihomo: mihomo::Controls,
    tun: tun::Controls,
    network: network::Controls,
    subscriptions: subscriptions::Controls,
    appearance: appearance::Controls,
    shortcuts: shortcuts::Controls,
    backup: backup::Controls,
    statistics: statistics::Controls,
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
        let statistics = statistics::Controls::new(&mut binder);
        Self {
            subpage: Subpage::default(),
            mihomo,
            tun,
            network,
            subscriptions,
            appearance,
            shortcuts,
            backup,
            statistics,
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
    let subpage = state.subpage;
    let shown_sections = subpage.sections();
    let cards = shown_sections.iter().filter_map(|section| {
        let card = match section {
            Section::Core => Some(mihomo::render(&state.mihomo, shown, store, cx)),
            Section::Tun => Some(tun::render(&state.tun, shown, cx)),
            Section::Network => Some(network::render(&state.network, store, cx)),
            Section::Subscriptions => Some(subscriptions::render(&state.subscriptions, cx)),
            Section::Backup => Some(backup::render(&state.backup, store, cx)),
            Section::Statistics => Some(statistics::render(&state.statistics, shown, cx)),
            Section::Appearance => Some(appearance::render(&state.appearance, shown, cx)),
            Section::Login => login::render(store, cx),
            Section::Shortcuts => Some(shortcuts::render(&state.shortcuts, cx)),
            Section::About => Some(about::render(store, cx)),
        }?;
        // A subpage of one section is titled with it; on one of more each card has a heading.
        Some(match shown_sections.len() {
            1 => card,
            _ => div()
                .v_flex()
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .font_medium()
                        .text_color(cx.theme().muted_foreground)
                        .child(section.title()),
                )
                .child(card)
                .into_any_element(),
        })
    });
    // The unfolded sidebar lists the subpages under its gear, and the page is titled with the one
    // shown. The folded one has no room for them: the page is titled settings, and its tabs pick
    // the subpage.
    let (title, tabs) = match store.settings.ui.sidebar {
        SidebarLayout::Expanded => (subpage.title(), None),
        SidebarLayout::Collapsed => (t!("nav.settings").to_string(), Some(tabs(subpage, cx))),
    };
    // Each subpage keeps its own scroll position.
    div()
        .id(SharedString::from(format!(
            "settings-page-{}",
            subpage.id()
        )))
        .size_full()
        .overflow_y_scrollbar()
        .child(
            div()
                .v_flex()
                .gap_6()
                .p_6()
                .child(super::title(title))
                .children(tabs)
                .children(cards),
        )
        .into_any_element()
}

/// The subpages as tabs, `shown` the one selected.
fn tabs(shown: Subpage, cx: &Context<AppView>) -> TabBar {
    TabBar::new("settings-tabs")
        .underline()
        .selected_index(
            Subpage::ALL
                .iter()
                .position(|subpage| *subpage == shown)
                .unwrap_or_default(),
        )
        .children(Subpage::ALL.map(|subpage| Tab::new().label(subpage.title())))
        .on_click(cx.listener(|view, index: &usize, window, cx| {
            if let Some(subpage) = Subpage::ALL.get(*index) {
                view.open_settings(*subpage, window, cx);
            }
        }))
}
