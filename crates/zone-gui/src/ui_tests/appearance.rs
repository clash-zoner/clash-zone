//! The System theme following the light or dark appearance the desktop gives the window.

use gpui_kit::{
    AppContext as _, Hsla, TestAppContext,
    component::{ActiveTheme as _, Theme, ThemeMode},
    rgb,
};
use zone_core::{Settings, ThemeMode as Appearance, UiSettings};

use super::Ui;
use crate::{
    app::AppView,
    bridge::{Commands, Event},
};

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
        crate::palette::apply(None, cx);
    });
    // A window that opens reports its appearance as it does when the desktop's changes; the
    // test platform's windows are light.
    let (commands, _sent) = Commands::detached();
    let store = ui.store.clone();
    ui.cx
        .update(|cx| {
            gpui_kit::open_window(crate::window_options(cx), cx, |window, cx| {
                cx.new(|cx| AppView::new(store, commands, window, cx))
            })
        })
        .expect("open the window again");
    ui.settle();
    ui.read(|_, cx| (cx.theme().mode, cx.theme().background))
}

#[gpui_kit::test]
fn a_system_theme_follows_the_appearance_the_window_reports(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    assert_eq!(
        after_a_dark_desktop(&mut ui, Appearance::System),
        (ThemeMode::Light, rgb(0xfaf9f5).into())
    );
}

#[gpui_kit::test]
fn a_chosen_theme_stays_whatever_the_window_reports(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    assert_eq!(
        after_a_dark_desktop(&mut ui, Appearance::Dark),
        (ThemeMode::Dark, rgb(0x181715).into())
    );
}
