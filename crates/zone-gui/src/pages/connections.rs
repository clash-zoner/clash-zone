//! Connections: live connections, filtering, closing.
//!
//! A snapshot arrives about once a second. The page turns it into rows (with each connection's
//! speed from the snapshot before), filters them and hands them to the kit's table through a
//! [`table::Shared`]; the table sorts them and keeps the user's columns.

mod columns;
mod detail;
mod rows;
mod table;
mod time;

use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use gpui_kit::{
    AnyElement, Context, Entity, Role, SharedString, Subscription, Task, Window,
    base::TestSupportExt as _,
    component::{
        ActiveTheme as _, Selectable as _, Sizable as _, StyledExt as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputEvent, InputState},
        menu::{DropdownMenu as _, PopupMenuItem},
        table::{DataTable, TableEvent, TableState},
    },
    div,
    prelude::*,
    px,
};
use rust_i18n::t;

use self::{
    columns::Layout,
    rows::{Filter, Totals, Transport},
    table::{ConnectionsTable, Shared},
};
use crate::{
    app::AppView,
    bridge::{Command, Commands, Data, Feed},
    format,
    store::{Startup, Store},
};

/// How long the columns must stand still before they are saved, so a drag saves once.
const SAVE_DELAY: Duration = Duration::from_millis(800);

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
    built: Option<Built>,
    /// Bumped by everything that changes which rows there are, other than a new snapshot.
    revision: u32,
    restore: Restore,
    /// The wait before the columns are saved; replacing it starts the wait over.
    save: Option<Task<()>>,
    _subscriptions: [Subscription; 2],
}

impl State {
    pub fn new(window: &mut Window, cx: &mut Context<AppView>) -> Self {
        let shared = Rc::new(RefCell::new(Shared::default()));
        let owner = cx.entity().downgrade();
        let table = cx.new(|cx| {
            TableState::new(
                ConnectionsTable::new(Rc::clone(&shared), Layout::standard(), owner),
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
                        detail::open(view, &id, window, cx);
                    }
                }
                TableEvent::ColumnWidthsChanged(widths) => {
                    table.update(cx, |table, _| {
                        table
                            .delegate_mut()
                            .edit_layout(|layout| layout.resize(widths));
                    });
                    save_later(view, cx);
                }
                TableEvent::MoveColumn(..) => save_later(view, cx),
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
            built: None,
            revision: 0,
            restore: Restore::Pending,
            save: None,
            _subscriptions: [table_events, filter_events],
        }
    }

    /// Rebuild the table's rows when a snapshot arrived or the filters changed.
    fn sync(&mut self, store: &Store, cx: &gpui_kit::App) {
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
        if self.built.map(|built| built.received) != Some(key.received) {
            self.before = self.latest.replace(rows::totals(snapshot));
        }
        let filter = Filter {
            text: self.filter.read(cx).value().to_lowercase(),
            transport: self.transport,
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs() as i64);
        self.shared
            .borrow_mut()
            .replace(rows::build(snapshot, self.before.as_ref(), now, &filter));
        self.built = Some(key);
    }
}

/// Run `edit` on the open page's state, then redraw.
fn change(view: &mut AppView, cx: &mut Context<AppView>, edit: impl FnOnce(&mut State)) {
    if let Some(state) = view.pages.connections.as_mut() {
        edit(state);
        cx.notify();
    }
}

/// Save the columns once they have stood still for [`SAVE_DELAY`], with the rest of the settings
/// as the store has them. Nothing is saved before the worker has reported settings, so defaults
/// never overwrite the user's.
fn save_later(view: &mut AppView, cx: &mut Context<AppView>) {
    if let Some(state) = view.pages.connections.as_mut() {
        state.save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            _ = this.update(cx, |view, cx| {
                let Some(state) = view.pages.connections.as_ref() else {
                    return;
                };
                let columns = state.table.read(cx).delegate().layout().preferences();
                let store = view.store.read(cx);
                match (
                    &store.startup,
                    store.settings.ui.connection_columns == columns,
                ) {
                    (Startup::Ready, false) => {
                        let mut settings = store.settings.clone();
                        settings.ui.connection_columns = columns;
                        view.commands
                            .send(Command::SaveSettings(Box::new(settings)));
                    }
                    (Startup::Ready, true) | (Startup::Starting | Startup::Failed(_), _) => {}
                }
            });
        }));
    }
}

/// The realtime streams this page needs while it is open.
pub fn feeds(_store: &Store) -> Vec<Feed> {
    vec![Feed::Connections]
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
                                save_later(view, cx);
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

    div()
        .size_full()
        .v_flex()
        .gap_3()
        .p_6()
        .child(super::title(t!("nav.connections")))
        .child(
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
                .child(columns_menu)
                .child(div().flex_1())
                .children(store.stale.contains(&Feed::Connections).then(|| {
                    summary(
                        "connections-stale",
                        t!("connections.reconnecting").to_string(),
                    )
                }))
                .child(summary("connections-count", count))
                .child(summary("connections-totals", totals))
                .child(close_all),
        )
        .child(div().flex_1().min_h_0().child(DataTable::new(&state.table)))
        .into_any_element()
}
