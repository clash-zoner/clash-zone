//! The sidebar folding to its icons and unfolding again.
//!
//! One spring, the window's ([`crate::motion`]), moves the fold from unfolded (1) to folded (0)
//! and back, and everything that folds follows the one value it has in a frame: the sidebar's
//! width, the app's name over it in the title bar, and with that the fold button after the name.
//! The spring is stepped here rather than by an animation element, as the kit's rows take their
//! labels' style as a value, not from an element to animate.
//!
//! While the fold moves, the sidebar keeps what it shows unfolded and its edge cuts it off, so
//! nothing in it is laid out again on the way. The words (the rows' labels, the traffic meter,
//! the app's name) fade out in the first part of folding, before the edge reaches them, and in
//! the last part of unfolding, once there is room for them. Folded and at rest, the sidebar draws
//! its icons alone; it is then as wide as an icon row, whose icon stands where it stood unfolded,
//! so that step moves nothing.
//!
//! The layout the worker first reports is taken at once, and so is every layout where the
//! desktop asks for reduced motion: a window opening on a folded sidebar does not fold it before
//! the user's eyes.

use std::time::Instant;

use gpui_kit::{Context, Pixels, SpringState, px};
use zone_core::SidebarLayout;

use super::width;
use crate::{app::AppView, motion::SPRING};

/// How close to its end the fold counts as there, as a share of the whole.
const SETTLED: f32 = 0.002;

/// How far the fold goes before the words start to show, and over how much of it they fade.
const WORDS_FROM: f32 = 0.4;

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
}

/// Where the fold is in one frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    /// 1 unfolded, 0 folded.
    phase: f32,
    moving: Moving,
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
        (self.target, self.from, self.since, self.reported) = (layout, from, now, reported);
    }

    /// The layout the fold heads for.
    pub fn target(&self) -> SidebarLayout {
        self.target
    }

    pub fn at(&self, now: Instant) -> Frame {
        let state = self.state(now);
        match SPRING.is_settled(state, phase(self.target), SETTLED) {
            true => Frame {
                phase: phase(self.target),
                moving: Moving::No,
            },
            // The spring does not overshoot, but its last step may by a hair.
            false => Frame {
                phase: state.position.clamp(0., 1.),
                moving: Moving::Yes,
            },
        }
    }
}

impl Frame {
    /// How wide the sidebar is, and the app's name over it.
    pub fn width(self) -> Pixels {
        let (folded, unfolded) = (
            width(SidebarLayout::Collapsed),
            width(SidebarLayout::Expanded),
        );
        px(folded + (unfolded - folded) * self.phase)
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
        };
        let frames: Vec<_> = (0..200)
            .map(|step| fold.at(start + Duration::from_millis(5 * step)))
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
