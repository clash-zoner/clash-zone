//! Unlock: which streaming and AI services work by the core's routing, or through a chosen node.

use std::{collections::HashMap, time::Duration};

use gpui_kit::{
    AnyElement, App, Context, Role, SharedString, Task, Window,
    base::TestSupportExt as _,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        menu::{DropdownMenu as _, PopupMenuItem},
        tag::Tag,
    },
    div,
    prelude::*,
    px,
};
use jiff::tz::TimeZone;
use rust_i18n::t;
use zone_core::{UNLOCK_GROUP, UnlockCheckResult, UnlockRoute, UnlockService, UnlockStatus};

use crate::{
    app::AppView,
    bridge::{Command, Commands, Data, Feed},
    format,
    store::Store,
};

/// The runner gives each check 25 seconds; a check that failed outright is answered by a notice
/// only, so after this the rows stop waiting and can be checked again.
const GIVE_UP_AFTER: Duration = Duration::from_secs(30);

/// The route the checks take: a chosen node only while the core has the unlock group, as a core
/// that runs a config the app did not build may not.
fn effective(route: UnlockRoute, store: &Store) -> UnlockRoute {
    match (route, store.proxies.contains_key(UNLOCK_GROUP)) {
        (UnlockRoute::ChosenNode, true) => UnlockRoute::ChosenNode,
        (UnlockRoute::ChosenNode, false) | (UnlockRoute::CoreRouting, _) => {
            UnlockRoute::CoreRouting
        }
    }
}

/// The control that picks how the checks leave the core: by the core's own routing, as the
/// user's traffic does, or through one node whatever the mode and rules say. A node is selected
/// in the hidden unlock group, which only the checks' listener uses, so the user's own groups
/// and traffic stay as they are.
///
/// A selection takes effect at once, also for requests of checks still running, so the control
/// is disabled while a check runs: one result never mixes two nodes. The worker counts its
/// running checks and refuses the selection meanwhile; the page also waits for the checks it
/// asked for, which the worker may not have started yet.
fn through(
    state: &State,
    store: &Store,
    commands: &Commands,
    cx: &Context<AppView>,
) -> impl IntoElement + use<> {
    let route = effective(state.route, store);
    let group = store.proxies.get(UNLOCK_GROUP);
    let now = group.and_then(|group| group.now.clone());
    let members = group.map(|group| group.all.clone()).unwrap_or_default();
    let core_routing = t!("unlock.core_routing").to_string();
    let shown = match (route, &now) {
        (UnlockRoute::ChosenNode, Some(node)) => node.clone(),
        (UnlockRoute::ChosenNode, None) | (UnlockRoute::CoreRouting, _) => core_routing.clone(),
    };
    let label = t!("unlock.through", route = shown).to_string();
    let (commands, owner) = (commands.clone(), cx.entity().downgrade());
    Button::new("unlock-through")
        .small()
        .label(label)
        .disabled(!state.pending.is_empty() || store.unlock_checks > 0)
        .dropdown_menu(move |menu, _, _| {
            let entry = |id: String, text: String| {
                let (id, text) = (SharedString::from(id), SharedString::from(text));
                PopupMenuItem::element(move |_, _| {
                    div()
                        .id(id.clone())
                        .test_support()
                        .accessibility_id(id.clone())
                        .role(Role::Label)
                        .aria_label(text.clone())
                        .child(text.clone())
                })
            };
            let choose = |chosen: UnlockRoute| {
                let owner = owner.clone();
                move |cx: &mut App| {
                    let _ = owner.update(cx, |view, cx| {
                        view.pages
                            .unlock
                            .iter_mut()
                            .for_each(|unlock| unlock.route = chosen);
                        cx.notify();
                    });
                }
            };
            let core = choose(UnlockRoute::CoreRouting);
            let menu = menu.min_w(px(220.)).max_h(px(360.)).scrollable(true).item(
                entry("unlock-route-core".into(), core_routing.clone())
                    .checked(route == UnlockRoute::CoreRouting)
                    .on_click(move |_, _, cx| core(cx)),
            );
            let menu = match members.is_empty() {
                true => menu,
                false => menu.separator(),
            };
            members.iter().fold(menu, |menu, member| {
                let select = Command::Select {
                    group: UNLOCK_GROUP.to_owned(),
                    member: member.clone(),
                };
                let (commands, node) = (commands.clone(), choose(UnlockRoute::ChosenNode));
                menu.item(
                    entry(format!("unlock-through-{member}"), member.clone())
                        .checked(route == UnlockRoute::ChosenNode && now.as_ref() == Some(member))
                        .on_click(move |_, _, cx| {
                            commands.send(select.clone());
                            node(cx);
                        }),
                )
            })
        })
}

