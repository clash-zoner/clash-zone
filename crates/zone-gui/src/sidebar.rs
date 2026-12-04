//! Page navigation, with the traffic meter at its foot and the button that folds it to icons.
//!
//! The layout is a setting (`ui.sidebar`), so the sidebar comes back as the user left it.

use gpui_kit::{
    Context, IntoElement, Role, SharedString,
    assets::IconName,
    base::TestSupportExt as _,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        chart::AreaChart,
        tooltip::Tooltip,
    },
    div,
    prelude::*,
    px,
};
use mihomo_client::Traffic;
use rust_i18n::t;
use zone_core::SidebarLayout;

use crate::{
    app::{AppView, Page},
    format,
};

/// The traffic graph's height, and how many samples it shows: the last minute.
const GRAPH_HEIGHT: f32 = 40.;
const GRAPH_SAMPLES: usize = 60;

/// How wide the sidebar is, from the window's edge to the page's frame.
pub const fn width(layout: SidebarLayout) -> f32 {
    match layout {
        SidebarLayout::Expanded => 188.,
        SidebarLayout::Collapsed => 52.,
    }
}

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

/// One rate of the meter, after a dot in its series' color, so the lines are the graph's legend.
fn rate(text: String, color: gpui_kit::Hsla) -> impl IntoElement {
    div()
        .h_flex()
        .items_center()
        .gap_1p5()
        .child(div().size(px(6.)).rounded_full().bg(color))
        .child(text)
}

/// The rates of the last minute as a small graph, with the current ones under it.
fn meter(traffic: &[Traffic], cx: &Context<AppView>) -> impl IntoElement {
    let theme = cx.theme();
    let latest = traffic.last().copied().unwrap_or_default();
    let (up, down) = (format::rate(latest.up), format::rate(latest.down));
    let graph = (traffic.len() > 1).then(|| {
        div()
            .id("sidebar-traffic-graph")
            .test_support()
            .accessibility_id("sidebar-traffic-graph")
            .h(px(GRAPH_HEIGHT))
            .w_full()
            .child(
                AreaChart::new(traffic.iter().copied().enumerate().collect::<Vec<_>>())
                    .appear(false)
                    .interactive(false)
                    .grid(false)
                    .x_axis(false)
                    .x(|(index, _): &(usize, Traffic)| index.to_string())
                    .y(|(_, sample): &(usize, Traffic)| sample.down as f64)
                    .stroke(theme.primary)
                    .fill(theme.primary.opacity(0.2))
                    .linear()
                    .y(|(_, sample): &(usize, Traffic)| sample.up as f64)
                    .stroke(theme.success)
                    .fill(theme.success.opacity(0.2))
                    .linear(),
            )
    });
    div()
        .id("traffic-meter")
        .test_support()
        .accessibility_id("traffic-meter")
        .aria_label(SharedString::from(format!("↑ {up} ↓ {down}")))
        .v_flex()
        .gap_1()
        .p_2()
        .rounded_lg()
        .border_1()
        .border_color(theme.border)
        .bg(theme.background)
        .text_xs()
        .text_color(theme.muted_foreground)
        .children(graph)
        .child(rate(format!("↑ {up}"), theme.success))
        .child(rate(format!("↓ {down}"), theme.primary))
}

pub fn sidebar(view: &AppView, cx: &Context<AppView>) -> impl IntoElement {
    let store = view.store.read(cx);
    let layout = store.settings.ui.sidebar;
    let rows = Page::ALL.into_iter().map(|page| {
        let selected = page == view.page;
        let id = format!("nav-{}", page.id());
        let name: SharedString = {
            let key = format!("nav.{}", page.id());
            t!(&key).into()
        };
        div()
            .id(SharedString::from(id.clone()))
            .test_support()
            .accessibility_id(id)
            .role(Role::Tab)
            .aria_label(name.clone())
            .aria_selected(selected)
            .h_flex()
            .items_center()
            .gap_2()
            .h(px(34.))
            .rounded_lg()
            .cursor_pointer()
            .text_sm()
            .when(selected, |row| row.bg(cx.theme().background).font_medium())
            .hover(|style| style.bg(cx.theme().accent))
            .child(Icon::new(icon(page)).size_4())
            .map(|row| match layout {
                SidebarLayout::Expanded => row.px_3().child(name),
                SidebarLayout::Collapsed => row
                    .justify_center()
                    .tooltip(move |window, cx| Tooltip::new(name.clone()).build(window, cx)),
            })
            .on_click(cx.listener(move |view, _, window, cx| view.navigate(page, window, cx)))
    });
    let (toggle_icon, toggle_label, next) = match layout {
        SidebarLayout::Expanded => (
            IconName::PanelLeftClose,
            t!("sidebar.collapse"),
            SidebarLayout::Collapsed,
        ),
        SidebarLayout::Collapsed => (
            IconName::PanelLeftOpen,
            t!("sidebar.expand"),
            SidebarLayout::Expanded,
        ),
    };
    let toggle = Button::new("sidebar-toggle")
        .accessibility_id("sidebar-toggle")
        .accessibility_label(toggle_label.clone())
        .ghost()
        .small()
        .icon(toggle_icon)
        .tooltip(toggle_label)
        .on_click(
            cx.listener(move |view, _, _, cx| view.save(cx, |settings| settings.ui.sidebar = next)),
        );
    let samples = store.traffic.len().saturating_sub(GRAPH_SAMPLES);
    let recent: Vec<Traffic> = store.traffic.iter().skip(samples).copied().collect();
    div()
        .v_flex()
        .w(px(width(layout)))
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
                .v_flex()
                .gap_2()
                .children(match layout {
                    SidebarLayout::Expanded => Some(meter(&recent, cx)),
                    SidebarLayout::Collapsed => None,
                })
                .child(
                    div()
                        .h_flex()
                        .map(|row| match layout {
                            SidebarLayout::Expanded => row.pl_2(),
                            SidebarLayout::Collapsed => row.justify_center(),
                        })
                        .child(toggle),
                ),
        )
}
