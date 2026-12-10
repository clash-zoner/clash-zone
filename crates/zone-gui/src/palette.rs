//! The app's design tokens mapped onto the kit's theme, applied after every light/dark change.
//!
//! There are two palettes ([`Palette`]): blue on slate grays, and the coral on warm sand the app
//! first had. In either, `background` and `popover` are the canvas, `muted` the soft surface,
//! `accent` the surface card (also a hovered row), `border` and `input` the hairline, and
//! `primary` the palette's blue or coral, which also fills a progress bar. An accent, a
//! [`Preset`] or a color the user picked, takes the place of the blue or coral and goes on the
//! slate grays. The sidebar's selected row,
//! `sidebar_accent`, is the canvas: the sidebar lies on the soft surface, where a surface-card box
//! would barely show in dark mode.
use gpui_kit::{App, Hsla, Rgba, component::Theme, rgb};
use zone_core::Palette;

/// One palette's colors.
struct Tokens {
    /// Canvas, foreground, soft surface, muted foreground, surface card and hairline, light.
    light: [u32; 6],
    /// The same, dark.
    dark: [u32; 6],
    /// The primary color and its pressed shade.
    primary: (u32, u32),
    /// The darkest ink: text on a light primary, and the overlay under dialogs.
    ink: u32,
}

const fn tokens(palette: Palette) -> Tokens {
    match palette {
        Palette::Slate => Tokens {
            light: [0xf8fafc, 0x0f172a, 0xf1f4f8, 0x64748b, 0xe8edf3, 0xdde3ea],
            dark: [0x111419, 0xf1f5f9, 0x1a1e25, 0x94a3b8, 0x232934, 0x313946],
            primary: (0x3b7bdb, 0x2c62b5),
            ink: 0x0f172a,
        },
        Palette::Clay => Tokens {
            light: [0xfaf9f5, 0x141413, 0xf5f0e8, 0x6c6a64, 0xefe9de, 0xe6dfd8],
            dark: [0x181715, 0xfaf9f5, 0x252320, 0xa09d96, 0x2c2a26, 0x3d3d3a],
            primary: (0xcc785c, 0xa9583e),
            ink: 0x141413,
        },
    }
}

/// A palette's own primary color.
pub fn own(palette: Palette) -> Hsla {
    rgb(tokens(palette).primary.0).into()
}

/// The blue of the app's mark in the title bar, whatever the palette or accent: the fill of the
/// cat in `assets/logo.svg` and the app's icon, which change with it.
pub fn mark() -> Hsla {
    rgb(0x3b7bdb).into()
}

/// A ready-made accent. White text keeps at least 4.4:1 contrast on each, and their hues stay
/// apart from the colors of success, warnings and danger.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preset {
    Violet,
    Rose,
    Teal,
    /// A gray, too gray to lend the slate grays a hue.
    Graphite,
}

impl Preset {
    pub const ALL: [Self; 4] = [Self::Violet, Self::Rose, Self::Teal, Self::Graphite];

    const fn rgb(self) -> u32 {
        match self {
            Self::Violet => 0x8057c7,
            Self::Rose => 0xc24785,
            Self::Teal => 0x268487,
            Self::Graphite => 0x5b6472,
        }
    }

    pub fn color(self) -> Hsla {
        rgb(self.rgb()).into()
    }

    /// The preset as an accent setting, `#rrggbb`.
    pub fn accent(self) -> String {
        let color = self.rgb();
        format!("#{color:06x}")
    }
}

/// The color an accent setting spells, if it is `#rrggbb`.
pub fn color(accent: &str) -> Option<Hsla> {
    accent
        .strip_prefix('#')
        .and_then(|digits| u32::from_str_radix(digits, 16).ok())
        .map(|digits| rgb(digits).into())
}

/// `color` as an accent setting, `#rrggbb`.
pub fn hex(color: Hsla) -> String {
    let Rgba { r, g, b, .. } = color.into();
    let byte = |channel: f32| (channel * 255.).round() as u8;
    let (r, g, b) = (byte(r), byte(g), byte(b));
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// How saturated an accent must be to have a hue to give the neutrals: a gray, black or white one
/// leaves the palette's own.
const TINTING: f32 = 0.15;

/// A neutral `color` of the palette in `accent`'s hue, where the accent has a color to give.
fn tinted(color: u32, accent: Option<Hsla>) -> Hsla {
    let own = Hsla::from(rgb(color));
    match accent.filter(|accent| accent.s >= TINTING) {
        Some(accent) => Hsla { h: accent.h, ..own },
        None => own,
    }
}

/// The primary color and its pressed shade: `accent` when it parses, else the palette's own.
fn primary(own: (u32, u32), accent: Option<Hsla>) -> (Hsla, Hsla) {
    match accent {
        Some(base) => (
            base,
            Hsla {
                l: (base.l - 0.12).max(0.),
                ..base
            },
        ),
        None => (rgb(own.0).into(), rgb(own.1).into()),
    }
}

/// Put `palette` on the theme or, when `accent` (`#rrggbb`) parses, that accent on the slate
/// grays, whichever palette is saved.
///
/// The neutrals (canvas, surfaces, hairline and text) keep the temperature of the primary color:
/// a palette's own match its blue or coral, and an accent with a color to it lends the slate
/// grays its hue, each keeping its own saturation and lightness, so a warm accent sits on warm
/// grays and a cool one on cool grays.
pub fn apply(palette: Palette, accent: Option<&str>, cx: &mut App) {
    let accent = accent.and_then(color);
    let tokens = tokens(match accent {
        Some(_) => Palette::Slate,
        None => palette,
    });
    let (primary, pressed) = primary(tokens.primary, accent);
    let neutral = |color: u32| tinted(color, accent);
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
            false => tokens.light,
            true => tokens.dark,
        }
        .map(neutral);
        let on_primary: Hsla = match primary.l > 0.6 {
            true => neutral(tokens.ink),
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
        colors.progress_bar = primary;
        colors.button = background;
        colors.button_foreground = foreground;
        colors.button_hover = hover;
        colors.button_active = hover;
        colors.overlay = neutral(tokens.ink).opacity(match dark {
            false => 0.32,
            true => 0.55,
        });
        colors.success = rgb(0x5db872).into();
        colors.warning = rgb(0xd4a017).into();
        colors.danger = rgb(0xc64545).into();
    });
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Hsla, rgb};
    use zone_core::Palette;

    use super::{tinted, tokens};

    /// The palettes' canvases, light: the warm one under the coral, the cool one under the blue.
    #[test]
    fn a_colored_accent_lends_the_neutrals_its_hue_and_a_gray_one_does_not() {
        let (clay, slate) = (
            tokens(Palette::Clay).light[0],
            tokens(Palette::Slate).light[0],
        );
        let (coral, gray): (Hsla, Hsla) = (rgb(0xcc785c).into(), rgb(0x808080).into());
        let slate_canvas = Hsla::from(rgb(slate));
        assert_eq!(
            [
                tinted(clay, None),
                tinted(slate, Some(coral)),
                tinted(slate, Some(gray)),
            ],
            [
                rgb(clay).into(),
                Hsla {
                    h: coral.h,
                    ..slate_canvas
                },
                slate_canvas,
            ]
        );
    }
}
