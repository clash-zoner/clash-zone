//! The connections page's Statistics tab: what moved over today, a week or a month, by program,
//! host, device, proxy or rule, busiest first.

use gpui_kit::{
    AnyElement, Context, SharedString,
    base::TestSupportExt as _,
    component::{
        ActiveTheme as _, Selectable as _, Sizable as _, StyledExt as _,
        button::{Button, ButtonGroup},
        progress::Progress,
        scroll::ScrollableElement as _,
    },
    div,
    prelude::*,
    px,
};
use rust_i18n::t;
use zone_core::{Dimension, Keep, Range, Ranked, Tally};

use crate::{app::AppView, bridge::Feed, format, store::Store};

/// The most keys the list names; the rest add up in one row.
const SHOWN: usize = 200;

/// What the tab shows; kept while the page is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct View {
    range: Range,
    dimension: Dimension,
}

impl Default for View {
    fn default() -> Self {
        Self {
            range: Range::Today,
            dimension: Dimension::Host,
        }
    }
}

/// Run `edit` on the open page's view of the statistics, then redraw.
fn change(view: &mut AppView, cx: &mut Context<AppView>, edit: impl FnOnce(&mut View)) {
    if let Some(state) = view.pages.connections.as_mut() {
        edit(&mut state.statistics);
        cx.notify();
    }
}

fn bytes(tally: Tally) -> u64 {
    tally.upload.saturating_add(tally.download)
}

pub fn render(shown: View, store: &Store, cx: &Context<AppView>) -> AnyElement {
    // A range longer than the days kept would show those days alone: it is left out, and one
    // picked before the retention was shortened shows as the longest that is kept.
    let kept = |range: Range| match (range, store.settings.core.stats.keep) {
        (Range::Month, Keep::Week) => false,
        (Range::Today | Range::Week, _)
        | (Range::Month, Keep::Month | Keep::Quarter | Keep::Year) => true,
    };
    let range = match kept(shown.range) {
        true => shown.range,
        false => Range::Week,
    };
    let ranges = [
        (Range::Today, "stats-range-today", t!("stats.range_today")),
        (Range::Week, "stats-range-week", t!("stats.range_week")),
        (Range::Month, "stats-range-month", t!("stats.range_month")),
    ]
    .into_iter()
    .filter(|(option, _, _)| kept(*option))
    .map(|(option, id, label)| {
        Button::new(id)
            .accessibility_id(id)
            .xsmall()
            .label(label)
            .selected(range == option)
            .on_click(
                cx.listener(move |view, _, _, cx| change(view, cx, |shown| shown.range = option)),
            )
    });
    let dimensions = Dimension::ALL.map(|dimension| {
        let (id, label): (&str, SharedString) = match dimension {
            Dimension::Process => ("stats-dim-process", t!("stats.dim_process").into()),
            Dimension::Host => ("stats-dim-host", t!("stats.dim_host").into()),
            Dimension::Source => ("stats-dim-source", t!("stats.dim_source").into()),
            Dimension::Proxy => ("stats-dim-proxy", t!("stats.dim_proxy").into()),
            Dimension::Rule => ("stats-dim-rule", t!("stats.dim_rule").into()),
        };
        Button::new(id)
            .accessibility_id(id)
            .xsmall()
            .label(label)
            .selected(shown.dimension == dimension)
            .on_click(cx.listener(move |view, _, _, cx| {
                change(view, cx, |shown| shown.dimension = dimension)
            }))
    });
    let ranked = store
        .stats
        .as_ref()
        .map(|report| report.top(range, shown.dimension, SHOWN))
        .unwrap_or_default();
    let note = |id: &'static str, text: SharedString| {
        div()
            .id(id)
            .test_support()
            .accessibility_id(id)
            .aria_label(text.clone())
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(text)
    };
    let summary = note(
        "stats-summary",
        t!(
            "stats.summary",
            download = format::bytes(ranked.total.download),
            upload = format::bytes(ranked.total.upload),
            count = ranked.total.connections
        )
        .into(),
    );
    let off =
        (!store.settings.core.stats.enable).then(|| note("stats-off", t!("stats.off").into()));
    let stale = store
        .stale
        .contains(&Feed::Stats)
        .then(|| note("stats-stale", t!("connections.reconnecting").into()));
    let unattributed = (bytes(ranked.unattributed) > 0).then(|| {
        note(
            "stats-unattributed",
            t!(
                "stats.unattributed",
                bytes = format::bytes(bytes(ranked.unattributed))
            )
            .into(),
        )
    });
    div()
        .size_full()
        .v_flex()
        .gap_3()
        .child(
            div()
                .h_flex()
                .flex_wrap()
                .items_center()
                .gap_3()
                .child(ButtonGroup::new("stats-ranges").children(ranges))
                .child(ButtonGroup::new("stats-dimensions").children(dimensions))
                .child(div().flex_1())
                .child(summary),
        )
        .children(off)
        .children(stale)
        .children(unattributed)
        .child(list(&ranked, cx))
        .into_any_element()
}

