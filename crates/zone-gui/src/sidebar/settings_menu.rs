//! The settings menu at the sidebar's foot: the gear in the bottom left corner, and above it the
//! subpages of the settings page, which slide open and shut when the gear is clicked.
//!
//! The slide is the window's spring ([`crate::motion`]) on the rows' height, which it never
//! overshoots. The rows are drawn from the click that opens the menu until
//! they have slid shut, and are then left out, so a closed menu adds nothing to the page or to
//! the accessibility tree.

use gpui_kit::{
    AnimationExt as _, AnimationPhase, AnyElement, Context, IntoElement, Role, SharedString,
    SpringAnimation, StyleRefinement, Task, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _,
        sidebar::{SidebarItem as _, SidebarMenuItem},
    },
    div, percentage,
    prelude::*,
    px,
};
use rust_i18n::t;
use zone_core::SidebarLayout;

use super::Frame;
use crate::{
    app::{AppView, Page},
    motion::{SPRING, settle_time},
    pages::settings::Subpage,
};

/// How close to its end the slide counts as finished.
const SETTLED: f32 = 0.001;

/// Each subpage row's height, with the space below it: the kit's row is 28px tall with its
/// label, 32px as an icon alone.
const fn row(layout: SidebarLayout) -> f32 {
    match layout {
        SidebarLayout::Expanded => 30.,
        SidebarLayout::Collapsed => 32.,
    }
}

/// Whether the subpages are shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Shown {
    #[default]
    Closed,
    Open,
    /// Sliding shut: the rows are still drawn.
    Closing,
}

/// Where the pointer is, as far as the gear is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Pointer {
    Over,
    #[default]
    Away,
}

/// The menu's state, kept by the window.
#[derive(Default)]
pub struct SettingsMenu {
    shown: Shown,
    /// Whether the pointer is on the gear, which shows its caret.
    pointer: Pointer,
    /// Leaves the rows out once they have slid shut; dropped, it does not.
    closing: Option<Task<()>>,
}

impl SettingsMenu {
    pub fn open(&mut self) {
        self.shown = Shown::Open;
        self.closing = None;
    }

    /// Slide the subpages shut, and leave them out once they are; at once where the desktop asks
    /// for reduced motion, as the spring then does not move.
    pub fn close(&mut self, cx: &mut Context<AppView>) {
        match (self.shown, cx.reduce_motion()) {
            (Shown::Open, true) => {
                self.shown = Shown::Closed;
                self.closing = None;
            }
            (Shown::Open, false) => {
                self.shown = Shown::Closing;
                let slide = settle_time(1., SETTLED);
                self.closing = Some(cx.spawn(async move |view, cx| {
                    cx.background_executor().timer(slide).await;
                    _ = view.update(cx, |view, cx| {
                        view.settings_menu.shown = Shown::Closed;
                        view.settings_menu.closing = None;
                        cx.notify();
                    });
                }));
            }
            (Shown::Closing | Shown::Closed, _) => {}
        }
    }

    pub fn toggle(&mut self, cx: &mut Context<AppView>) {
        match self.shown {
            Shown::Open => self.close(cx),
            Shown::Closing | Shown::Closed => self.open(),
        }
    }

    /// Where the slide is headed: 1 for open, 0 for shut.
    fn target(&self) -> AnimationPhase {
        AnimationPhase(match self.shown {
            Shown::Open => 1.,
            Shown::Closing | Shown::Closed => 0.,
        })
    }
}

const fn icon(subpage: Subpage) -> IconName {
    match subpage {
        Subpage::General => IconName::Settings2,
        Subpage::Core => IconName::Cpu,
        Subpage::Data => IconName::Database,
        Subpage::About => IconName::Info,
    }
}

