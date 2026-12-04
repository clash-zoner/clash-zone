//! Proxies: groups and their members, selection, delay tests, providers.
//!
//! The page is one virtual list of [`layout::Row`]s (group headers, rows of member cards, the
//! providers section), so a group of thousands of members costs only the rows on screen.

mod group;
mod layout;
mod providers;
mod toolbar;

use std::{collections::HashMap, rc::Rc};

use gpui_kit::{
    AnyElement, Context, Div, Entity, IntoElement, Pixels, SharedString, Size, Subscription,
    Window,
    base::TestSupportExt as _,
    component::{
        ActiveTheme as _, IndexPath, StyledExt as _, VirtualListScrollHandle,
        button::Button,
        input::{InputEvent, InputState},
        scroll::Scrollbar,
        searchable_list::SearchableVec,
        select::{SelectEvent, SelectState},
        v_virtual_list,
    },
    div,
    prelude::*,
    px, size,
};
use layout::{Fold, Query, Row, Sort};
use rust_i18n::t;
use toolbar::SortChoice;
use zone_core::CoreState;

use crate::{
    app::{AppView, Page},
    bridge::{Command, Commands, Data, Feed},
    store::Store,
};

/// The narrowest a member card is drawn.
const CARD_MIN_WIDTH: f32 = 200.;
const MAX_COLUMNS: f32 = 8.;
/// Everything beside the list's rows at window width other than the sidebar: the page's frame,
/// and the rows' own side padding.
const SIDE_SPACE: f32 = 10. + 48.;

/// What this page keeps while it is open.
pub struct State {
    filter: Entity<InputState>,
    sort_select: Entity<SelectState<SearchableVec<SortChoice>>>,
    sort: Sort,
    /// The groups the user folded or unfolded; the others take the default.
    folds: HashMap<String, Fold>,
    providers: Fold,
    /// The rows of the last frame, which the list reads while it draws.
    rows: Rc<Vec<Row>>,
    scroll: VirtualListScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl State {
    pub fn new(window: &mut Window, cx: &mut Context<AppView>) -> Self {
        let filter = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t!("proxies.filter_placeholder").to_string())
        });
        let sort_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(Sort::ALL.map(SortChoice).to_vec()),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
        });
        let subscriptions = vec![
            cx.subscribe(
                &filter,
                |_: &mut AppView, _, event: &InputEvent, cx| match event {
                    InputEvent::Change => cx.notify(),
                    InputEvent::PressEnter { .. } | InputEvent::Focus | InputEvent::Blur => {}
                },
            ),
            cx.subscribe(
                &sort_select,
                |view: &mut AppView, _, event: &SelectEvent<SearchableVec<SortChoice>>, cx| {
                    match event {
                        SelectEvent::Confirm(Some(sort)) => {
                            view.pages
                                .proxies
                                .iter_mut()
                                .for_each(|state| state.sort = *sort);
                            cx.notify();
                        }
                        SelectEvent::Confirm(None) => {}
                    }
                },
            ),
        ];
        Self {
            filter,
            sort_select,
            sort: Sort::default(),
            folds: HashMap::new(),
            providers: Fold::Collapsed,
            rows: Rc::default(),
            scroll: VirtualListScrollHandle::new(),
            _subscriptions: subscriptions,
        }
    }
}

/// The realtime streams this page needs while it is open.
pub fn feeds(_store: &Store) -> Vec<Feed> {
    vec![]
}

/// What to load when the page opens.
pub fn on_enter(commands: &Commands) {
    [Data::Proxies, Data::ProxyProviders, Data::Configs]
        .into_iter()
        .for_each(|data: Data| commands.send(Command::Refresh(data)));
}

/// A centered message with a hint under it.
fn empty(
    id: &'static str,
    message: SharedString,
    hint: SharedString,
    cx: &Context<AppView>,
) -> Div {
    div()
        .v_flex()
        .flex_1()
        .items_center()
        .justify_center()
        .gap_2()
        .child(
            div()
                .id(id)
                .test_support()
                .accessibility_id(id)
                .aria_label(message.clone())
                .text_base()
                .child(message),
        )
        .child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(hint),
        )
}

