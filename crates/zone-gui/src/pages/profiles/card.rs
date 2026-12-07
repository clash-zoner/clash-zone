//! The profile list: one card for each profile, with what it says about the profile, and the
//! empty list's hint.

use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::{
    AnyElement, Context, Div, IntoElement, MouseButton, Render, Role, SharedString, Stateful,
    Window,
    base::{ObservedElement, TestSupportExt as _},
    component::{
        ActiveTheme as _, StyledExt as _,
        progress::Progress,
        tag::{Tag, TagVariant},
    },
    div,
    prelude::*,
    px,
};
use rust_i18n::t;
use zone_core::{Profile, ProfileId, ProfileSource, SubscriptionUsage};

use super::{
    facts::{self, Age},
    interval, menu, order,
};
use crate::{app::AppView, bridge::Command, format, store::Store};

/// A card being dragged: what follows the pointer, and which profile a drop moves.
#[derive(Clone)]
pub struct Dragged {
    id: ProfileId,
    name: SharedString,
}

impl Render for Dragged {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_3()
            .py_1()
            .rounded_full()
            .bg(cx.theme().foreground)
            .text_color(cx.theme().background)
            .text_sm()
            .font_medium()
            .shadow_sm()
            .child(self.name.clone())
    }
}

/// A line of small print on a card, found in tests by `{card}-{part}`.
fn fact(
    card: &str,
    part: &str,
    text: String,
    cx: &Context<AppView>,
) -> ObservedElement<Stateful<Div>> {
    let id = SharedString::from(format!("{card}-{part}"));
    div()
        .id(id.clone())
        .test_support()
        .accessibility_id(id)
        .aria_label(text.clone())
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text)
}

/// A kit tag in a box of its own, found in tests by `{card}-{part}`.
fn tag(
    card: &str,
    part: &str,
    text: String,
    variant: TagVariant,
) -> ObservedElement<Stateful<Div>> {
    let id = SharedString::from(format!("{card}-{part}"));
    div()
        .id(id.clone())
        .test_support()
        .accessibility_id(id)
        .aria_label(text.clone())
        .child(Tag::new().with_variant(variant).child(text))
}

/// How much of the plan is used, and when it ends.
fn usage(card: &str, usage: &SubscriptionUsage, now: u64, cx: &Context<AppView>) -> Div {
    let used = usage.upload.saturating_add(usage.download);
    let (text, percent) = match usage.total {
        0 => (
            t!("profiles.usage_unlimited", used = format::bytes(used)).to_string(),
            None,
        ),
        total => (
            t!(
                "profiles.usage",
                used = format::bytes(used),
                total = format::bytes(total)
            )
            .to_string(),
            Some(used as f32 / total as f32 * 100.),
        ),
    };
    let expiry = usage.expire.map(|expire| match expire <= now {
        true => t!("profiles.expired", date = facts::date(expire)).to_string(),
        false => t!("profiles.expires", date = facts::date(expire)).to_string(),
    });
    div()
        .v_flex()
        .gap_1()
        .children(percent.map(|percent| {
            Progress::new(SharedString::from(format!("{card}-usage-bar")))
                .value(percent)
                .accessibility_label(text.clone())
                .w(px(240.))
        }))
        .child(
            div()
                .h_flex()
                .gap_3()
                .child(fact(card, "usage", text, cx))
                .children(expiry.map(|expiry| fact(card, "expiry", expiry, cx))),
        )
}

