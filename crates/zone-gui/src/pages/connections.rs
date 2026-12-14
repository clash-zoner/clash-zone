//! Connections: live connections, filtering, closing; and, on a tab of their own, the latest that
//! closed ([`closed`]).
//!
//! A snapshot arrives about once a second. The page turns it into rows (with each connection's
//! speed from the snapshot before), filters them and hands them to the kit's table through a
//! [`table::Shared`]; the table sorts them and keeps the user's columns.

mod closed;
mod columns;
mod detail;
mod rows;
mod statistics;
mod table;
mod time;

use std::{
    cell::RefCell,
    rc::Rc,
    time::{SystemTime, UNIX_EPOCH},
};

use gpui_kit::{
    AnyElement, Context, Entity, Role, SharedString, Subscription, Window,
    base::TestSupportExt as _,
    component::{
        ActiveTheme as _, Selectable as _, Sizable as _, StyledExt as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputEvent, InputState},
        menu::{DropdownMenu as _, PopupMenuItem},
        tab::{Tab, TabBar},
        table::{DataTable, TableEvent, TableState},
    },
    div,
    prelude::*,
    px,
};
use rust_i18n::t;

use self::{
    closed::Closed,
    columns::Layout,
    rows::{Filter, Totals, Transport},
    table::{ConnectionsTable, Mode, Shared},
};
use crate::{
    app::{AppView, Draft},
    bridge::{Command, Commands, Data, Feed},
    format,
    store::{ConnectionsTab, Store},
};

/// What the rows were built from, so a redraw that changed nothing keeps them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Built {
    received: u64,
    revision: u32,
}

/// Whether the columns saved in settings have been put on the table yet. The page is created
/// before it can see the store, so the first draw does it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Restore {
    Pending,
    Done,
}

/// What this page keeps while it is open.
pub struct State {
    table: Entity<TableState<ConnectionsTable>>,
    shared: Rc<RefCell<Shared>>,
    filter: Entity<InputState>,
    transport: Transport,
    /// The totals of the snapshot before the one the rows come from, and of that one.
    before: Option<Totals>,
    latest: Option<Totals>,
    /// The snapshot `latest` was taken from, by the count of snapshots received.
    sampled: u64,
    built: Option<Built>,
    /// Bumped by everything that changes which rows there are, other than a new snapshot.
    revision: u32,
    restore: Restore,
    closed: Closed,
    statistics: statistics::View,
    _subscriptions: [Subscription; 2],
}

impl State {
    pub fn new(window: &mut Window, cx: &mut Context<AppView>) -> Self {
        let shared = Rc::new(RefCell::new(Shared::default()));
        let owner = cx.entity().downgrade();
        let table = cx.new(|cx| {
            TableState::new(
                ConnectionsTable::new(Mode::Live, Rc::clone(&shared), Layout::standard(), owner),
                window,
                cx,
            )
            .col_selectable(false)
        });
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(t!("connections.filter")));
        let table_events = cx.subscribe_in(
            &table,
            window,
            |view, table, event: &TableEvent, window, cx| match event {
                TableEvent::DoubleClickedRow(row_ix) => {
                    if let Some(id) = table.read(cx).delegate().id_at(*row_ix) {
                        detail::open(view, &id, Mode::Live, window, cx);
                    }
                }
                TableEvent::ColumnWidthsChanged(widths) => {
                    table.update(cx, |table, _| {
                        table
                            .delegate_mut()
                            .edit_layout(|layout| layout.resize(widths));
                    });
                    save_columns(view, table, cx);
                }
                TableEvent::MoveColumn(..) => save_columns(view, table, cx),
                TableEvent::SelectRow(_)
                | TableEvent::SelectColumn(_)
                | TableEvent::SelectCell(..)
                | TableEvent::DoubleClickedCell(..)
                | TableEvent::RightClickedRow(_)
                | TableEvent::RightClickedCell(..)
                | TableEvent::ClearSelection => {}
            },
        );
        let filter_events = cx.subscribe_in(&filter, window, |view, _, event, _, cx| match event {
            InputEvent::Change => change(view, cx, |state| state.revision += 1),
            InputEvent::PressEnter { .. } | InputEvent::Focus | InputEvent::Blur => {}
        });
        Self {
            table,
            shared,
            filter,
            transport: Transport::Any,
            before: None,
            latest: None,
            sampled: 0,
            built: None,
            revision: 0,
            restore: Restore::Pending,
            closed: Closed::new(window, cx),
            statistics: statistics::View::default(),
            _subscriptions: [table_events, filter_events],
        }
    }

    /// Rebuild the shown tab's rows when what they come from or the filters changed.
    fn sync(&mut self, store: &Store, cx: &gpui_kit::App) {
        match store.connections_tab {
            ConnectionsTab::Active => self.sync_active(store, cx),
            ConnectionsTab::Closed => {
                let filter = Filter {
                    text: self.filter.read(cx).value().to_lowercase(),
                    transport: self.transport,
                };
                self.closed.sync(store, filter, now(), cx);
            }
            ConnectionsTab::Statistics => {}
        }
    }

    /// Rebuild the open connections' rows when a snapshot arrived or the filters changed.
    fn sync_active(&mut self, store: &Store, cx: &gpui_kit::App) {
        let key = Built {
            received: store.connections_received,
            revision: self.revision,
        };
        let Some(snapshot) = store
            .connections
            .as_ref()
            .filter(|_| self.built != Some(key))
        else {
            return;
        };
        if self.sampled != key.received {
            self.before = self.latest.replace(rows::totals(snapshot));
            self.sampled = key.received;
        }
        let filter = Filter {
            text: self.filter.read(cx).value().to_lowercase(),
            transport: self.transport,
        };
        self.shared.borrow_mut().replace(rows::build(
            snapshot,
            self.before.as_ref(),
            now(),
            &filter,
        ));
        self.built = Some(key);
    }
}

