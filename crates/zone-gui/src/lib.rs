//! The GPUI window, tray and pages of clash-zone.
//!
//! The window runs on the main thread and draws from a [`store::Store`]; a worker thread owns the
//! core session (see [`bridge`]). Closing the window keeps the app, its core and its tray running.

mod app;
mod assets;
mod bridge;
mod chrome;
mod format;
mod locale;
mod menu_bar;
mod motion;
mod pages;
mod palette;
mod shell;
mod sidebar;
mod store;
mod tray_menu;
#[cfg(test)]
mod ui_tests;

rust_i18n::i18n!("locales", fallback = "en");

use std::{cell::RefCell, ops::ControlFlow, rc::Rc, time::Duration};

use gpui_kit::{
    App, AppContext as _, Bounds, QuitMode, WindowAppearance, WindowBounds, WindowOptions,
    component::{Theme, ThemeMode, TitleBar},
    px, size,
};
use zone_core::{AppPaths, DesktopIntegration, InstanceMessage, Settings, ThemeMode as Appearance};

use crate::{
    bridge::{Command, Event, Severity, Started, WindowRequest},
    locale::Locale,
    menu_bar::MenuBar,
    shell::Shell,
    store::{Effect, Store},
};

/// The kit's virtual default UI family.
const SYSTEM_FONT: &str = ".SystemUIFont";

/// How long, all told, a quit the app did not start itself (the Dock's Quit on macOS, a display
/// that went away) blocks on the worker: it waits for the worker to stop, and abandons it in time
/// for its runtime to end within this (see `BridgeThread::stop_within`). Such a quit ends the
/// process once the quit handlers return, and GPUI polls the future a handler returns for only
/// 200 ms (`gpui::SHUTDOWN_TIMEOUT`), so the handler waits blocking, on the main thread.
/// Abandoning the worker still stops a managed core; the system proxy is then restored at the next
/// start.
const QUIT_LAST_RESORT: Duration = Duration::from_secs(8);

/// Run the app: hand `request` to the one already running in this home, or start with it and run
/// until the user quits. A plain launch asks for [`InstanceMessage::Show`].
pub fn run(
    paths: AppPaths,
    desktop: DesktopIntegration,
    request: InstanceMessage,
) -> Result<(), String> {
    let settings = Settings::load(&paths.settings_file()).unwrap_or_default();
    Locale::choose(settings.ui.language.as_deref()).initialize();
    let (bridge, mut events) = match bridge::start(paths, desktop, request)? {
        Started::Running(bridge, events) => (bridge, events),
        Started::AlreadyRunning => return Ok(()),
    };
    let commands = bridge.commands();
    let bridge = Rc::new(RefCell::new(bridge));
    let ready: Rc<RefCell<Option<Shell>>> = Rc::default();
    let application = gpui_kit::application().with_assets(assets::Assets);
    {
        // The Dock icon (macOS) brings the window back after it was closed.
        let ready = Rc::clone(&ready);
        application.on_reopen(move |cx| {
            let shell = ready.borrow().clone();
            if let Some(shell) = shell {
                shell.show(cx);
            }
        });
    }
    {
        // Links the desktop hands the running app (macOS); Linux passes them as arguments to a
        // second launch, which forwards them over the instance socket.
        let commands = commands.clone();
        application.on_open_urls(move |links| {
            links
                .into_iter()
                .for_each(|link| commands.send(Command::OpenLink(link)))
        });
    }
    application.run(move |cx| {
        gpui_kit::init(cx);
        appearance(&settings, cx);
        cx.set_quit_mode(QuitMode::Explicit);
        let store = cx.new(|_| Store::default());
        let shell = Shell::new(store.clone(), commands.clone());
        *ready.borrow_mut() = Some(shell.clone());
        shell.show(cx);
        let menu_bar = MenuBar::install(shell.clone(), cx);
        // A quit the app started (Shell::quit) has stopped the worker by now, and this returns at
        // once; any other waits here, as the last resort (see QUIT_LAST_RESORT).
        let stopping = Rc::clone(&bridge);
        let saving = shell.clone();
        cx.on_app_quit(move |cx| {
            saving.flush(cx);
            stopping.borrow_mut().stop_within(QUIT_LAST_RESORT);
            async {}
        })
        .detach();
        let (closing, leaving) = (store.clone(), shell.clone());
        cx.on_window_closed(move |cx, _| {
            if !closing.read(cx).settings.ui.close_to_tray && cx.windows().is_empty() {
                leaving.quit(cx);
            }
        })
        .detach();
        cx.spawn(async move |cx| {
            while let Some(event) = events.recv().await {
                let settings = match &event {
                    Event::Settings(settings) => Some(settings.as_ref().clone()),
                    _ => None,
                };
                let effect = cx.update(|cx| {
                    store.update(cx, |store, cx| {
                        let effect = store.apply(event);
                        cx.notify();
                        effect
                    })
                });
                let flow = cx.update(|cx| {
                    if let Some(settings) = settings {
                        appearance(&settings, cx);
                        menu_bar
                            .bind_shortcuts(&settings.ui.hotkeys)
                            .iter()
                            .for_each(|unbound| {
                                shell.notify(Severity::Error, unbound.notice(), cx)
                            });
                    }
                    match effect {
                        Some(Effect::Notice(severity, message)) => {
                            shell.notify(severity, message, cx)
                        }
                        Some(Effect::Window(WindowRequest::Show)) => shell.show(cx),
                        Some(Effect::Window(WindowRequest::Toggle)) => shell.toggle(cx),
                        Some(Effect::Window(WindowRequest::Quit)) => shell.quit(cx),
                        Some(Effect::Tray(state)) => menu_bar.show(&state),
                        Some(Effect::Stopped) => return ControlFlow::Break(()),
                        None => {}
                    }
                    ControlFlow::Continue(())
                });
                if let ControlFlow::Break(()) = flow {
                    break;
                }
            }
            // The worker stopped, or is gone: nothing is left to wait for.
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
    Ok(())
}

/// Theme mode, palette, font and language from the settings.
fn appearance(settings: &Settings, cx: &mut App) {
    theme(settings, cx.window_appearance(), cx);
    Locale::choose(settings.ui.language.as_deref()).apply(cx);
}

/// Theme mode, palette and font from the settings, where the System mode takes the desktop's
/// appearance `desktop`. A change of mode loads the theme's own colors and fonts, so the
/// palette and the font go on again after it.
pub(crate) fn theme(settings: &Settings, desktop: WindowAppearance, cx: &mut App) {
    let mode = match settings.ui.theme {
        Appearance::System => ThemeMode::from(desktop),
        Appearance::Light => ThemeMode::Light,
        Appearance::Dark => ThemeMode::Dark,
    };
    Theme::change(mode, None, cx);
    palette::apply(settings.ui.palette, settings.ui.accent.as_deref(), cx);
    // The user's font, else the language's pinned family, else the kit's system font, which the
    // kit resolves to an installed family again; so clearing a font applies without a restart.
    let family = settings.ui.font_family.clone().unwrap_or_else(|| {
        Locale::choose(settings.ui.language.as_deref())
            .ui_font(&cx.text_system().all_font_names())
            .unwrap_or(SYSTEM_FONT)
            .to_owned()
    });
    Theme::update(cx, |theme| theme.font_family = family.into());
}

pub(crate) fn window_options(cx: &App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(1100.), px(720.)),
            cx,
        ))),
        window_min_size: Some(size(px(720.), px(480.))),
        app_id: Some(zone_core::APP_ID.to_owned()),
        ..TitleBar::window_options()
    }
}
