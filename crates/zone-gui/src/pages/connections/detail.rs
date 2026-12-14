//! The sheet with everything mihomo knows about one connection, and the way to close it.

use gpui_kit::{
    Context, SharedString, Window,
    base::TestSupportExt as _,
    component::{
        ActiveTheme as _, StyledExt as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
    },
    div,
    prelude::*,
    px,
};
use rust_i18n::t;

use super::{rows, table::Mode};
use crate::{app::AppView, bridge::Command, format};

/// Open the sheet for the connection with this id, from the table of `mode`: an open one as it is
/// in the latest snapshot, which it can be closed from, or a closed one as it was last seen. Nothing
/// happens for one that table no longer has.
pub fn open(
    view: &mut AppView,
    id: &str,
    mode: Mode,
    window: &mut Window,
    cx: &mut Context<AppView>,
) {
    let store = view.store.read(cx);
    let found = match mode {
        Mode::Live => store
            .connections
            .as_ref()
            .and_then(|snapshot| rows::find(snapshot, id)),
        Mode::Closed => store
            .stats
            .iter()
            .flat_map(|report| &report.closed)
            .find(|closed| closed.connection.id == id)
            .map(|closed| &closed.connection),
    };
    let Some(connection) = found.cloned() else {
        return;
    };
    let commands = view.commands.clone();
    window.open_sheet(cx, move |sheet, _, cx| {
        let metadata = &connection.metadata;
        let destination = format!("{}:{}", metadata.destination_ip, metadata.destination_port);
        let source = format!("{}:{}", metadata.source_ip, metadata.source_port);
        let fields = [
            ("host", metadata.host.clone()),
            ("destination", destination),
            ("remote_destination", metadata.remote_destination.clone()),
            ("source", source),
            ("network", metadata.network.to_uppercase()),
            ("type", metadata.kind.clone()),
            ("inbound", metadata.inbound_name.clone()),
            ("process", metadata.process.clone()),
            ("process_path", metadata.process_path.clone()),
            ("dns_mode", metadata.dns_mode.clone()),
            ("rule", connection.rule.clone()),
            ("payload", connection.rule_payload.clone()),
            ("chains", connection.chain_label()),
            (
                "start",
                connection
                    .start
                    .get(..19)
                    .unwrap_or(&connection.start)
                    .replace('T', " "),
            ),
            ("upload", format::bytes(connection.upload)),
            ("download", format::bytes(connection.download)),
            ("id", connection.id.clone()),
        ];
        let rows = fields
            .into_iter()
            .filter(|(_, value)| !value.is_empty())
            .map(|(key, value)| {
                let id = SharedString::from(format!("detail-{key}"));
                let name_key = format!("connections.detail.{key}");
                let name = t!(&name_key).to_string();
                div()
                    .id(id.clone())
                    .test_support()
                    .accessibility_id(id)
                    .aria_label(SharedString::from(value.clone()))
                    .h_flex()
                    .items_start()
                    .gap_3()
                    .text_sm()
                    .child(
                        div()
                            .w(px(120.))
                            .flex_shrink_0()
                            .text_color(cx.theme().muted_foreground)
                            .child(name),
                    )
                    .child(div().flex_1().min_w_0().child(value))
            })
            .collect::<Vec<_>>();
        let (closing, id) = (commands.clone(), connection.id.clone());
        let sheet = sheet
            .title(t!("connections.details").to_string())
            .size(px(460.))
            .child(
                div()
                    .id("connection-detail")
                    .v_flex()
                    .gap_2()
                    .children(rows),
            );
        match mode {
            Mode::Closed => sheet,
            Mode::Live => sheet.footer(
                div().h_flex().justify_end().p_3().child(
                    Button::new("connection-close")
                        .accessibility_id("connection-close")
                        .primary()
                        .label(t!("connections.close"))
                        .on_click(move |_, window, cx| {
                            closing.send(Command::CloseConnection(id.clone()));
                            window.close_sheet(cx);
                        }),
                ),
            ),
        }
    });
}
