//! The connections page's Closed tab: the latest connections that closed, as the statistics feed
//! reports them, in a table of their own.

use std::{cell::RefCell, rc::Rc};

use gpui_kit::{
    App, Context, Entity, Subscription, Window,
    component::table::{TableEvent, TableState},
    prelude::*,
};

use super::{
    columns::{Col, Layout},
    detail,
    rows::{self, Filter},
    table::{ConnectionsTable, Mode, Shared},
};
use crate::{app::AppView, store::Store};

/// What the rows were built from, so a redraw that changed nothing keeps them.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Built {
    /// How many closed connections there were, the oldest kept and the latest. The list only
    /// grows at the end and loses its oldest once full, and no id is in it twice: any change
    /// changes one of these.
    closed: (usize, Option<String>, Option<String>),
    filter: Filter,
    /// The ages count from now, which a second later is another now.
    now: i64,
}

pub struct Closed {
    pub table: Entity<TableState<ConnectionsTable>>,
    shared: Rc<RefCell<Shared>>,
    built: Option<Built>,
    _subscription: Subscription,
}

impl Closed {
    pub fn new(window: &mut Window, cx: &mut Context<AppView>) -> Self {
        let shared = Rc::new(RefCell::new(Shared::default()));
        let owner = cx.entity().downgrade();
        // A closed connection has no speed any more.
        let mut layout = Layout::standard();
        [Col::UploadSpeed, Col::DownloadSpeed]
            .into_iter()
            .for_each(|col| layout.toggle(col));
        let table = cx.new(|cx| {
            TableState::new(
                ConnectionsTable::new(Mode::Closed, Rc::clone(&shared), layout, owner),
                window,
                cx,
            )
            .col_selectable(false)
        });
        let subscription = cx.subscribe_in(
            &table,
            window,
            |view, table, event: &TableEvent, window, cx| match event {
                TableEvent::DoubleClickedRow(row_ix) => {
                    if let Some(id) = table.read(cx).delegate().id_at(*row_ix) {
                        detail::open(view, &id, Mode::Closed, window, cx);
                    }
                }
                TableEvent::ColumnWidthsChanged(widths) => table.update(cx, |table, _| {
                    table
                        .delegate_mut()
                        .edit_layout(|layout| layout.resize(widths))
                }),
                TableEvent::MoveColumn(..)
                | TableEvent::SelectRow(_)
                | TableEvent::SelectColumn(_)
                | TableEvent::SelectCell(..)
                | TableEvent::DoubleClickedCell(..)
                | TableEvent::RightClickedRow(_)
                | TableEvent::RightClickedCell(..)
                | TableEvent::ClearSelection => {}
            },
        );
        Self {
            table,
            shared,
            built: None,
            _subscription: subscription,
        }
    }

    /// Rebuild the rows when the closed connections, the filters or the second changed.
    pub fn sync(&mut self, store: &Store, filter: Filter, now: i64, _: &App) {
        let closed = store
            .stats
            .as_ref()
            .map_or(&[][..], |report| report.closed.as_slice());
        let built = Built {
            closed: (
                closed.len(),
                closed.first().map(|closed| closed.connection.id.clone()),
                closed.last().map(|closed| closed.connection.id.clone()),
            ),
            filter,
            now,
        };
        if self.built.as_ref() != Some(&built) {
            self.shared
                .borrow_mut()
                .replace(rows::closed(closed, now, &built.filter));
            self.built = Some(built);
        }
    }
}
