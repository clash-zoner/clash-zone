//! The app's design tokens mapped onto the kit's theme, applied after every light/dark change.
//!
//! `background` and `popover` are the canvas, `muted` the soft surface, `accent` the surface card
//! (also a hovered row), `border` and `input` the hairline, and `primary` the coral, or the
//! user's chosen color. The sidebar's selected row, `sidebar_accent`, is the canvas: the sidebar
//! lies on the soft surface, where a surface-card box would barely show in dark mode.

use gpui_kit::{App, Hsla, component::Theme, rgb};

/// The app's coral, and its pressed shade.
const CORAL: (u32, u32) = (0xcc785c, 0xa9583e);

/// The primary color and its pressed shade: `accent` (`#rrggbb`) when it parses, else coral.
fn primary(accent: Option<&str>) -> (Hsla, Hsla) {
    match accent
        .and_then(|hex| hex.strip_prefix('#'))
        .and_then(|hex| u32::from_str_radix(hex, 16).ok())
    {
        Some(color) => {
            let base: Hsla = rgb(color).into();
            (
                base,
                Hsla {
                    l: (base.l - 0.12).max(0.),
                    ..base
                },
            )
        }
        None => (rgb(CORAL.0).into(), rgb(CORAL.1).into()),
    }
}

pub fn apply(accent: Option<&str>, cx: &mut App) {
    let (primary, pressed) = primary(accent);
    Theme::update(cx, |theme| {
        let dark = theme.is_dark();
        let [
            background,
            foreground,
            muted,
            muted_foreground,
            hover,
            border,
        ] = match dark {
            false => [0xfaf9f5, 0x141413, 0xf5f0e8, 0x6c6a64, 0xefe9de, 0xe6dfd8],
            true => [0x181715, 0xfaf9f5, 0x252320, 0xa09d96, 0x2c2a26, 0x3d3d3a],
        }
        .map(|color| Hsla::from(rgb(color)));
        let on_primary: Hsla = match primary.l > 0.6 {
            true => rgb(0x141413).into(),
            false => rgb(0xffffff).into(),
        };
        let colors = &mut theme.colors;
        colors.background = background;
        colors.foreground = foreground;
        colors.muted = muted;
        colors.muted_foreground = muted_foreground;
        colors.accent = hover;
        colors.accent_foreground = foreground;
        colors.border = border;
        colors.input = border;
        colors.popover = background;
        colors.popover_foreground = foreground;
        colors.list = background;
        colors.list_even = background;
        colors.list_head = muted;
        colors.list_hover = hover;
        colors.list_active = hover;
        colors.list_active_border = border;
        colors.secondary = muted;
        colors.secondary_hover = hover;
        colors.secondary_active = hover;
        colors.secondary_foreground = foreground;
        colors.title_bar = muted;
        colors.title_bar_border = border;
        colors.sidebar_accent = background;
        colors.sidebar_accent_foreground = foreground;
        colors.primary = primary;
        colors.primary_foreground = on_primary;
        colors.button_primary = primary;
        colors.button_primary_hover = pressed;
        colors.button_primary_active = pressed;
        colors.button_primary_foreground = on_primary;
        colors.button = background;
        colors.button_foreground = foreground;
        colors.button_hover = hover;
        colors.button_active = hover;
        colors.overlay = Hsla::from(rgb(0x141413)).opacity(match dark {
            false => 0.32,
            true => 0.55,
        });
        colors.success = rgb(0x5db872).into();
        colors.warning = rgb(0xd4a017).into();
        colors.danger = rgb(0xc64545).into();
    });
}
