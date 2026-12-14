//! The connections table: the kit's table over rows the page keeps current, with the columns the
//! user arranged.
//!
//! The page draws with `&Context`, which cannot update the table's entity, so the rows live in
//! a [`Shared`] both sides hold: the page replaces them when a snapshot arrives, the delegate
//! reads them as the table draws, and sorting reorders them in place.

use std::{cell::RefCell, rc::Rc};

use gpui_kit::{
    App, Context, IntoElement, Role, SharedString, WeakEntity, Window,
    base::TestSupportExt as _,
    component::{
        ActiveTheme as _,
        menu::{PopupMenu, PopupMenuItem},
        table::{Column, ColumnSort, TableDelegate, TableState},
    },
    div,
    prelude::*,
    px,
};
use rust_i18n::t;

use super::{
    columns::{Col, Direction, Layout, Slot, Sort, sort_rows},
    rows::Row,
    time,
};
use crate::{app::AppView, bridge::Command, format};

/// The rows in the order the table shows them, and how they are sorted.
#[derive(Default)]
pub struct Shared {
    rows: Vec<Row>,
    sort: Option<Sort>,
}

impl Shared {
    /// Show these rows, in the order the table is sorted by.
    pub fn replace(&mut self, rows: Vec<Row>) {
        self.rows = rows;
        sort_rows(&mut self.rows, self.sort);
    }
}

/// Which connections a table lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// The open ones: they can be closed, and their age is since they started.
    Live,
    /// The latest that closed: the age column says how long ago.
    Closed,
}

pub struct ConnectionsTable {
    mode: Mode,
    shared: Rc<RefCell<Shared>>,
    layout: Layout,
    /// The shown columns of `layout`, which the table counts its columns by.
    shown: Vec<Slot>,
    owner: WeakEntity<AppView>,
}

impl ConnectionsTable {
    pub fn new(
        mode: Mode,
        shared: Rc<RefCell<Shared>>,
        layout: Layout,
        owner: WeakEntity<AppView>,
    ) -> Self {
        Self {
            mode,
            shared,
            shown: layout.visible(),
            layout,
            owner,
        }
    }

    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    /// Change the layout; the table takes the new columns on its next `refresh`.
    pub fn edit_layout(&mut self, edit: impl FnOnce(&mut Layout)) {
        edit(&mut self.layout);
        self.shown = self.layout.visible();
    }

    /// The id of the connection in this row.
    pub fn id_at(&self, row_ix: usize) -> Option<String> {
        self.shared
            .borrow()
            .rows
            .get(row_ix)
            .map(|row| row.id.clone())
    }

    /// What a cell says, and the column it is in.
    fn text_at(&self, row_ix: usize, col_ix: usize) -> Option<(Col, SharedString)> {
        let col = self.shown.get(col_ix)?.col;
        let shared = self.shared.borrow();
        let row = shared.rows.get(row_ix)?;
        let text = match col {
            Col::Host => row.host.clone(),
            Col::Network => row.network.clone(),
            Col::Kind => row.kind.clone(),
            Col::Chains => row.chains.clone(),
            Col::Rule => row.rule.clone(),
            Col::Upload => format::bytes(row.upload).into(),
            Col::Download => format::bytes(row.download).into(),
            Col::UploadSpeed => format::rate(row.upload_speed).into(),
            Col::DownloadSpeed => format::rate(row.download_speed).into(),
            Col::Age => time::age(row.age).into(),
        };
        Some((col, text))
    }
}

impl TableDelegate for ConnectionsTable {
    fn columns_count(&self, _: &App) -> usize {
        self.shown.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.shared.borrow().rows.len()
    }

