//! What the connections, logs and rules tests share: typing into an input, pressing keys, and
//! reading every element that carries one id, such as the rows of a list.

use std::time::Duration;

use gpui_kit::{AppContext as _, ElementId, SharedString, test::TestWindowExt as _};

use super::Ui;

/// Focus the input with this id and type `text` into it.
pub(super) fn type_into(ui: &mut Ui, id: &str, text: &str) {
    ui.click(id);
    ui.cx
        .update_window(ui.window, |_, window, cx| window.input(text, cx))
        .expect("the window closed");
    ui.settle();
}

/// Press a key, such as "backspace", on the focused element.
pub(super) fn press(ui: &mut Ui, key: &str) {
    ui.cx
        .update_window(ui.window, |_, window, cx| window.press(key, cx))
        .expect("the window closed");
    ui.settle();
}

/// The labels of every element with this id in a freshly drawn frame, top to bottom.
pub(super) fn labels(ui: &mut Ui, id: &str) -> Vec<String> {
    let id = SharedString::from(id.to_owned());
    ui.cx
        .update_window(ui.window, |_, window, cx| {
            window.render_frame(cx);
            window
                .find_all(id)
                .into_iter()
                .filter_map(|element| element.label().map(|label| label.to_string()))
                .collect()
        })
        .expect("the window closed")
}

/// Let a wait of this length pass on the test clock, and draw what it leaves.
pub(super) fn wait(ui: &mut Ui, time: Duration) {
    ui.cx.executor().advance_clock(time);
    ui.settle();
}

/// The element with this id inside the table row `row`, double-clicked.
pub(super) fn double_click_in_row(ui: &mut Ui, row: usize, id: &str) {
    let id = SharedString::from(id.to_owned());
    ui.cx
        .update_window(ui.window, |_, window, cx| {
            window.render_frame(cx);
            window.within(("row", row)).double_click(id, cx);
        })
        .expect("the window closed");
    ui.settle();
}

/// The element with this id inside the table row `row`, right-clicked.
pub(super) fn right_click_in_row(ui: &mut Ui, row: usize, id: &str) {
    let id = SharedString::from(id.to_owned());
    ui.cx
        .update_window(ui.window, |_, window, cx| {
            window.render_frame(cx);
            window.within(("row", row)).right_click(id, cx);
        })
        .expect("the window closed");
    ui.settle();
}

/// The labels of the table's column headers, left to right.
pub(super) fn headers(ui: &mut Ui) -> Vec<String> {
    ui.cx
        .update_window(ui.window, |_, window, cx| {
            window.render_frame(cx);
            (0_usize..)
                .map_while(|ix| window.try_find(ElementId::from(("col-header", ix))))
                .filter_map(|header| header.label().map(|label| label.to_string()))
                .collect()
        })
        .expect("the window closed")
}

/// Click the sort icon of the column at this position.
pub(super) fn click_sort(ui: &mut Ui, ix: usize) {
    ui.cx
        .update_window(ui.window, |_, window, cx| {
            window.render_frame(cx);
            window.click(ElementId::from(("icon-sort", ix)), cx);
        })
        .expect("the window closed");
    ui.settle();
}
