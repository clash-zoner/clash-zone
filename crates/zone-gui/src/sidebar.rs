//! Page navigation, with the traffic meter at its foot and the button that folds it to icons.
//!
//! The layout is a setting (`ui.sidebar`), so the sidebar comes back as the user left it.
//!
//! Each page is a kit `SidebarMenuItem`, which brings the selected and hovered row, the icon, the
//! label hidden when folded, and the folded row's tooltip. The rows are rendered one by one rather
//! than through `SidebarMenu` or the kit's `Sidebar`, which name them by index: the ids stay
//! `nav-<page>`. The meter has no kit sidebar part. The fold button is a kit `Button`, as the
//! kit's `SidebarToggleButton` has a fixed id and no tooltip.

use gpui_kit::{
    AnyElement, Context, IntoElement, Role, SharedString, Window,
    assets::IconName,
    base::TestSupportExt as _,
    component::{
        ActiveTheme as _, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        chart::AreaChart,
        sidebar::{SidebarItem as _, SidebarMenuItem},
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

pub fn sidebar(view: &AppView, window: &mut Window, cx: &mut Context<AppView>) -> impl IntoElement {
    let store = view.store.read(cx);
    let layout = store.settings.ui.sidebar;
    let samples = store.traffic.len().saturating_sub(GRAPH_SAMPLES);
    let recent: Vec<Traffic> = store.traffic.iter().skip(samples).copied().collect();
    let rows: Vec<AnyElement> = Page::ALL
        .into_iter()
        .map(|page| {
            let key = format!("nav.{}", page.id());
            SidebarMenuItem::new(t!(&key))
                .icon(icon(page))
                .active(page == view.page)
                .collapsed(match layout {
                    SidebarLayout::Expanded => false,
                    SidebarLayout::Collapsed => true,
                })
                .on_click(cx.listener(move |view, _, window, cx| view.navigate(page, window, cx)))
                .render(SharedString::from(format!("nav-{}", page.id())), window, cx)
                .into_any_element()
        })
        .collect();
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
                // The kit's rows are tree items.
                .role(Role::Tree)
                .v_flex()
                .gap_2()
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