    fn column(&self, col_ix: usize, _: &App) -> Column {
        let Some(slot) = self.shown.get(col_ix) else {
            return Column::new("", "");
        };
        let name_key = match (self.mode, slot.col) {
            (Mode::Closed, Col::Age) => "connections.col.ended".to_owned(),
            (Mode::Live | Mode::Closed, col) => format!("connections.col.{}", col.key()),
        };
        let column = Column::new(slot.col.key(), t!(&name_key).to_string())
            .width(slot.width)
            .min_width(px(60.))
            .sort(match self.shared.borrow().sort {
                Some(Sort {
                    col,
                    direction: Direction::Ascending,
                }) if col == slot.col => ColumnSort::Ascending,
                Some(Sort {
                    col,
                    direction: Direction::Descending,
                }) if col == slot.col => ColumnSort::Descending,
                Some(_) | None => ColumnSort::Default,
            });
        match slot.col.numeric() {
            true => column.text_right(),
            false => column,
        }
    }

    fn perform_sort(
        &mut self,
        col_ix: usize,
        sort: ColumnSort,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) {
        let col = self.shown.get(col_ix).map(|slot| slot.col);
        let sort = match (col, sort) {
            (Some(col), ColumnSort::Ascending) => Some(Sort {
                col,
                direction: Direction::Ascending,
            }),
            (Some(col), ColumnSort::Descending) => Some(Sort {
                col,
                direction: Direction::Descending,
            }),
            (Some(_) | None, ColumnSort::Default)
            | (None, ColumnSort::Ascending | ColumnSort::Descending) => None,
        };
        let mut shared = self.shared.borrow_mut();
        shared.sort = sort;
        sort_rows(&mut shared.rows, sort);
    }

    fn move_column(
        &mut self,
        col_ix: usize,
        to_ix: usize,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) {
        self.edit_layout(|layout| layout.shift(col_ix, to_ix));
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let (col, text) = self
            .text_at(row_ix, col_ix)
            .unwrap_or((Col::Host, SharedString::default()));
        let id = SharedString::from(format!("connection-{}", col.key()));
        div()
            .id(id.clone())
            .test_support()
            .accessibility_id(id)
            .aria_label(text.clone())
            .w_full()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .when(col.numeric(), |cell| cell.text_right())
            .child(text)
    }

    fn cell_label(&self, row_ix: usize, col_ix: usize, _: &App) -> Option<SharedString> {
        self.text_at(row_ix, col_ix).map(|(_, text)| text)
    }

    fn context_menu(
        &mut self,
        row_ix: usize,
        menu: PopupMenu,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> PopupMenu {
        let Some(connection) = self.id_at(row_ix) else {
            return menu;
        };
        let entry = |id: &'static str, label: SharedString| {
            PopupMenuItem::element(move |_, _| {
                div()
                    .id(id)
                    .test_support()
                    .accessibility_id(id)
                    .role(Role::Label)
                    .aria_label(label.clone())
                    .child(label.clone())
            })
        };
        let (details_owner, close_owner, mode) =
            (self.owner.clone(), self.owner.clone(), self.mode);
        let (details_id, close_id) = (connection.clone(), connection);
        let menu = menu.item(
            entry("connection-menu-details", t!("connections.details").into()).on_click(
                move |_, window, cx| {
                    _ = details_owner.update(cx, |view, cx| {
                        super::detail::open(view, &details_id, mode, window, cx);
                    });
                },
            ),
        );
        // A closed connection has nothing left to close.
        match self.mode {
            Mode::Live => menu.item(
                entry("connection-menu-close", t!("connections.close").into()).on_click(
                    move |_, _, cx| {
                        _ = close_owner.update(cx, |view, _| {
                            view.commands
                                .send(Command::CloseConnection(close_id.clone()));
                        });
                    },
                ),
            ),
            Mode::Closed => menu,
        }
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        div()
            .id("connections-empty")
            .test_support()
            .accessibility_id("connections-empty")
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(
                match self.mode {
                    Mode::Live => t!("connections.empty"),
                    Mode::Closed => t!("connections.closed_empty"),
                }
                .to_string(),
            )
    }
}
