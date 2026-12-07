//! The sidebar's edge, which a drag moves to set how wide the unfolded sidebar is
//! (`ui.sidebar-width`).
//!
//! The edge lies over the sidebar's own right padding, so it moves nothing, and it follows the
//! press, not where the drag starts a few pixels on, so it neither jumps nor lags the pointer.
//! Dragged narrower than [`FOLD_BELOW`], the sidebar folds from where the drag drew it, keeping
//! the width it had before the drag; the fold button and a drag back out both unfold it that
//! wide, and only a drag past that widens it.
//!
//! The width changes with every step of a drag, so it is saved once the drag stands still
//! ([`Draft::SidebarWidth`]). Folding and unfolding are saved at once, as the fold button saves
//! them: the fold follows the saved layout.

use gpui_kit::{
    Context, CursorStyle, Div, DragMoveEvent, Empty, IntoElement, MouseButton, MouseDownEvent,
    Pixels, Render, Stateful, Window,
    base::{ObservedElement, TestSupportExt as _},
    div,
    prelude::*,
    px,
};
use zone_core::SidebarLayout;

use crate::app::{AppView, Draft};

/// The widths the edge drags the unfolded sidebar between.
const NARROWEST: f32 = 160.;
const WIDEST: f32 = 280.;
/// The width below which a dragged sidebar folds, between the folded sidebar's and the narrowest
/// unfolded one.
const FOLD_BELOW: f32 = 100.;
/// How wide the edge is: the sidebar's right padding.
const EDGE: f32 = 8.;

/// `width` as the unfolded sidebar's, within the widths its edge drags it between.
pub fn unfolded(width: u16) -> f32 {
    f32::from(width).clamp(NARROWEST, WIDEST)
}

/// A press on the edge, and the drag that may follow.
#[derive(Debug, Clone, Copy)]
pub struct Press {
    /// Where the edge was pressed.
    at: Pixels,
    /// How wide the sidebar was drawn as the drag started, which a fold under way may not have
    /// reached yet.
    drawn: Option<Pixels>,
    /// How wide the unfolded sidebar was set before the press.
    kept: u16,
    layout: SidebarLayout,
}

/// The edge being dragged, which draws nothing under the pointer.
#[derive(Clone)]
struct Resizing;

impl Render for Resizing {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// The edge, laid out right after the sidebar.
pub fn edge(cx: &Context<AppView>) -> ObservedElement<Stateful<Div>> {
    div()
        .id("sidebar-edge")
        .test_support()
        .accessibility_id("sidebar-edge")
        .h_full()
        .w(px(EDGE))
        .ml(px(-EDGE))
        .flex_shrink_0()
        .cursor(CursorStyle::ResizeLeftRight)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|view, event: &MouseDownEvent, _, cx| {
                view.sidebar_press = Some(Press {
                    at: event.position.x,
                    drawn: None,
                    kept: view.sidebar_width(cx),
                    layout: view.store.read(cx).settings_to_change().ui.sidebar,
                });
            }),
        )
        .on_drag(Resizing, |drag, _, _, cx| cx.new(|_| drag.clone()))
        .on_drag_move(cx.listener(|view, event: &DragMoveEvent<Resizing>, _, cx| {
            let Some(press) = view.sidebar_press else {
                return;
            };
            // The sidebar starts at the window's left edge, where the edge's right one ends it.
            let drawn = press.drawn.unwrap_or(event.bounds.right());
            view.sidebar_press = Some(Press {
                drawn: Some(drawn),
                ..press
            });
            let wanted = f32::from(drawn + event.event.position.x - press.at);
            let narrowest = match press.layout {
                SidebarLayout::Expanded => NARROWEST,
                SidebarLayout::Collapsed => unfolded(press.kept),
            };
            // Folding keeps the width set before this drag, not one it passed on its way in, but
            // the sidebar folds from the one the last step drew.
            let (layout, width) = match wanted < FOLD_BELOW {
                true => (SidebarLayout::Collapsed, press.kept),
                false => (
                    SidebarLayout::Expanded,
                    wanted.clamp(narrowest, WIDEST).round() as u16,
                ),
            };
            let last = unfolded(view.sidebar_width(cx));
            view.save_later(Draft::SidebarWidth(width), cx);
            match view.store.read(cx).settings_to_change().ui.sidebar == layout {
                true => {}
                false => {
                    view.save(cx, |settings| settings.ui.sidebar = layout);
                    match (layout, view.store.read(cx).settings_to_change().ui.sidebar) {
                        (SidebarLayout::Collapsed, SidebarLayout::Collapsed) => {
                            view.fold.dragged(last)
                        }
                        (SidebarLayout::Collapsed, SidebarLayout::Expanded)
                        | (SidebarLayout::Expanded, SidebarLayout::Expanded)
                        | (SidebarLayout::Expanded, SidebarLayout::Collapsed) => {}
                    }
                }
            }
            cx.notify();
        }))
}
