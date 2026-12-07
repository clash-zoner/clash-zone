//! The active profile: when it was updated, how much of its plan is used, and when it expires.

use gpui_kit::{
    Context, Div, SharedString, Stateful,
    base::TestSupportExt as _,
    component::{
        ActiveTheme as _, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        progress::Progress,
    },
    div,
    prelude::*,
};
use jiff::tz::TimeZone;
use rust_i18n::t;
use zone_core::{Profile, ProfileSource, SubscriptionUsage};

use super::card::{card, field, heading, hint};
use crate::{
    app::{AppView, Page},
    bridge::{Command, Commands},
    format,
    store::Store,
};

pub(super) fn profile(store: &Store, commands: &Commands, cx: &Context<AppView>) -> Stateful<Div> {
    let active = store
        .active_profile
        .as_ref()
        .and_then(|id| store.profiles.iter().find(|profile| &profile.id == id));
    match active {
        Some(profile) => active_card(profile, commands, cx),
        None => card("home-profile", cx)
            .child(heading(t!("home.profile").into()))
            .child(
                div()
                    .id("home-profile-empty")
                    .test_support()
                    .accessibility_id("home-profile-empty")
                    .aria_label(t!("home.profile_empty"))
                    .v_flex()
                    .gap_1()
                    .child(div().text_sm().child(t!("home.profile_empty").to_string()))
                    .child(hint(t!("home.profile_empty_hint").into(), cx)),
            )
            .child(
                div().h_flex().child(
                    Button::new("home-profile-open")
                        .primary()
                        .label(t!("home.profile_empty_action"))
                        .on_click(cx.listener(|view, _, window, cx| {
                            view.navigate(Page::Profiles, window, cx);
                        })),
                ),
            ),
    }
}

fn active_card(profile: &Profile, commands: &Commands, cx: &Context<AppView>) -> Stateful<Div> {
    let zone = TimeZone::system();
    let updatable = match profile.source {
        ProfileSource::Remote { .. } => true,
        ProfileSource::Local => false,
    };
    let id = profile.id.clone();
    let commands = commands.clone();
    let update = updatable.then(|| {
        Button::new("home-profile-update")
            .label(t!("home.profile_update"))
            .on_click(move |_, _, _| commands.send(Command::UpdateProfile(id.clone())))
    });
    card("home-profile", cx)
        .child(
            div()
                .h_flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(heading(t!("home.profile").into()))
                .child(
                    Button::new("home-profile-open")
                        .link()
                        .small()
                        .label(t!("home.profile_open"))
                        .on_click(cx.listener(|view, _, window, cx| {
                            view.navigate(Page::Profiles, window, cx);
                        })),
                ),
        )
        .child(
            div()
                .id("home-profile-name")
                .test_support()
                .accessibility_id("home-profile-name")
                .aria_label(profile.name.clone())
                .text_lg()
                .child(profile.name.clone()),
        )
        .child(field(
            "home-profile-updated",
            t!("home.profile_updated").into(),
            format::date_time(profile.updated_at, &zone).into(),
            cx,
        ))
        .children(profile.usage.map(|usage| usage_rows(usage, &zone, cx)))
        .children(update.map(|update| div().h_flex().child(update)))
}

/// The plan's traffic with a bar when its size is known, and the expiry date.
fn usage_rows(usage: SubscriptionUsage, zone: &TimeZone, cx: &Context<AppView>) -> Div {
    let used = usage.upload.saturating_add(usage.download);
    let text: SharedString = match usage.total {
        0 => t!("home.profile_used", used = format::bytes(used)).into(),
        total => t!(
            "home.profile_used_of",
            used = format::bytes(used),
            total = format::bytes(total)
        )
        .into(),
    };
    let bar = (usage.total > 0).then(|| {
        Progress::new("home-profile-progress")
            .value((used as f64 / usage.total as f64 * 100.) as f32)
            .accessibility_label(text.clone())
            .color(cx.theme().primary)
    });
    let expiry = usage.expire.map_or_else(
        || t!("home.profile_no_expiry").to_string(),
        |expire| format::date(expire, zone),
    );
    div()
        .v_flex()
        .gap_2()
        .child(field(
            "home-profile-usage",
            t!("home.profile_usage").into(),
            text,
            cx,
        ))
        .children(bar)
        .child(field(
            "home-profile-expiry",
            t!("home.profile_expiry").into(),
            expiry.into(),
            cx,
        ))
}