/// Seconds since the epoch.
fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as i64)
}

/// Run `edit` on the open page's state, then redraw.
fn change(view: &mut AppView, cx: &mut Context<AppView>, edit: impl FnOnce(&mut State)) {
    if let Some(state) = view.pages.connections.as_mut() {
        edit(state);
        cx.notify();
    }
}

/// Save the table's columns once they stand still, so a drag saves once.
fn save_columns(
    view: &mut AppView,
    table: &Entity<TableState<ConnectionsTable>>,
    cx: &mut Context<AppView>,
) {
    let columns = table.read(cx).delegate().layout().preferences();
    view.save_later(Draft::ConnectionColumns(columns), cx);
}

/// The realtime streams this page needs while it is open.
pub fn feeds(store: &Store) -> Vec<Feed> {
    match store.connections_tab {
        ConnectionsTab::Active => vec![Feed::Connections],
        ConnectionsTab::Closed | ConnectionsTab::Statistics => vec![Feed::Stats],
    }
}

/// What to load when the page opens.
pub fn on_enter(commands: &Commands) {
    [].into_iter()
        .for_each(|data: Data| commands.send(Command::Refresh(data)));
}

pub fn render(
    state: &mut State,
    store: &Store,
    _commands: &Commands,
    _window: &mut Window,
    cx: &Context<AppView>,
) -> AnyElement {
    state.sync(store, cx);
    if state.restore == Restore::Pending {
        state.restore = Restore::Done;
        let saved = store.settings.ui.connection_columns.clone();
        let table = state.table.clone();
        match saved.is_empty() {
            true => {}
            false => cx
                .spawn(async move |_, cx| {
                    table.update(cx, |table, cx| {
                        table
                            .delegate_mut()
                            .edit_layout(|layout| *layout = Layout::from_preferences(&saved));
                        table.refresh(cx);
                        cx.notify();
                    });
                })
                .detach(),
        }
    }

    let owner = cx.entity().downgrade();
    let slots = state.table.read(cx).delegate().layout().slots().to_vec();
    let columns_menu = Button::new("connection-columns")
        .accessibility_id("connection-columns")
        .label(t!("connections.columns"))
        .dropdown_menu(move |menu, _, _| {
            slots.iter().fold(menu, |menu, slot| {
                let (col, visible, owner) = (slot.col, slot.visible, owner.clone());
                let id = SharedString::from(format!("connection-column-{}", col.key()));
                let label_key = format!("connections.col.{}", col.key());
                let label: SharedString = t!(&label_key).into();
                menu.item(
                    PopupMenuItem::element(move |_, _| {
                        div()
                            .id(id.clone())
                            .test_support()
                            .accessibility_id(id.clone())
                            .role(Role::Label)
                            .aria_label(label.clone())
                            .child(label.clone())
                    })
                    .checked(visible)
                    .on_click(move |_, _, cx| {
                        _ = owner.update(cx, |view, cx| {
                            if let Some(table) = view
                                .pages
                                .connections
                                .as_ref()
                                .map(|state| state.table.clone())
                            {
                                table.update(cx, |table, cx| {
                                    table
                                        .delegate_mut()
                                        .edit_layout(|layout| layout.toggle(col));
                                    table.refresh(cx);
                                    cx.notify();
                                });
                                save_columns(view, &table, cx);
                            }
                        });
                    }),
                )
            })
        });

    let transports = [
        (Transport::Any, "connections-all", t!("connections.all")),
        (Transport::Tcp, "connections-tcp", t!("connections.tcp")),
        (Transport::Udp, "connections-udp", t!("connections.udp")),
    ]
    .map(|(transport, id, label)| {
        Button::new(id)
            .accessibility_id(id)
            .xsmall()
            .label(label)
            .selected(state.transport == transport)
            .toggled(state.transport == transport)
            .on_click(cx.listener(move |view, _, _, cx| {
                change(view, cx, |state| {
                    state.transport = transport;
                    state.revision += 1;
                });
            }))
    });

    let close_all = Button::new("close-all")
        .accessibility_id("close-all")
        .label(t!("connections.close_all"))
        .on_click(cx.listener(|view, _, window, cx| {
            let commands = view.commands.clone();
            window.open_alert_dialog(cx, move |dialog, _, _| {
                let confirmed = commands.clone();
                dialog
                    .title(t!("connections.close_all_title").to_string())
                    .description(t!("connections.close_all_body").to_string())
                    .footer(
                        div()
                            .h_flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                Button::new("close-all-cancel")
                                    .accessibility_id("close-all-cancel")
                                    .label(t!("connections.cancel"))
                                    .on_click(|_, window, cx| window.close_dialog(cx)),
                            )
                            .child(
                                Button::new("close-all-confirm")
                                    .accessibility_id("close-all-confirm")
                                    .primary()
                                    .label(t!("connections.close_all"))
                                    .on_click(move |_, window, cx| {
                                        confirmed.send(Command::CloseAllConnections);
                                        window.close_dialog(cx);
                                    }),
                            ),
                    )
            });
        }));

    let (count, totals) = store.connections.as_ref().map_or_else(
        || (String::new(), String::new()),
        |snapshot| {
            (
                t!("connections.count", count = snapshot.connections.len()).to_string(),
                format!(
                    "↓ {}  ↑ {}",
                    format::bytes(snapshot.download_total),
                    format::bytes(snapshot.upload_total)
                ),
            )
        },
    );
    let summary = |id: &'static str, text: String| {
        div()
            .id(id)
            .test_support()
            .accessibility_id(id)
            .aria_label(SharedString::from(text.clone()))
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(text)
    };

    let shown = store.connections_tab;
    const TABS: [ConnectionsTab; 3] = [
        ConnectionsTab::Active,
        ConnectionsTab::Closed,
        ConnectionsTab::Statistics,
    ];
    let tabs = TabBar::new("connections-tabs")
        .underline()
        .selected_index(
            TABS.iter()
                .position(|tab| *tab == shown)
                .unwrap_or_default(),
        )
        .children(TABS.map(|tab| {
            Tab::new().label(match tab {
                ConnectionsTab::Active => t!("connections.tab_active"),
                ConnectionsTab::Closed => t!("connections.tab_closed"),
                ConnectionsTab::Statistics => t!("connections.tab_statistics"),
            })
        }))
        .on_click(cx.listener(|view, index: &usize, _, cx| {
            // The tab shown, clicked again, changes nothing: its speeds go on.
            let Some(tab) = TABS
                .get(*index)
                .copied()
                .filter(|tab| *tab != view.store.read(cx).connections_tab)
            else {
                return;
            };
            let received = view.store.read(cx).connections_received;
            view.store.update(cx, |store, cx| {
                store.connections_tab = tab;
                cx.notify();
            });
            // Away from Active no snapshots arrive: speeds start again from the next two, not from
            // the snapshot the store still holds, which counts as sampled. The rows are built
            // again, with the filters as they are now.
            change(view, cx, |state| {
                state.before = None;
                state.latest = None;
                state.sampled = received;
                state.built = None;
            });
        }));
    let page = div()
        .size_full()
        .v_flex()
        .gap_3()
        .p_6()
        .child(super::title(t!("nav.connections")))
        .child(tabs);
    // The open connections' own tools, before and after the gap; the closed ones have none.
    let (feed, table, before, after): (_, _, Vec<AnyElement>, Vec<AnyElement>) = match shown {
        ConnectionsTab::Active => (
            Feed::Connections,
            &state.table,
            vec![columns_menu.into_any_element()],
            vec![
                summary("connections-count", count).into_any_element(),
                summary("connections-totals", totals).into_any_element(),
                close_all.into_any_element(),
            ],
        ),
        ConnectionsTab::Closed => (Feed::Stats, &state.closed.table, Vec::new(), Vec::new()),
        ConnectionsTab::Statistics => {
            return page
                .child(statistics::render(state.statistics, store, cx))
                .into_any_element();
        }
    };
    page.child(
        div()
            .h_flex()
            .items_center()
            .gap_3()
            .child(
                div()
                    .id("connections-filter")
                    .test_support()
                    .accessibility_id("connections-filter")
                    .w(px(280.))
                    .child(Input::new(&state.filter)),
            )
            .child(div().h_flex().gap_1().children(transports))
            .children(before)
            .child(div().flex_1())
            .children(store.stale.contains(&feed).then(|| {
                summary(
                    "connections-stale",
                    t!("connections.reconnecting").to_string(),
                )
            }))
            .children(after),
    )
    .child(div().flex_1().min_h_0().child(DataTable::new(table)))
    .into_any_element()
}
