//! Page navigation, with the traffic meter and the settings menu at its foot, and the button that
//! folds it to icons.
//!
//! The layout is a setting (`ui.sidebar`), so the sidebar comes back as the user left it.
//!
//! Each page is a kit `SidebarMenuItem`, which brings the selected and hovered row, the icon, the
//! label hidden when folded, and the folded row's tooltip. The rows are rendered one by one rather
//! than through `SidebarMenu` or the kit's `Sidebar`, which name them by index: the ids stay
//! `nav-<page>`. Settings is the gear in the bottom left corner, which opens a menu of the
//! settings page's subpages ([`settings_menu`]). The meter has no kit sidebar part. The fold
//! button is a kit `Button` in the title bar ([`toggle`]), as the kit's `SidebarToggleButton` has a
//! fixed id and no tooltip.

mod fold;
mod settings_menu;

use gpui_kit::{
    AnyElement, Context, IntoElement, Role, SharedString, StyleRefinement, Window,
    assets::IconName,
    base::TestSupportExt as _,
    component::{
        ActiveTheme as _, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        chart::AreaChart,
        scroll::ScrollableElement as _,
        sidebar::{SidebarItem as _, SidebarMenuItem},
    },
    div,
    prelude::*,
    px,
};
use mihomo_client::Traffic;
use rust_i18n::t;
use zone_core::SidebarLayout;

pub use self::{
    fold::{Fold, Frame, Moving, Reported},
    settings_menu::SettingsMenu,
};
use crate::{
    app::{AppView, Page},
    format,
};

/// The traffic graph's height, and how many samples it shows: the last minute.
const GRAPH_HEIGHT: f32 = 40.;
const GRAPH_SAMPLES: usize = 60;

/// How wide the sidebar is, from the window's edge to the page's frame. Folded, it is as wide as
/// an icon row with the padding on either side, so the icon stands where it does unfolded.
pub const fn width(layout: SidebarLayout) -> f32 {
    match layout {
        SidebarLayout::Expanded => 188.,
        SidebarLayout::Collapsed => 48.,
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

/// The button that folds the sidebar to its icons and back. It stands in the title bar at the
/// sidebar's right edge, where the page's frame starts ([`crate::chrome::title_bar`]).
pub fn toggle(layout: SidebarLayout, cx: &Context<AppView>) -> Button {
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
    Button::new("sidebar-toggle")
        .accessibility_id("sidebar-toggle")
        .accessibility_label(toggle_label.clone())
        .ghost()
        .small()
        .icon(toggle_icon)
        .tooltip(toggle_label)
        .on_click(
            cx.listener(move |view, _, _, cx| view.save(cx, |settings| settings.ui.sidebar = next)),
        )
}

pub fn sidebar(
    view: &AppView,
    frame: Frame,
    window: &mut Window,
    cx: &mut Context<AppView>,
) -> impl IntoElement {
    let store = view.store.read(cx);
    // What the sidebar shows lags its layout while it folds ([`fold`]).
    let layout = frame.drawn();
    let words = StyleRefinement::default().opacity(frame.words());
    let samples = store.traffic.len().saturating_sub(GRAPH_SAMPLES);
    let recent: Vec<Traffic> = store.traffic.iter().skip(samples).copied().collect();
    // Settings is the gear at the foot, with its menu.
    let rows: Vec<AnyElement> = Page::ALL
        .into_iter()
        .filter(|page| *page != Page::Settings)
        .map(|page| {
            let key = format!("nav.{}", page.id());
            SidebarMenuItem::new(t!(&key))
                .icon(icon(page))
                .label_style(words.clone())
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
    let menu = settings_menu::subpages(view, frame, window, cx);
    let gear = settings_menu::gear(view, frame, window, cx);
    // The menu and the gear hold the bottom left corner; the pages and the meter above them
    // scroll when the window is too short for all of it.
    let content = div()
        .v_flex()
        .w(px(width(layout)))
        .h_full()
        .flex_shrink_0()
        .px_2()
        .pb_3()
        .gap_2()
        .child(
            div().flex_1().min_h_0().child(
                div()
                    .id("sidebar-scroll")
                    .size_full()
                    .child(
                        div()
                            .v_flex()
                            .min_h_full()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .id("navigation")
                                    // The kit's rows are tree items.
                                    .role(Role::Tree)
                                    .v_flex()
                                    .gap_2()
                                    .children(rows),
                            )
                            .children(match layout {
                                SidebarLayout::Expanded => {
                                    Some(div().opacity(frame.words()).child(meter(&recent, cx)))
                                }
                                SidebarLayout::Collapsed => None,
                            }),
                    )
                    .overflow_y_scrollbar(),
            ),
        )
        .child(
            div()
                .id("settings-navigation")
                // The kit's rows are tree items: the gear holds the menu's.
                .role(Role::Tree)
                .v_flex()
                .flex_shrink_0()
                .children(menu)
                .child(gear),
        );
    div()
        .id("sidebar")
        .h_full()
        .flex_shrink_0()
        .overflow_hidden()
        .w(frame.width())
        .child(content)
}
