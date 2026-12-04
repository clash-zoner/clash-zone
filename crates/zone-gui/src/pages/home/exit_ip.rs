//! The exit IP card: where the proxy's traffic leaves from. It looks itself up once the core
//! answers, again every few minutes while Home is the open page, and whenever asked.

use std::time::Duration;

use gpui_kit::{
    App, Context, Div, Stateful, Task,
    assets::IconName,
    base::TestSupportExt as _,
    component::{
        ActiveTheme as _, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
    },
    div,
    prelude::*,
};
use rust_i18n::t;
use zone_core::IpInfo;

use super::card::{card, heading};
use crate::{
    app::{AppView, Page},
    bridge::{Command, Commands},
    store::Store,
};

/// How often the card looks the exit IP up on its own.
const REFRESH_EVERY: Duration = Duration::from_secs(5 * 60);
/// A lookup tries four providers for up to eight seconds each; after this the wait ends even if
/// no answer came, so the refresh button never stays busy for good.
const GIVE_UP_AFTER: Duration = Duration::from_secs(40);

/// Whether a lookup is out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lookup {
    Idle,
    /// Sent when the store had counted `answers` exit-IP answers and `cores` core replacements;
    /// waiting for one more answer. A replaced core's answer is dropped, so a change of core ends
    /// the wait too.
    Waiting {
        answers: u32,
        cores: u32,
    },
}

/// Whether the lookup that opens the card has been made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Opening {
    Pending,
    Done,
}

/// What the card keeps while Home exists.
pub(super) struct State {
    lookup: Lookup,
    opening: Opening,
    /// Ends the wait for an answer that never comes.
    give_up: Option<Task<()>>,
    /// Looks up again every few minutes.
    _every: Task<()>,
}

impl State {
    pub(super) fn new(cx: &mut Context<AppView>) -> Self {
        let every = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(REFRESH_EVERY).await;
                let alive = this.update(cx, |view, cx| {
                    let store = view.store.read(cx);
                    if view.page == Page::Home
                        && store.core_running()
                        && store
                            .reported_settings()
                            .is_some_and(|settings| settings.ui.show_exit_ip)
                    {
                        ask(view, cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        Self {
            lookup: Lookup::Idle,
            opening: Opening::Pending,
            give_up: None,
            _every: every,
        }
    }

    /// Ask the worker for the exit IP and show the card as busy until an answer arrives.
    pub(super) fn look_up(&mut self, store: &Store, commands: &Commands, cx: &Context<AppView>) {
        self.lookup = Lookup::Waiting {
            answers: store.ip_answers,
            cores: store.core_replacements,
        };
        self.give_up = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(GIVE_UP_AFTER).await;
            let _ = this.update(cx, |view, cx| {
                view.pages
                    .home
                    .iter_mut()
                    .for_each(|home| home.exit_ip.lookup = Lookup::Idle);
                cx.notify();
            });
        }));
        commands.send(Command::LookupIp);
    }

    /// Take in what the store now holds: end the wait once its answer arrived, and make the
    /// opening lookup as soon as the core is up and the settings are known, unless an address is
    /// already known or the user turned the lookup off.
    pub(super) fn sync(&mut self, store: &Store, commands: &Commands, cx: &Context<AppView>) {
        match self.lookup {
            Lookup::Waiting { answers, cores }
                if answers != store.ip_answers || cores != store.core_replacements =>
            {
                self.lookup = Lookup::Idle;
                self.give_up = None;
            }
            Lookup::Waiting { .. } | Lookup::Idle => {}
        }
        match (
            self.opening,
            store.core_running()
                && store
                    .reported_settings()
                    .is_some_and(|settings| settings.ui.show_exit_ip),
            store.ip.is_some(),
        ) {
            (Opening::Pending, true, false) => {
                self.opening = Opening::Done;
                self.look_up(store, commands, cx);
            }
            (Opening::Pending, true, true) => self.opening = Opening::Done,
            (Opening::Pending, false, _) | (Opening::Done, _, _) => {}
        }
    }
}

/// Look the exit IP up for Home's card, as the refresh button and the timer do.
fn ask(view: &mut AppView, cx: &mut Context<AppView>) {
    view.pages.home.iter_mut().for_each(|home| {
        home.exit_ip
            .look_up(view.store.read(cx), &view.commands, cx)
    });
    cx.notify();
}

/// The address with where it is and who runs the network, or why the lookup failed.
fn found(info: &IpInfo, cx: &App) -> Div {
    let place = [&info.city, &info.region, &info.country]
        .into_iter()
        .flatten()
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    let network = match (info.asn, &info.org) {
        (Some(asn), Some(org)) => format!("AS{asn} · {org}"),
        (Some(asn), None) => format!("AS{asn}"),
        (None, Some(org)) => org.clone(),
        (None, None) => String::new(),
    };
    let line = |id: &'static str, text: String| {
        div()
            .id(id)
            .test_support()
            .accessibility_id(id)
            .aria_label(text.clone())
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(text)
    };
    div()
        .v_flex()
        .gap_1()
        .child(
            div()
                .id("home-ip-address")
                .test_support()
                .accessibility_id("home-ip-address")
                .aria_label(info.ip.clone())
                .text_xl()
                .child(info.ip.clone()),
        )
        .children((!place.is_empty()).then(|| line("home-ip-location", place)))
        .children((!network.is_empty()).then(|| line("home-ip-network", network)))
}

pub(super) fn exit_ip(state: &State, store: &Store, cx: &Context<AppView>) -> Stateful<Div> {
    let body = match &store.ip {
        Some(Ok(info)) => found(info, cx),
        Some(Err(reason)) => {
            let text = t!("home.ip_failed", reason = reason).into_owned();
            div().child(
                div()
                    .id("home-ip-error")
                    .test_support()
                    .accessibility_id("home-ip-error")
                    .aria_label(text.clone())
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .line_clamp(3)
                    .child(text),
            )
        }
        None => div().child(
            div()
                .id("home-ip-empty")
                .test_support()
                .accessibility_id("home-ip-empty")
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(t!("home.ip_empty").to_string()),
        ),
    };
    card("home-ip", cx)
        .child(
            div()
                .h_flex()
                .items_center()
                .justify_between()
                .child(heading(t!("home.ip").into()))
                .child(
                    Button::new("home-ip-refresh")
                        .ghost()
                        .small()
                        .icon(IconName::RefreshCw)
                        .tooltip(t!("home.ip_refresh"))
                        .loading(matches!(state.lookup, Lookup::Waiting { .. }))
                        .on_click(cx.listener(|view, _, _, cx| ask(view, cx))),
                ),
        )
        .child(body)
}
