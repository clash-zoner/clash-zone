//! The System theme following the light or dark appearance the desktop gives the window, and the
//! grays an accent goes on.

use gpui_kit::{
    Hsla, TestAppContext,
    component::{ActiveTheme as _, Theme, ThemeMode},
    rgb,
};
use zone_core::{Palette, Settings, ThemeMode as Appearance, UiSettings};

use super::Ui;
use crate::bridge::Event;

/// The theme's mode and canvas once the window opened again, after `theme` was reported and
/// applied while the desktop was dark.
fn after_a_dark_desktop(ui: &mut Ui, theme: Appearance) -> (ThemeMode, Hsla) {
    ui.receive(Event::Settings(Box::new(Settings {
        ui: UiSettings {
            theme,
            ..UiSettings::default()
        },
        ..Settings::default()
    })));
    ui.cx.update(|cx| {
        Theme::change(ThemeMode::Dark, None, cx);
        crate::palette::apply(zone_core::Palette::default(), None, cx);
    });
    // A window that opens reports its appearance as it does when the desktop's changes; the
    // test platform's windows are light.
    ui.reopen();
    ui.read(|_, cx| (cx.theme().mode, cx.theme().background))
}

#[gpui_kit::test]
fn a_system_theme_follows_the_appearance_the_window_reports(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    assert_eq!(
        after_a_dark_desktop(&mut ui, Appearance::System),
        (ThemeMode::Light, rgb(0xf8fafc).into())
    );
}

#[gpui_kit::test]
fn a_chosen_theme_stays_whatever_the_window_reports(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    assert_eq!(
        after_a_dark_desktop(&mut ui, Appearance::Dark),
        (ThemeMode::Dark, rgb(0x111419).into())
    );
}

/// The coral palette keeps its sand until an accent is chosen, which goes on the slate grays and
/// lends them its hue.
#[gpui_kit::test]
fn an_accent_goes_on_the_slate_grays_whatever_the_palette(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    let mut canvas = |accent: Option<&str>| {
        ui.cx
            .update(|cx| crate::palette::apply(Palette::Clay, accent, cx));
        ui.read(|_, cx| cx.theme().background)
    };
    let (sand, rose) = (canvas(None), canvas(Some("#c24785")));
    let rose_hue = Hsla::from(rgb(0xc24785)).h;
    assert_eq!(
        [sand, rose],
        [
            rgb(0xfaf9f5).into(),
            Hsla {
                h: rose_hue,
                ..rgb(0xf8fafc).into()
            },
        ]
    );
}
