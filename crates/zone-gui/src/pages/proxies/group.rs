//! A group's header and its member cards.

use gpui_kit::{
    AnyElement, Context, IntoElement, Role, SharedString,
    assets::IconName,
    base::TestSupportExt as _,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _, button::Button, spinner::Spinner,
    },
    div,
    prelude::*,
    px,
};
use mihomo_client::ProxyKind;
use rust_i18n::t;

use super::layout::{CARD_HEIGHT, Fold, GAP, GROUP_ROW};
use crate::{
    app::AppView,
    bridge::{Command, DelayTarget},
    store::{DelayState, Store},
};

/// How a proxy type is written; protocol and group names are not translated.
pub(super) const fn kind_label(kind: ProxyKind) -> &'static str {
    match kind {
        ProxyKind::Direct => "Direct",
        ProxyKind::Reject => "Reject",
        ProxyKind::RejectDrop => "RejectDrop",
        ProxyKind::Compatible => "Compatible",
        ProxyKind::Pass => "Pass",
        ProxyKind::PassRule => "PassRule",
        ProxyKind::Dns => "Dns",
        ProxyKind::Shadowsocks => "Shadowsocks",
        ProxyKind::ShadowsocksR => "ShadowsocksR",
        ProxyKind::Snell => "Snell",
        ProxyKind::Socks5 => "Socks5",
        ProxyKind::Http => "Http",
        ProxyKind::Vmess => "Vmess",
        ProxyKind::Vless => "Vless",
        ProxyKind::Trojan => "Trojan",
        ProxyKind::Hysteria => "Hysteria",
        ProxyKind::Hysteria2 => "Hysteria2",
        ProxyKind::WireGuard => "WireGuard",
        ProxyKind::Tuic => "Tuic",
        ProxyKind::Ssh => "Ssh",
        ProxyKind::Mieru => "Mieru",
        ProxyKind::AnyTLS => "AnyTLS",
        ProxyKind::Selector => "Selector",
        ProxyKind::UrlTest => "URLTest",
        ProxyKind::Fallback => "Fallback",
        ProxyKind::LoadBalance => "LoadBalance",
        ProxyKind::Relay => "Relay",
        ProxyKind::Other => "Other",
    }
}

/// Test every member of `group`: show them as being tested, then ask the worker.
pub(super) fn test_group(view: &mut AppView, group: &str, cx: &mut Context<AppView>) {
    let members = view
        .store
        .read(cx)
        .proxies
        .get(group)
        .map(|group| group.all.clone())
        .unwrap_or_default();
    view.store.update(cx, |store, cx| {
        store.mark_testing(members.clone());
        cx.notify();
    });
    view.commands.send(Command::TestDelay(DelayTarget::Group {
        group: group.to_owned(),
        members,
    }));
}

/// A group's header: its name, type, current member and size, with the actions on the group.
pub(super) fn header(
    store: &Store,
    name: &str,
    shown: usize,
    fold: Fold,
    cx: &Context<AppView>,
) -> AnyElement {
    let Some(group) = store.proxies.get(name) else {
        return div().into_any_element();
    };
    let theme = cx.theme();
    let (kind, total) = (kind_label(group.kind), group.all.len());
    let count = match shown == total {
        true => total.to_string(),
        false => format!("{shown} / {total}"),
    };
    let now = group.now.clone().unwrap_or_else(|| "—".to_owned());
    let summary = t!(
        "proxies.group_summary",
        name = name,
        kind = kind,
        now = now,
        count = count
    );
    let expanded = matches!(fold, Fold::Expanded);
    let id = SharedString::from(format!("group-{name}"));
    let toggle = {
        let name = name.to_owned();
        cx.listener(move |view, _, _, cx| {
            view.pages.proxies.iter_mut().for_each(|state| {
                state.folds.insert(name.clone(), fold.flipped());
            });
            cx.notify();
        })
    };
    let test = {
        let name = name.to_owned();
        cx.listener(move |view, _, _, cx| test_group(view, &name, cx))
    };
    let unfix = (matches!(group.kind, ProxyKind::UrlTest | ProxyKind::Fallback)
        && group.fixed.is_some())
    .then(|| {
        let name = name.to_owned();
        let id = SharedString::from(format!("unfix-{name}"));
        Button::new(id.clone())
            .accessibility_id(id)
            .small()
            .label(t!("proxies.unfix"))
            .on_click(cx.listener(move |view, _, _, _| {
                view.commands.send(Command::Unfix(name.clone()));
            }))
    });
    let test_id = SharedString::from(format!("test-group-{name}"));
    div()
        .w_full()
        .h(px(GROUP_ROW))
        .px_6()
        .pt_3()
        .pb_2()
        .child(
            div()
                .h_flex()
                .size_full()
                .items_center()
                .gap_3()
                .border_b_1()
                .border_color(theme.border)
                .child(
                    div()
                        .id(id.clone())
                        .test_support()
                        .accessibility_id(id)
                        .role(Role::Button)
                        .aria_label(summary.to_string())
                        .aria_expanded(expanded)
                        .h_flex()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .items_center()
                        .gap_2()
                        .cursor_pointer()
                        .child(
                            Icon::new(match expanded {
                                true => IconName::ChevronDown,
                                false => IconName::ChevronRight,
                            })
                            .size_4()
                            .text_color(theme.muted_foreground),
                        )
                        .child(div().font_medium().truncate().child(name.to_owned()))
                        .child(
                            div()
                                .flex_shrink_0()
                                .px_2()
                                .py(px(2.))
                                .rounded_md()
                                .text_xs()
                                .border_1()
                                .border_color(theme.border)
                                .child(kind),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_sm()
                                .text_color(theme.muted_foreground)
                                .child(t!("proxies.now", name = now).to_string()),
                        )
                        .on_click(toggle),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(count),
                )
                .children(unfix)
                .child(
                    Button::new(test_id.clone())
                        .accessibility_id(test_id)
                        .small()
                        .icon(IconName::Zap)
                        .label(t!("proxies.test_group"))
                        .on_click(test),
                ),
        )
        .into_any_element()
}

