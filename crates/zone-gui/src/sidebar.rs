//! Page navigation, with the traffic meter at its foot.

use gpui_kit::{
    Context, IntoElement, Role,
    assets::IconName,
    base::TestSupportExt as _,
    component::{ActiveTheme as _, Icon, StyledExt as _},
    div,
    prelude::*,
    px,
};
use rust_i18n::t;

use crate::{
    app::{AppView, Page},
    format,
};

const WIDTH: f32 = 188.;

const fn icon(page: Page) -> IconName {
    match page {
        Page::Home => IconName::House,
        Page::Proxies => IconName::Globe,
        Page::Profiles => IconName::Folder,
        Page::Connections => IconName::Cable,
        Page::Rules => IconName::List,
        Page::Logs => IconName::ScrollText,
        Page::Unlock => IconName::ShieldCheck,
        Page::Settings => IconName::Settings,
    }
}

pub fn sidebar(view: &AppView, cx: &Context<AppView>) -> impl IntoElement {
    let latest = view
        .store
        .read(cx)
        .traffic
        .back()
        .copied()
        .unwrap_or_default();
    let rows = Page::ALL.into_iter().map(|page| {
        let selected = page == view.page;
        let id = format!("nav-{}", page.id());
        div()
            .id(gpui_kit::SharedString::from(id.clone()))
            .test_support()
            .accessibility_id(id)
            .role(Role::Tab)
            .aria_selected(selected)
            .h_flex()
            .items_center()
            .gap_2()
            .h(px(34.))
            .px_3()
            .rounded_lg()
            .cursor_pointer()
            .text_sm()
            .when(selected, |row| row.bg(cx.theme().background).font_medium())
            .hover(|style| style.bg(cx.theme().accent))
            .child(Icon::new(icon(page)).size_4())
            .child({
                let key = format!("nav.{}", page.id());
                t!(&key).to_string()
            })
            .on_click(cx.listener(move |view, _, window, cx| view.navigate(page, window, cx)))
    });
    div()
        .v_flex()
        .w(px(WIDTH))
        .h_full()
        .flex_shrink_0()
        .px_2()
        .pb_3()
        .justify_between()
        .child(
            div()
                .id("navigation")
                .role(Role::TabList)
                .v_flex()
                .gap_1()
                .children(rows),
        )
        .child(
            div()
                .id("traffic-meter")
                .test_support()
                .accessibility_id("traffic-meter")
                .v_flex()
                .gap_1()
                .px_3()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(format!("↑ {}", format::rate(latest.up)))
                .child(format!("↓ {}", format::rate(latest.down))),
        )
}
