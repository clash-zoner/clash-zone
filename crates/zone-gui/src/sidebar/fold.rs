//! The sidebar folding to its icons and unfolding again.
//!
//! One spring, the window's ([`crate::motion`]), moves the fold from unfolded (1) to folded (0)
//! and back, and everything that folds follows the one value it has in a frame: the sidebar's
//! width, between the folded one and the unfolded one its edge was dragged to, the app's name over
//! it in the title bar, and with that the fold button after the name.
//! The spring is stepped here rather than by an animation element, as the kit's rows take their
//! labels' style as a value, not from an element to animate.
//!
//! While the fold moves, the sidebar's rows narrow and widen with it, each keeping its padding and
//! its label on one line, so the selected row's card stays clear of the edge. The words (the rows'
//! labels and the app's name) fade out in the first part of folding, before the edge reaches
//! them, and in the last part of unfolding, once there is room for them. Folded and at rest, the
//! sidebar draws its icons alone, in rows as wide and as tall as the narrowed ones with each icon
//! where it stood, so that step moves nothing.
//!
//! The layout the worker first reports is taken at once, and so is every layout where the
//! desktop asks for reduced motion: a window opening on a folded sidebar does not fold it before
//! the user's eyes.

use std::time::Instant;

use gpui_kit::{Context, Pixels, SpringState, px};
use zone_core::SidebarLayout;

use super::FOLDED;
use crate::{app::AppView, motion::SPRING};

/// How close to its end the fold counts as there, as a share of the whole.
const SETTLED: f32 = 0.002;

/// How far the fold goes before the words start to show, and over how much of it they fade.
const WORDS_FROM: f32 = 0.42;

/// Whether the worker has reported the settings, whose layout moves the sidebar from then on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reported {
    Yes,
    No,
}

/// The fold: the layout it heads for, and the spring's state when it last set off.
pub struct Fold {
    target: SidebarLayout,
    from: SpringState,
    since: Instant,
    reported: Reported,
    /// How wide a drag of the edge drew the unfolded sidebar as it folded it, which the sidebar
    /// is drawn at until it unfolds again, rather than at the width the drag kept for that.
    dragged: Option<f32>,
}

/// Where the fold is in one frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    /// 1 unfolded, 0 folded.
    phase: f32,
    moving: Moving,
    /// How wide the sidebar is unfolded.
    unfolded: f32,
}

/// Whether the fold is still on its way, which asks for another frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Moving {
    Yes,
    No,
}

const fn phase(layout: SidebarLayout) -> f32 {
    match layout {
        SidebarLayout::Expanded => 1.,
        SidebarLayout::Collapsed => 0.,
    }
}

const fn at_rest(layout: SidebarLayout) -> SpringState {
    SpringState {
        position: phase(layout),
        velocity: 0.,
    }
}

impl Fold {
    pub fn new(layout: SidebarLayout, now: Instant) -> Self {
        Self {
            target: layout,
            from: at_rest(layout),
            since: now,
            reported: Reported::No,
            dragged: None,
        }
    }

    fn state(&self, now: Instant) -> SpringState {
        SPRING.step(
            self.from,
            phase(self.target),
            now.saturating_duration_since(self.since).as_secs_f32(),
        )
    }

    /// Head for `layout`, from where the fold is and at the speed it has: at once until the
    /// worker has reported the settings and where the desktop asks for reduced motion.
    pub fn follow(&mut self, layout: SidebarLayout, reported: Reported, cx: &Context<AppView>) {
        let now = cx.background_executor().now();
        let from = match (self.reported, cx.reduce_motion()) {
            (Reported::No, _) | (Reported::Yes, true) => at_rest(layout),
            (Reported::Yes, false) => match layout == self.target {
                true => return,
                false => self.state(now),
            },
        };
        let dragged = match (self.target, layout) {
            (SidebarLayout::Collapsed, SidebarLayout::Expanded) => None,
            (SidebarLayout::Expanded, SidebarLayout::Expanded | SidebarLayout::Collapsed)
            | (SidebarLayout::Collapsed, SidebarLayout::Collapsed) => self.dragged,
        };
        (
            self.target,
            self.from,
            self.since,
            self.reported,
            self.dragged,
        ) = (layout, from, now, reported, dragged);
    }

    /// Fold from `width`, where a drag of the edge that is folding the sidebar drew it: the drag
    /// keeps the width the sidebar had before it for unfolding again, which the sidebar would
    /// otherwise spring out to before it folds.
    pub fn dragged(&mut self, width: f32) {
        self.dragged = Some(width);
    }

    /// The layout the fold heads for.
    pub fn target(&self) -> SidebarLayout {
        self.target
    }

    /// Where the fold is at `now`, for a sidebar `unfolded` wide unfolded.
    pub fn at(&self, now: Instant, unfolded: f32) -> Frame {
        let unfolded = self.dragged.unwrap_or(unfolded);
        let state = self.state(now);
        match SPRING.is_settled(state, phase(self.target), SETTLED) {
            true => Frame {
                phase: phase(self.target),
                moving: Moving::No,
                unfolded,
            },
            // The spring does not overshoot, but its last step may by a hair.
            false => Frame {
                phase: state.position.clamp(0., 1.),
                moving: Moving::Yes,
                unfolded,
            },
        }
    }
}

impl Frame {
    /// How wide the sidebar is, and the space over it that holds the app's mark.
    pub fn width(self) -> Pixels {
        px(FOLDED + (self.unfolded - FOLDED) * self.phase)
    }

    /// How opaque the words are.
    pub fn words(self) -> f32 {
        ((self.phase - WORDS_FROM) / (1. - WORDS_FROM)).clamp(0., 1.)
    }

    /// What the sidebar draws: its icons alone only once folded and at rest.
    pub fn drawn(self) -> SidebarLayout {
        match (self.phase == 0., self.moving) {
            (true, Moving::No) => SidebarLayout::Collapsed,
            (false, _) | (true, Moving::Yes) => SidebarLayout::Expanded,
        }
    }

    pub fn moving(self) -> Moving {
        self.moving
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use zone_core::SidebarLayout;

    use super::{Fold, Reported, at_rest};

    /// The sidebar's width where the words have faded out folding, and where they start to show
    /// unfolding, sampled every 5 ms of a whole fold each way.
    fn where_words_turn(from: SidebarLayout, to: SidebarLayout) -> f32 {
        let start = Instant::now();
        let fold = Fold {
            target: to,
            from: at_rest(from),
            since: start,
            reported: Reported::Yes,
            dragged: None,
        };
        let frames: Vec<_> = (0..200)
            .map(|step| fold.at(start + Duration::from_millis(5 * step), 188.))
            .collect();
        let turn = match to {
            SidebarLayout::Collapsed => frames.iter().find(|frame| frame.words() == 0.),
            SidebarLayout::Expanded => frames.iter().find(|frame| frame.words() > 0.),
        };
        turn.map_or(0., |frame| f32::from(frame.width()))
    }

    /// The labels start 40px from the window's edge: the words are gone before the folding edge
    /// comes near them, and show unfolding only once it is well past them.
    #[test]
    fn the_words_fade_while_the_edge_is_clear_of_them() {
        let (folding, unfolding) = (
            where_words_turn(SidebarLayout::Expanded, SidebarLayout::Collapsed),
            where_words_turn(SidebarLayout::Collapsed, SidebarLayout::Expanded),
        );
        assert_eq!((folding > 100., unfolding > 100.), (true, true));
    }
}