/// What this page keeps while it is open.
pub struct State {
    /// Checks asked for and not answered yet, with the result each service had at that time: a
    /// check is answered once its stored result is not that one any more.
    pending: HashMap<UnlockService, Option<UnlockCheckResult>>,
    /// The store's count of core replacements when the checks were asked for. A replaced core's
    /// answers are dropped, so the checks stop waiting once it changes.
    asked_of: u32,
    /// Ends the wait for answers that never come.
    give_up: Option<Task<()>>,
    /// How the checks leave the core, as picked in the menu.
    route: UnlockRoute,
}

impl State {
    pub fn new(_window: &mut Window, _cx: &mut Context<AppView>) -> Self {
        Self {
            pending: HashMap::new(),
            asked_of: 0,
            give_up: None,
            route: UnlockRoute::default(),
        }
    }

    /// Ask the worker to check `services` and show them as busy until their results arrive.
    fn check(
        &mut self,
        services: Vec<UnlockService>,
        store: &Store,
        commands: &Commands,
        cx: &Context<AppView>,
    ) {
        services.iter().for_each(|service| {
            let before = store
                .unlock
                .iter()
                .find(|result| result.service == *service)
                .cloned();
            self.pending.insert(*service, before);
        });
        self.asked_of = store.core_replacements;
        self.give_up = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(GIVE_UP_AFTER).await;
            let _ = this.update(cx, |view, cx| {
                view.pages
                    .unlock
                    .iter_mut()
                    .for_each(|unlock| unlock.pending.clear());
                cx.notify();
            });
        }));
        commands.send(Command::CheckUnlock {
            services,
            route: effective(self.route, store),
        });
    }
}

/// The realtime streams this page needs while it is open.
pub fn feeds(_store: &Store) -> Vec<Feed> {
    vec![]
}

/// What to load when the page opens: the results the last checks left behind.
pub fn on_enter(commands: &Commands) {
    commands.send(Command::Refresh(Data::Unlock));
}

