//! Current rates, session totals and the chart of the last minutes.

use gpui_kit::{
    App, Context, Div, SharedString, Stateful,
    base::TestSupportExt as _,
    component::{
        ActiveTheme as _, Selectable as _, Sizable as _, StyledExt as _,
        button::{Button, ButtonGroup},
        chart::AreaChart,
    },
    div,
    prelude::*,
    px,
};
use mihomo_client::Traffic;
use rust_i18n::t;

use super::{
    State,
    card::{UNKNOWN, card, heading},
};
use crate::{app::AppView, format, store::Store};

/// How much history the chart shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Range {
    Minute,
    FiveMinutes,
    TenMinutes,
}

impl Range {
    const ALL: [Self; 3] = [Self::Minute, Self::FiveMinutes, Self::TenMinutes];

    /// The traffic stream delivers one sample a second.
    const fn samples(self) -> usize {
        match self {
            Self::Minute => 60,
            Self::FiveMinutes => 5 * 60,
            Self::TenMinutes => 10 * 60,
        }
    }
}

/// One point of the chart: how long ago it was, and its two rates in bytes per second.
struct Sample {
    seconds_ago: usize,
    up: f64,
    down: f64,
}

/// One direction's current rate with what has moved this session; a test finds each by its id.
fn direction(
    label: SharedString,
    (rate_id, rate): (&'static str, String),
    (total_id, total): (&'static str, String),
    cx: &App,
) -> Div {
    div()
        .v_flex()
        .min_w(px(160.))
        .gap_1()
        .child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(label),
        )
        .child(
            div()
                .id(rate_id)
                .test_support()
                .accessibility_id(rate_id)
                .aria_label(rate.clone())
                .text_xl()
                .child(rate),
        )
        .child(
            div()
                .id(total_id)
                .test_support()
                .accessibility_id(total_id)
                .aria_label(total.clone())
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(total),
        )
}

pub(super) fn traffic(range: Range, store: &Store, cx: &Context<AppView>) -> Stateful<Div> {
    let latest = store.traffic.back().copied();
    let rate = |pick: fn(&Traffic) -> u64| {
        latest
            .as_ref()
            .map_or_else(|| UNKNOWN.to_owned(), |sample| format::rate(pick(sample)))
    };
    let total = |pick: fn(&Traffic) -> u64| {
        latest.as_ref().map_or_else(
            || UNKNOWN.to_owned(),
            |sample| t!("home.traffic_total", total = format::bytes(pick(sample))).into_owned(),
        )
    };
    let skipped = store.traffic.len().saturating_sub(range.samples());
    let shown = store.traffic.len() - skipped;
    let samples: Vec<Sample> = store
        .traffic
        .iter()
        .skip(skipped)
        .enumerate()
        .map(|(index, sample)| Sample {
            seconds_ago: shown - 1 - index,
            up: sample.up as f64,
            down: sample.down as f64,
        })
        .collect();
    let selector = ButtonGroup::new("home-range").children(Range::ALL.map(|option| {
        let (id, label): (&'static str, SharedString) = match option {
            Range::Minute => ("home-range-1", t!("home.range_1").into()),
            Range::FiveMinutes => ("home-range-5", t!("home.range_5").into()),
            Range::TenMinutes => ("home-range-10", t!("home.range_10").into()),
        };
        Button::new(id)
            .small()
            .label(label)
            .selected(option == range)
            .on_click(cx.listener(move |view, _, _, cx| {
                view.pages
                    .home
                    .iter_mut()
                    .for_each(|home: &mut State| home.range = option);
                cx.notify();
            }))
    }));
    let plot = match samples.len() {
        0 | 1 => div()
            .id("home-traffic-waiting")
            .test_support()
            .accessibility_id("home-traffic-waiting")
            .h(px(180.))
            .flex()
            .items_center()
            .justify_center()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(t!("home.traffic_waiting").to_string())
            .into_any_element(),
        _ => div()
            .h(px(180.))
            .w_full()
            .child(
                AreaChart::new(samples)
                    .id("home-traffic-chart")
                    .appear(false)
                    .x(|sample: &Sample| sample.seconds_ago.to_string())
                    .y(|sample: &Sample| sample.down)
                    .stroke(cx.theme().primary)
                    .fill(cx.theme().primary.opacity(0.25))
                    .name(t!("home.traffic_download"))
                    .linear()
                    .y(|sample: &Sample| sample.up)
                    .stroke(cx.theme().success)
                    .fill(cx.theme().success.opacity(0.25))
                    .name(t!("home.traffic_upload"))
                    .linear()
                    .x_axis(false)
                    .y_axis(true)
                    .y_tick_format(|value| format::rate(value as u64))
                    .tooltip_title(|sample: &Sample| {
                        SharedString::from(
                            t!("home.traffic_ago", seconds = sample.seconds_ago).into_owned(),
                        )
                    })
                    .tooltip_value(|_, _, value| format::rate(value as u64).into()),
            )
            .into_any_element(),
    };
    card("home-traffic", cx)
        .child(
            div()
                .h_flex()
                .items_center()
                .justify_between()
                .child(heading(t!("home.traffic").into()))
                .child(selector),
        )
        .child(
            div()
                .h_flex()
                .flex_wrap()
                .gap_x_8()
                .gap_y_2()
                .child(direction(
                    t!("home.traffic_download").into(),
                    ("home-traffic-download", rate(|sample| sample.down)),
                    (
                        "home-traffic-download-total",
                        total(|sample| sample.down_total),
                    ),
                    cx,
                ))
                .child(direction(
                    t!("home.traffic_upload").into(),
                    ("home-traffic-upload", rate(|sample| sample.up)),
                    ("home-traffic-upload-total", total(|sample| sample.up_total)),
                    cx,
                )),
        )
        .child(plot)
}
