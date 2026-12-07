//! A group's header and its member cards.

use gpui_kit::{
    AnyElement, Context, IntoElement, Role, SharedString,
    assets::IconName,
    base::TestSupportExt as _,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        list::ListItem,
        tag::Tag,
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
    // The kit's list item brings the hover fill; it is no button, so the fold toggle spells out
    // its role and expanded state. It wraps its children in a block, so they share one row here.
    let fold_toggle = ListItem::new(id.clone())
        .accessibility_id(id)
        .accessibility_label(summary.to_string())
        .role(Role::Button)
        .aria_expanded(expanded)
        .flex_1()
        .min_w_0()
        .h_full()
        .overflow_hidden()
        .cursor_pointer()
        .child(
            div()
                .h_flex()
                .w_full()
                .min_w_0()
                .overflow_hidden()
                .items_center()
                .gap_2()
                .child(
                    Icon::new(match expanded {
                        true => IconName::ChevronDown,
                        false => IconName::ChevronRight,
                    })
                    .size_4()
                    .text_color(theme.muted_foreground),
                )
                .child(div().font_medium().truncate().child(name.to_owned()))
                .child(div().flex_shrink_0().child(Tag::secondary().child(kind)))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(t!("proxies.now", name = now).to_string()),
                ),
        )
        .on_click(toggle);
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
                .child(fold_toggle)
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
        .node(member)
        .map(|proxy| kind_label(proxy.kind))
        .unwrap_or_default();
    let (card_id, delay_id, kind_id) = (
        SharedString::from(format!("member-{}/{member}", group.name)),
        SharedString::from(format!("delay-{}/{member}", group.name)),
        SharedString::from(format!("kind-{}/{member}", group.name)),
    );
    // The badge lies on the member's option: its click must not select the member too.
    let test = {
        let member = member.to_owned();
        cx.listener(move |view, _, _, cx| {
            cx.stop_propagation();
            view.store.update(cx, |store, cx| {
                store.mark_testing([member.clone()]);
                cx.notify();
            });
            view.commands
                .send(Command::TestDelay(DelayTarget::Proxy(member.clone())));
        })
    };
    let delay = Button::new(delay_id.clone())
        .accessibility_id(delay_id)
        .ghost()
        .small()
        .flex_shrink_0()
        .on_click(test);
    // It shows the delay of the last test, colored by how long that took, and its tooltip, also
    // read out after its label, says clicking it tests again; none while a test runs.
    let delay = match store.delay(member, jiff::Timestamp::now()) {
        Some(DelayState::Testing) => delay
            .loading(true)
            .accessibility_label(t!("proxies.testing")),
        Some(DelayState::Measured(ms)) => {
            let color = match ms {
                0..=300 => theme.success,
                301..=800 => theme.warning,
                801..=u16::MAX => theme.danger,
            };
            let text: SharedString = t!("proxies.delay_ms", ms = ms).into();
            delay
                .accessibility_label(text.clone())
                .tooltip(t!("proxies.test_again"))
                .child(div().text_color(color).child(text))
        }
        Some(DelayState::Failed) => {
            let text: SharedString = t!("proxies.timeout").into();
            delay
                .accessibility_label(text.clone())
                .tooltip(t!("proxies.test_again"))
                .child(div().text_color(theme.danger).child(text))
        }
        None => delay
            .icon(IconName::Zap)
            .accessibility_label(t!("proxies.untested"))
            .tooltip(t!("proxies.test_delay")),
    };
    // The kit's list item brings the hovered and selected fills; standing alone, outside a kit
    // `List`, it needs its option role and selected state spelled out. It fills the card, corners
    // and delay badge included, so its fill covers the whole card; the name gives way to the
    // badge, which keeps 8px from the card's edge.
    let option = ListItem::new(card_id.clone())
        .accessibility_id(card_id)
        .accessibility_label(member.to_owned())
        .role(Role::ListBoxOption)
        .aria_selected(selected)
        .selected(selected)
        .flex_1()
        .min_w_0()
        .h_full()
        .overflow_hidden()
        .rounded_lg()
        .pr_2()
        .child(
            div()
                .h_flex()
                .w_full()
                .min_w_0()
                .gap_2()
                .child(
                    div()
                        .v_flex()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .child(div().truncate().text_sm().child(member.to_owned()))
                        .child(
                            div()
                                .id(kind_id.clone())
                                .test_support()
                                .accessibility_id(kind_id)
                                .aria_label(kind)
                                .truncate()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(kind),
                        ),
                )
                .child(delay),
        )
        .when(selectable, |option| {
            let (group, member) = (group.name.clone(), member.to_owned());
            option
                .cursor_pointer()
                .on_click(cx.listener(move |view, _, _, _| {
                    view.commands.send(Command::Select {
                        group: group.clone(),
                        member: member.clone(),
                    });
                }))
        });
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
        .child(option)
}