/// The ranked keys, then what the rest moved, each with its share of the busiest.
fn list(ranked: &Ranked, cx: &Context<AppView>) -> AnyElement {
    let rows: Vec<(SharedString, Tally)> = ranked
        .rows
        .iter()
        .map(|(key, tally)| {
            let key: SharedString = match key.is_empty() {
                true => t!("stats.unknown").into(),
                false => key.clone().into(),
            };
            (key, *tally)
        })
        .chain((ranked.other != Tally::default()).then(|| (t!("stats.other").into(), ranked.other)))
        .collect();
    let busiest = rows
        .iter()
        .map(|(_, tally)| bytes(*tally))
        .max()
        .unwrap_or(1)
        .max(1);
    // With nothing listed but traffic counted, the line on unattributed bytes says it all.
    let body = match (rows.is_empty(), ranked.total == Tally::default()) {
        (true, false) => Vec::new(),
        (true, true) => vec![
            div()
                .id("stats-empty")
                .test_support()
                .accessibility_id("stats-empty")
                .p_6()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(t!("stats.empty").to_string())
                .into_any_element(),
        ],
        // Each row has an id of its own, so the observed one inside has a path of its own: tests read
        // the rows by the same id, one per row.
        (false, _) => rows
            .into_iter()
            .enumerate()
            .map(|(index, (key, tally))| {
                let share = bytes(tally) as f32 / busiest as f32;
                let row = div()
                    .id("stats-row")
                    .test_support()
                    .accessibility_id("stats-row")
                    .aria_label(SharedString::from(format!(
                        "{key} ↓ {} ↑ {} Σ {} · {}",
                        format::bytes(tally.download),
                        format::bytes(tally.upload),
                        format::bytes(bytes(tally)),
                        tally.connections
                    )))
                    .h_flex()
                    .items_center()
                    .gap_4()
                    .px_3()
                    .py_1p5()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .text_sm()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(160.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(key),
                    )
                    .child(
                        Progress::new(SharedString::from(format!("stats-share-{index}")))
                            .value(share * 100.)
                            .w(px(120.)),
                    )
                    .child(
                        div()
                            .w(px(90.))
                            .text_right()
                            .child(format!("↓ {}", format::bytes(tally.download))),
                    )
                    .child(
                        div()
                            .w(px(90.))
                            .text_right()
                            .child(format!("↑ {}", format::bytes(tally.upload))),
                    )
                    .child(
                        div()
                            .w(px(90.))
                            .text_right()
                            .font_medium()
                            .child(format!("Σ {}", format::bytes(bytes(tally)))),
                    )
                    .child(
                        div()
                            .w(px(60.))
                            .text_right()
                            .text_color(cx.theme().muted_foreground)
                            .child(tally.connections.to_string()),
                    );
                div()
                    .id(("stats-item", index))
                    .child(row)
                    .into_any_element()
            })
            .collect(),
    };
    // Rows keep room for their names in a narrow window and scroll sideways there. The content is
    // as tall as its rows, not stretched to the view, so the list scrolls down to the last one.
    div()
        .id("stats-list")
        .flex()
        .items_start()
        .flex_1()
        .min_h_0()
        .overflow_scrollbar()
        .child(
            div()
                .id("stats-rows")
                .test_support()
                .accessibility_id("stats-rows")
                .flex_shrink_0()
                .w_full()
                .min_w(px(640.))
                .v_flex()
                .children(body),
        )
        .into_any_element()
}