pub fn render(
    state: &mut State,
    store: &Store,
    _commands: &Commands,
    window: &mut Window,
    cx: &Context<AppView>,
) -> AnyElement {
    let page = div()
        .size_full()
        .v_flex()
        .child(div().px_6().pt_6().child(super::title(t!("nav.proxies"))));
    match store.core_running() {
        false => {
            let hint = match &store.core {
                CoreState::Failed { reason } | CoreState::Restarting { reason, .. } => {
                    reason.clone()
                }
                CoreState::Stopped
                | CoreState::Starting
                | CoreState::Running { .. }
                | CoreState::Attached { .. } => t!("proxies.core_stopped_hint").to_string(),
            };
            page.child(empty(
                "proxies-core-stopped",
                t!("proxies.core_stopped").into(),
                hint.into(),
                cx,
            ))
            .into_any_element()
        }
        true => {
            // As many cards as fit across the window, each at least `CARD_MIN_WIDTH` wide.
            let width: f32 = window.viewport_size().width.into();
            let sides = crate::sidebar::width(store.settings.ui.sidebar) + SIDE_SPACE;
            let columns = ((width - sides + layout::GAP) / (CARD_MIN_WIDTH + layout::GAP))
                .floor()
                .clamp(1., MAX_COLUMNS) as usize;
            let filter = state.filter.read(cx).value().to_string();
            state.rows = Rc::new(layout::rows(
                store,
                &Query {
                    filter: &filter,
                    sort: state.sort,
                    folds: &state.folds,
                    providers: state.providers,
                    columns,
                },
            ));
            let page = page.child(toolbar::toolbar(state, cx));
            match (state.rows.is_empty(), filter.trim().is_empty()) {
                (true, true) => page
                    .child(
                        empty(
                            "proxies-no-groups",
                            t!("proxies.no_groups").into(),
                            t!("proxies.no_groups_hint").into(),
                            cx,
                        )
                        .child(
                            Button::new("open-profiles")
                                .accessibility_id("open-profiles")
                                .label(t!("proxies.open_profiles"))
                                .on_click(cx.listener(|view, _, window, cx| {
                                    view.navigate(Page::Profiles, window, cx)
                                })),
                        ),
                    )
                    .into_any_element(),
                (true, false) => page
                    .child(empty(
                        "proxies-no-match",
                        t!("proxies.no_match").into(),
                        t!("proxies.no_match_hint").into(),
                        cx,
                    ))
                    .into_any_element(),
                (false, _) => {
                    let sizes: Vec<Size<Pixels>> = state
                        .rows
                        .iter()
                        .map(|row| size(px(0.), row.height()))
                        .collect();
                    let list = v_virtual_list(
                        cx.entity(),
                        "proxies-list",
                        Rc::new(sizes),
                        move |view: &mut AppView, range, _, cx| {
                            let rows = view
                                .pages
                                .proxies
                                .as_ref()
                                .map(|state| state.rows.clone())
                                .unwrap_or_default();
                            let store = view.store.read(cx);
                            range
                                .filter_map(|index| rows.get(index))
                                .map(|row| match row {
                                    Row::Group { name, shown, fold } => {
                                        group::header(store, name, *shown, *fold, cx)
                                    }
                                    Row::Members { group, members } => {
                                        group::members(store, group, members, columns, cx)
                                    }
                                    Row::ProvidersHeader { count, fold } => {
                                        providers::header(*count, *fold, cx)
                                    }
                                    Row::Provider(name) => providers::card(store, name, cx),
                                })
                                .collect::<Vec<AnyElement>>()
                        },
                    )
                    .track_scroll(&state.scroll);
                    page.child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .mt_3()
                            .child(list)
                            .child(Scrollbar::vertical(&state.scroll).viewport_from_layout()),
                    )
                    .into_any_element()
                }
            }
        }
    }
}