/// One profile's card: what it is, where it comes from and how it is doing; a click makes it the
/// active one, a drag onto another card moves it there, and its menu holds the rest.
fn card(
    profile: &Profile,
    active: bool,
    neighbours: (Option<&Profile>, Option<&Profile>),
    now: u64,
    cx: &Context<AppView>,
) -> ObservedElement<Stateful<Div>> {
    let id = SharedString::from(format!("profile-{}", profile.id));
    let kind = match &profile.source {
        ProfileSource::Remote { .. } => t!("profiles.remote"),
        ProfileSource::Local => t!("profiles.local"),
    };
    let age = Age::between(profile.updated_at, now).label();
    let host = match &profile.source {
        ProfileSource::Remote { url, .. } => facts::host(url),
        ProfileSource::Local => None,
    };
    let policy = match &profile.source {
        ProfileSource::Remote { update, .. } => Some(*update),
        ProfileSource::Local => None,
    };
    let remote_usage = match (&profile.source, &profile.usage) {
        (ProfileSource::Remote { .. }, Some(known)) => Some(known),
        (ProfileSource::Remote { .. }, None) | (ProfileSource::Local, _) => None,
    };
    let (activate, dragged_id, dropped_id) = (
        profile.id.clone(),
        Dragged {
            id: profile.id.clone(),
            name: profile.name.clone().into(),
        },
        profile.id.clone(),
    );
    let border = match active {
        true => cx.theme().primary,
        false => cx.theme().border,
    };
    let (hover, primary) = (cx.theme().accent, cx.theme().primary);
    div()
        .id(id.clone())
        .test_support()
        .accessibility_id(id.clone())
        .role(Role::Button)
        .aria_label(profile.name.clone())
        .h_flex()
        .items_center()
        .gap_3()
        .p_3()
        .rounded_lg()
        .border_1()
        .border_color(border)
        .bg(cx.theme().muted)
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .drag_over::<Dragged>(move |style, _, _, _| style.border_color(primary).bg(hover))
        .on_drag(dragged_id, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
        .on_drop(cx.listener(move |view, dragged: &Dragged, _, cx| {
            let current: Vec<ProfileId> = view
                .store
                .read(cx)
                .profiles
                .iter()
                .map(|profile| profile.id.clone())
                .collect();
            let next = order::moved(&current, &dragged.id, &dropped_id);
            match next == current {
                true => {}
                false => view.commands.send(Command::ReorderProfiles(next)),
            }
        }))
        .on_click(cx.listener(move |view, _, _, _| {
            match active {
                true => {}
                false => view
                    .commands
                    .send(Command::ActivateProfile(activate.clone())),
            }
        }))
        .child(
            div()
                .v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_2()
                        .child(div().text_base().font_medium().child(profile.name.clone()))
                        .child(tag(&id, "kind", kind.to_string(), TagVariant::Secondary))
                        .children(active.then(|| {
                            tag(
                                &id,
                                "active",
                                t!("profiles.active").to_string(),
                                TagVariant::Primary,
                            )
                        })),
                )
                .child(
                    div()
                        .h_flex()
                        .gap_3()
                        .children(host.map(|host| fact(&id, "host", host, cx)))
                        .child(fact(
                            &id,
                            "updated",
                            t!("profiles.updated", age = age).to_string(),
                            cx,
                        ))
                        .children(policy.map(|policy| {
                            fact(
                                &id,
                                "interval",
                                t!("profiles.update_policy", interval = interval::label(policy))
                                    .to_string(),
                                cx,
                            )
                        })),
                )
                .children(remote_usage.map(|known| usage(&id, known, now, cx))),
        )
        .child(
            // A press on the menu's button is the menu's, not the card's: no activation, no drag.
            div()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(menu::button(profile, active, neighbours, cx)),
        )
}

/// The cards, top to bottom in the order the profiles are kept in.
pub fn list(store: &Store, cx: &Context<AppView>) -> AnyElement {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or_default();
    let cards = store.profiles.iter().enumerate().map(|(index, profile)| {
        let previous = index
            .checked_sub(1)
            .and_then(|before| store.profiles.get(before));
        let next = store.profiles.get(index + 1);
        card(
            profile,
            store.active_profile.as_ref() == Some(&profile.id),
            (previous, next),
            now,
            cx,
        )
    });
    div()
        .id("profiles-list")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .child(div().v_flex().gap_3().children(cards))
        .into_any_element()
}

/// What the page says while there are no profiles.
pub fn empty(cx: &Context<AppView>) -> AnyElement {
    div()
        .id("profiles-empty")
        .test_support()
        .accessibility_id("profiles-empty")
        .v_flex()
        .items_center()
        .gap_2()
        .py_12()
        .text_color(cx.theme().muted_foreground)
        .child(
            div()
                .text_lg()
                .text_color(cx.theme().foreground)
                .child(t!("profiles.empty.title").to_string()),
        )
        .child(
            div()
                .max_w(px(420.))
                .text_center()
                .text_sm()
                .child(t!("profiles.empty.hint").to_string()),
        )
        .into_any_element()
}