/// The subpage rows, sliding with the menu; `None` while it is shut.
pub fn subpages(
    view: &AppView,
    frame: Frame,
    window: &mut Window,
    cx: &mut Context<AppView>,
) -> Option<AnyElement> {
    let layout = frame.drawn();
    let words = StyleRefinement::default().opacity(frame.words());
    match view.settings_menu.shown {
        Shown::Closed => return None,
        Shown::Open | Shown::Closing => {}
    }
    let current = match view.page {
        Page::Settings => view
            .pages
            .settings
            .as_ref()
            .map(|settings| settings.subpage),
        Page::Home
        | Page::Proxies
        | Page::Profiles
        | Page::Connections
        | Page::Rules
        | Page::Logs
        | Page::Unlock => None,
    };
    let rows: Vec<AnyElement> = Subpage::ALL
        .into_iter()
        .map(|subpage| {
            div()
                .h(px(row(layout)))
                .flex_shrink_0()
                .child(
                    SidebarMenuItem::new(subpage.title())
                        .icon(icon(subpage))
                        .label_style(words.clone())
                        .active(current == Some(subpage))
                        .collapsed(match layout {
                            SidebarLayout::Expanded => false,
                            SidebarLayout::Collapsed => true,
                        })
                        .on_click(cx.listener(move |view, _, window, cx| {
                            view.open_settings(subpage, window, cx)
                        }))
                        .render(
                            SharedString::from(format!("nav-settings-{}", subpage.id())),
                            window,
                            cx,
                        ),
                )
                .into_any_element()
        })
        .collect();
    let height = rows.len() as f32 * row(layout);
    let border = cx.theme().border;
    Some(
        div()
            .id("settings-menu")
            .role(Role::Group)
            .v_flex()
            .flex_shrink_0()
            .overflow_hidden()
            // Expanded, the rows hang off a hairline under the gear's icon, as a tree's children.
            .map(|menu| match layout {
                SidebarLayout::Expanded => menu.ml_4().pl_1().border_l_1().border_color(border),
                SidebarLayout::Collapsed => menu,
            })
            .children(rows)
            .with_spring(
                "settings-menu-slide",
                SpringAnimation::new(SPRING)
                    .to(view.settings_menu.target())
                    .from(AnimationPhase(0.))
                    .with_epsilon(SETTLED),
                move |menu, phase| {
                    let phase = phase.clamp(0.0..=1.0);
                    menu.h(phase.interpolate(px(0.), px(height)))
                        .opacity(phase.0)
                },
            )
            .into_any_element(),
    )
}

// The gear: it opens the settings menu, or the page where the sidebar is folded, and is marked
/// while a settings subpage is shown.
pub fn gear(
    view: &AppView,
    frame: Frame,
    window: &mut Window,
    cx: &mut Context<AppView>,
) -> AnyElement {
    let layout = frame.drawn();
    let target = view.settings_menu.target();
    let shown = AnimationPhase(match view.settings_menu.pointer {
        Pointer::Over => 1.,
        Pointer::Away => 0.,
    });
    let muted = cx.theme().muted_foreground;
    let hovered = cx.listener(|view, over: &bool, _, cx| {
        view.settings_menu.pointer = match over {
            true => Pointer::Over,
            false => Pointer::Away,
        };
        cx.notify();
    });
    let item = SidebarMenuItem::new(t!("nav.settings"))
        .icon(IconName::Settings)
        .label_style(StyleRefinement::default().opacity(frame.words()))
        .active(view.page == Page::Settings)
        .collapsed(match layout {
            SidebarLayout::Expanded => false,
            SidebarLayout::Collapsed => true,
        })
        // The caret fades in while the pointer is on the row. It points up, where the menu
        // opens, and turns down while it is open.
        .suffix(move |_, _| {
            div()
                .child(
                    Icon::new(IconName::ChevronUp)
                        .small()
                        .text_color(muted)
                        .with_spring(
                            "settings-menu-caret",
                            SpringAnimation::new(SPRING)
                                .to(target)
                                .with_epsilon(SETTLED),
                            |caret, phase| caret.rotate(percentage(phase.clamp(0.0..=1.0).0 / 2.)),
                        ),
                )
                .with_spring(
                    "settings-menu-caret-fade",
                    SpringAnimation::new(SPRING).to(shown).with_epsilon(SETTLED),
                    |caret, phase| caret.opacity(phase.clamp(0.0..=1.0).0),
                )
        })
        // Unfolded, it opens and shuts the menu; folded, the settings page, whose tabs stand in
        // for the menu, on the subpage it showed last.
        .on_click(cx.listener(|view, _, window, cx| {
            match view.store.read(cx).settings.ui.sidebar {
                SidebarLayout::Expanded => view.settings_menu.toggle(cx),
                SidebarLayout::Collapsed => {
                    let subpage = view
                        .pages
                        .settings
                        .as_ref()
                        .map(|settings| settings.subpage)
                        .unwrap_or_default();
                    view.open_settings(subpage, window, cx);
                }
            }
            cx.notify();
        }))
        .render(SharedString::from("nav-settings"), window, cx);
    div()
        .id("settings-gear")
        .on_hover(hovered)
        .child(item)
        .into_any_element()
}
