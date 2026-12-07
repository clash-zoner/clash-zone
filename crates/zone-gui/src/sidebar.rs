//! Page navigation, with the settings menu at its foot, and the button that folds it to icons.
//!
//! The layout is a setting (`ui.sidebar`), and so is how wide the unfolded sidebar is, which its
//! edge is dragged to set ([`edge`]), so the sidebar comes back as the user left it.
//!
//! Each page is a kit `SidebarMenuItem`, which brings the selected and hovered row, the icon, the
//! label hidden when folded, and the folded row's tooltip. The rows are rendered one by one rather
//! than through `SidebarMenu` or the kit's `Sidebar`, which name them by index: the ids stay
//! `nav-<page>`. Settings is the gear in the bottom left corner, which opens a menu of the
//! settings page's subpages ([`settings_menu`]). The fold button is a kit `Button` in the title bar
//! ([`toggle`]), as the kit's `SidebarToggleButton` has a fixed id and no tooltip.

mod edge;
mod fold;
mod settings_menu;

use gpui_kit::{
    AnyElement, Context, IntoElement, Role, SharedString, StyleRefinement, Window,
    assets::IconName,
    component::{
        Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        scroll::ScrollableElement as _,
        sidebar::{SidebarItem as _, SidebarMenuItem},
    },
    div,
    prelude::*,
};
use rust_i18n::t;
use zone_core::{SidebarLayout, UiSettings};

pub use self::{
    edge::{Press, edge, unfolded},
    fold::{Fold, Frame, Moving, Reported},
    settings_menu::SettingsMenu,
};
use crate::app::{AppView, Page};

/// How wide the folded sidebar is, from the window's edge to the page's frame: an icon row, the
/// 14px icon the kit draws at the row's text size with the row's 8px padding on either side, and
/// the sidebar's own padding around it. The kit centres a folded row's icon, which then stands
/// where it does unfolded.
const FOLDED: f32 = 46.;

/// How wide the sidebar is at rest in `ui`, from the window's edge to the page's frame.
pub fn width(ui: &UiSettings) -> f32 {
    match ui.sidebar {
        SidebarLayout::Expanded => unfolded(ui.sidebar_width),
        SidebarLayout::Collapsed => FOLDED,
    }
}

/// A row of the sidebar in `frame`, the kit's: 28px tall with its label, and as tall folded,
/// where the kit would fit it to its icon instead, so no icon moves up or down as the folded
/// sidebar comes to draw its icons alone. The label fades with the fold and keeps to one line as
/// the row narrows with the sidebar.
fn item(label: impl Into<SharedString>, icon: IconName, frame: Frame) -> SidebarMenuItem {
    SidebarMenuItem::new(label)
        .icon(icon)
        .label_style(
            StyleRefinement::default()
                .opacity(frame.words())
                .whitespace_nowrap(),
        )
        .collapsed(match frame.drawn() {
            SidebarLayout::Expanded => false,
            SidebarLayout::Collapsed => true,
        })
        .h_7()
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
    // Settings is the gear at the foot, with its menu.
    let rows: Vec<AnyElement> = Page::ALL
        .into_iter()
        .filter(|page| *page != Page::Settings)
        .map(|page| {
            let key = format!("nav.{}", page.id());
            item(t!(&key), icon(page), frame)
                .active(page == view.page)
                .on_click(cx.listener(move |view, _, window, cx| view.navigate(page, window, cx)))
                .render(SharedString::from(format!("nav-{}", page.id())), window, cx)
                .into_any_element()
        })
        .collect();
    let menu = settings_menu::subpages(view, frame, window, cx);
    let gear = settings_menu::gear(view, frame, window, cx);
    // The menu and the gear hold the bottom left corner; the pages above them scroll when the
    // window is too short for all of it.
    let content = div()
        .v_flex()
        .w(frame.width())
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
                            .id("navigation")
                            // The kit's rows are tree items.
                            .role(Role::Tree)
                            .v_flex()
                            .gap_2()
                            .children(rows),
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
