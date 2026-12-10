//! How the window's parts move: one spring for all of them, so what moves together keeps pace.
//!
//! A spring rather than a timed curve: a click while something moves turns it around from where
//! it is, at the speed it has, instead of jumping back to an end. GPUI keeps a spring's state
//! while its element is drawn, and draws it at its end where the desktop asks for reduced motion.

use std::time::Duration;

use gpui_kit::{AnimationPhase, SpringConfig, SpringState};

/// Stiffness 400 with damping 40 on a unit mass is critically damped (40 = 2·√400): it settles in
/// about a third of a second without overshooting.
pub const SPRING: SpringConfig = SpringConfig::new(400., 40., 1.);

/// Where the pointer is, as far as a part that moves while it is on it is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Pointer {
    Over,
    #[default]
    Away,
}

impl Pointer {
    /// Where the spring of a part that moves while the pointer is on it heads: 1 on it, 0 off.
    pub const fn phase(self) -> AnimationPhase {
        AnimationPhase(match self {
            Self::Over => 1.,
            Self::Away => 0.,
        })
    }
}

/// What an element's `on_hover` reports.
impl From<bool> for Pointer {
    fn from(over: bool) -> Self {
        match over {
            true => Self::Over,
            false => Self::Away,
        }
    }
}

/// How long the spring takes to come to rest `distance` from where it starts, in the unit it
/// moves in, to within `settled` of it; at most a second.
pub fn settle_time(distance: f32, settled: f32) -> Duration {
    SPRING
        .settle_time(
            SpringState {
                position: distance,
                velocity: 0.,
            },
            0.,
            settled,
        )
        .min(Duration::from_secs(1))
}