pub fn render(
    state: &mut State,
    store: &Store,
    commands: &Commands,
    _window: &mut Window,
    cx: &Context<AppView>,
) -> AnyElement {
    match store.core_replacements == state.asked_of {
        true => state.pending.retain(|service, before| {
            store
                .unlock
                .iter()
                .find(|result| result.service == *service)
                == before.as_ref()
        }),
        // The core the checks went through was replaced, and their answers are dropped.
        false => state.pending.clear(),
    }
    if state.pending.is_empty() {
        state.give_up = None;
    }
    let zone = TimeZone::system();
    let running = store.core_running();
    let rows = UnlockService::ALL
        .into_iter()
        .enumerate()
        .map(|(index, service)| {
            let (slug, name) = match service {
                UnlockService::Netflix => ("netflix", t!("unlock.netflix")),
                UnlockService::DisneyPlus => ("disney-plus", t!("unlock.disney_plus")),
                UnlockService::YoutubePremium => ("youtube-premium", t!("unlock.youtube_premium")),
                UnlockService::Spotify => ("spotify", t!("unlock.spotify")),
                UnlockService::ChatGpt => ("chatgpt", t!("unlock.chatgpt")),
                UnlockService::Gemini => ("gemini", t!("unlock.gemini")),
                UnlockService::PrimeVideo => ("prime-video", t!("unlock.prime_video")),
                UnlockService::TikTok => ("tiktok", t!("unlock.tiktok")),
                UnlockService::BilibiliHk => ("bilibili-hk", t!("unlock.bilibili_hk")),
                UnlockService::BilibiliTw => ("bilibili-tw", t!("unlock.bilibili_tw")),
            };
            let result = store.unlock.iter().find(|result| result.service == service);
            let status_id = SharedString::from(format!("unlock-status-{slug}"));
            let tag = |tag: Tag, text: SharedString| {
                div()
                    .id(status_id.clone())
                    .test_support()
                    .accessibility_id(status_id.clone())
                    .aria_label(text.clone())
                    .child(tag.small().child(text))
            };
            let status = match result.map(|result| &result.status) {
                Some(UnlockStatus::Unlocked {
                    region: Some(region),
                }) => tag(
                    Tag::success(),
                    t!("unlock.unlocked_in", region = region).into(),
                ),
                Some(UnlockStatus::Unlocked { region: None }) => {
                    tag(Tag::success(), t!("unlock.unlocked").into())
                }
                Some(UnlockStatus::Partial {
                    region: Some(region),
                }) => tag(
                    Tag::warning(),
                    t!("unlock.partial_in", region = region).into(),
                ),
                Some(UnlockStatus::Partial { region: None }) => {
                    tag(Tag::warning(), t!("unlock.partial").into())
                }
                Some(UnlockStatus::Blocked) => tag(Tag::danger(), t!("unlock.blocked").into()),
                Some(UnlockStatus::Unavailable(_)) => {
                    tag(Tag::secondary(), t!("unlock.unavailable").into())
                }
                None => tag(Tag::secondary().outline(), t!("unlock.not_checked").into()),
            };
            let reason = match result.map(|result| &result.status) {
                Some(UnlockStatus::Unavailable(reason)) => Some(reason.clone()),
                Some(
                    UnlockStatus::Unlocked { .. }
                    | UnlockStatus::Partial { .. }
                    | UnlockStatus::Blocked,
                )
                | None => None,
            };
            let checked = result.map(|result| {
                t!(
                    "unlock.checked_at",
                    time = format::date_time(result.checked_at, &zone)
                )
                .into_owned()
            });
            let busy = state.pending.contains_key(&service);
            let row = div()
                .h_flex()
                .items_center()
                .gap_3()
                .px_4()
                .py_3()
                .child(
                    div()
                        .v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_sm().child(name.to_string()))
                        .children(reason.map(|reason| {
                            div()
                                .id(SharedString::from(format!("unlock-reason-{slug}")))
                                .test_support()
                                .accessibility_id(format!("unlock-reason-{slug}"))
                                .aria_label(reason.clone())
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(reason)
                        })),
                )
                .child(status)
                .child(
                    div()
                        .id(SharedString::from(format!("unlock-time-{slug}")))
                        .test_support()
                        .accessibility_id(format!("unlock-time-{slug}"))
                        .aria_label(checked.clone().unwrap_or_default())
                        .w_40()
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .children(checked),
                )
                .child(
                    Button::new(SharedString::from(format!("unlock-check-{slug}")))
                        .small()
                        .label(t!("unlock.check"))
                        .loading(busy)
                        .disabled(!running)
                        .on_click(cx.listener(move |view, _, _, cx| {
                            if let Some(unlock) = view.pages.unlock.as_mut() {
                                unlock.check(
                                    vec![service],
                                    view.store.read(cx),
                                    &view.commands,
                                    cx,
                                );
                            }
                            cx.notify();
                        })),
                );
            match index {
                0 => row,
                _ => row.border_t_1().border_color(cx.theme().border),
            }
        });
    div()
        .id("unlock")
        .size_full()
        .overflow_y_scroll()
        .child(
            div()
                .v_flex()
                .gap_4()
                .p_6()
                .child(super::title(t!("nav.unlock")))
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .justify_between()
                        .gap_4()
                        .child(
                            div()
                                .v_flex()
                                .min_w_0()
                                .gap_1()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(t!("unlock.hint").to_string())
                                .children((!running).then(|| t!("unlock.core_off").to_string())),
                        )
                        .child(through(state, store, commands, cx))
                        .child(
                            Button::new("unlock-check-all")
                                .primary()
                                .label(t!("unlock.check_all"))
                                .loading(!state.pending.is_empty())
                                .disabled(!running)
                                .on_click(cx.listener(|view, _, _, cx| {
                                    if let Some(unlock) = view.pages.unlock.as_mut() {
                                        unlock.check(
                                            UnlockService::ALL.to_vec(),
                                            view.store.read(cx),
                                            &view.commands,
                                            cx,
                                        );
                                    }
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    div()
                        .v_flex()
                        .rounded_xl()
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().muted)
                        .overflow_hidden()
                        .children(rows),
                ),
        )
        .into_any_element()
}