/// One row of `members` cards, padded with blanks to `columns` so the cards keep their width.
pub(super) fn members(
    store: &Store,
    group: &str,
    members: &[String],
    columns: usize,
    cx: &Context<AppView>,
) -> AnyElement {
    let Some(parent) = store.proxies.get(group) else {
        return div().into_any_element();
    };
    div()
        .w_full()
        .h_flex()
        .items_start()
        .gap(px(GAP))
        .px_6()
        .children(
            members
                .iter()
                .map(|member| card(store, parent, member, cx).into_any_element()),
        )
        .children((members.len()..columns).map(|_| div().flex_1().min_w_0()))
        .into_any_element()
}

/// A member of `group`: its name and type, and the delay of its last test. Clicking the card
/// selects it when the group is a selector; clicking the delay tests it alone.
fn card(
    store: &Store,
    group: &mihomo_client::Proxy,
    member: &str,
    cx: &Context<AppView>,
) -> impl IntoElement {
    let theme = cx.theme();
    let selectable = matches!(group.kind, ProxyKind::Selector);
    let selected = group.now.as_deref() == Some(member);
    let kind = store
        .proxies
        .get(member)
        .map(|proxy| kind_label(proxy.kind))
        .unwrap_or_default();
    let (card_id, delay_id) = (
        SharedString::from(format!("member-{}/{member}", group.name)),
        SharedString::from(format!("delay-{}/{member}", group.name)),
    );
    let (label, badge): (SharedString, AnyElement) =
        match store.delay(member, jiff::Timestamp::now()) {
            Some(DelayState::Testing) => (
                t!("proxies.testing").into(),
                Spinner::new().xsmall().into_any_element(),
            ),
            Some(DelayState::Measured(ms)) => {
                let color = match ms {
                    0..=300 => theme.success,
                    301..=800 => theme.warning,
                    801..=u16::MAX => theme.danger,
                };
                let text: SharedString = t!("proxies.delay_ms", ms = ms).into();
                (
                    text.clone(),
                    div().text_color(color).child(text).into_any_element(),
                )
            }
            Some(DelayState::Failed) => {
                let text: SharedString = t!("proxies.timeout").into();
                (
                    text.clone(),
                    div()
                        .text_color(theme.danger)
                        .child(text)
                        .into_any_element(),
                )
            }
            None => (
                t!("proxies.untested").into(),
                Icon::new(IconName::Zap)
                    .size_3()
                    .text_color(theme.muted_foreground)
                    .into_any_element(),
            ),
        };
    let test = {
        let member = member.to_owned();
        cx.listener(move |view, _, _, cx| {
            view.store.update(cx, |store, cx| {
                store.mark_testing([member.clone()]);
                cx.notify();
            });
            view.commands
                .send(Command::TestDelay(DelayTarget::Proxy(member.clone())));
        })
    };
    let (hover, badge_hover) = (theme.accent, theme.muted);
    div()
        .h_flex()
        .flex_1()
        .min_w_0()
        .h(px(CARD_HEIGHT))
        .items_center()
        .rounded_lg()
        .border_1()
        .border_color(match selected {
            true => theme.primary,
            false => theme.border,
        })
        .bg(match selected {
            true => theme.accent,
            false => theme.background,
        })
        .child(
            div()
                .id(card_id.clone())
                .test_support()
                .accessibility_id(card_id)
                .role(Role::ListBoxOption)
                .aria_label(member.to_owned())
                .aria_selected(selected)
                .v_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .justify_center()
                .px_3()
                .child(div().truncate().text_sm().child(member.to_owned()))
                .child(
                    div()
                        .truncate()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(kind),
                )
                .when(selectable, |zone| {
                    let (group, member) = (group.name.clone(), member.to_owned());
                    zone.cursor_pointer()
                        .hover(move |style| style.bg(hover))
                        .on_click(cx.listener(move |view, _, _, _| {
                            view.commands.send(Command::Select {
                                group: group.clone(),
                                member: member.clone(),
                            });
                        }))
                }),
        )
        .child(
            div()
                .id(delay_id.clone())
                .test_support()
                .accessibility_id(delay_id)
                .role(Role::Button)
                .aria_label(label)
                .h_flex()
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .min_w(px(56.))
                .h(px(28.))
                .mr_2()
                .px_2()
                .rounded_md()
                .text_xs()
                .cursor_pointer()
                .hover(move |style| style.bg(badge_hover))
                .child(badge)
                .on_click(test),
        )
}
