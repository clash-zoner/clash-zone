//! Quitting from the window's side, which never waits for the worker on this thread.

use gpui_kit::{AppContext as _, TestAppContext};

use crate::{bridge::Commands, shell::Shell, store::Store};

#[gpui_kit::test]
fn quitting_closes_the_window_and_asks_the_worker_to_stop(cx: &mut TestAppContext) {
    let _translations = super::TRANSLATIONS
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    crate::locale::Locale::En.initialize();
    let (commands, _sent) = Commands::detached();
    let shell = cx.update(|cx| {
        gpui_kit::init(cx);
        crate::palette::apply(zone_core::Palette::default(), None, cx);
        let shell = Shell::new(cx.new(|_| Store::default()), commands.clone());
        shell.show(cx);
        shell
    });
    cx.run_until_parked();
    let opened = cx.update(|cx| cx.windows().len());
    cx.update(|cx| shell.quit(cx));
    cx.run_until_parked();
    // The app itself quits once the worker reports it stopped (`Effect::Stopped`).
    assert_eq!(
        (
            opened,
            cx.update(|cx| cx.windows().len()),
            commands.stopping()
        ),
        (1, 0, true)
    );
}
