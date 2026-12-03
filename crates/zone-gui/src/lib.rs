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
mod pages;
mod palette;
mod sidebar;
mod store;
#[cfg(test)]
mod ui_tests;

rust_i18n::i18n!("locales", fallback = "en");

use std::{cell::RefCell, rc::Rc};

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, Entity, QuitMode, WindowBounds, WindowOptions,
    component::{Theme, ThemeMode, TitleBar, WindowExt as _, notification::Notification},
    px, size,
};
use zone_core::{AppPaths, DesktopIntegration, Settings, ThemeMode as Appearance};

use crate::{
    app::AppView,
    bridge::{Commands, Event, Severity, Started, WindowRequest},
    locale::Locale,
    store::{Effect, Store},
};

/// Open the window and run until the user quits.
pub fn run(paths: AppPaths, desktop: DesktopIntegration) -> Result<(), String> {
    let settings = Settings::load(&paths.settings_file()).unwrap_or_default();
    Locale::choose(settings.ui.language.as_deref()).initialize();
    let (bridge, mut events) = match bridge::start(paths, desktop)? {
        Started::Running(bridge, events) => (bridge, events),
        Started::AlreadyRunning => return Ok(()),
    };
    let commands = bridge.commands();
    let bridge = Rc::new(RefCell::new(bridge));
    gpui_kit::application()
        .with_assets(assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            appearance(&settings, cx);
            cx.set_quit_mode(QuitMode::Explicit);
            let store = cx.new(|_| Store::default());
            let window: Rc<RefCell<Option<AnyWindowHandle>>> = Rc::default();
            show(&window, &store, &commands, cx);
            let stopping = Rc::clone(&bridge);
            cx.on_app_quit(move |_| {
                stopping.borrow_mut().stop();
                async {}
            })
            .detach();
            let closing = store.clone();
            cx.on_window_closed(move |cx, _| {
                if !closing.read(cx).settings.ui.close_to_tray && cx.windows().is_empty() {
                    cx.quit();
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
                    cx.update(|cx| {
                        if let Some(settings) = settings {
                            appearance(&settings, cx);
                        }
                        match effect {
                            Some(Effect::Notice(severity, message)) => {
                                notify(&window, severity, message, cx)
                            }
                            Some(Effect::Window(WindowRequest::Show)) => {
                                show(&window, &store, &commands, cx)
                            }
                            Some(Effect::Window(WindowRequest::Toggle)) => {
                                toggle(&window, &store, &commands, cx)
                            }
                            Some(Effect::Window(WindowRequest::Quit)) => cx.quit(),
                            Some(Effect::Stopped) | None => {}
                        }
                    });
                }
            })
            .detach();
        });
    Ok(())
}

/// Theme mode, palette, font and language from the settings.
fn appearance(settings: &Settings, cx: &mut App) {
    match settings.ui.theme {
        Appearance::System => Theme::sync_system_appearance(None, cx),
        Appearance::Light => Theme::change(ThemeMode::Light, None, cx),
        Appearance::Dark => Theme::change(ThemeMode::Dark, None, cx),
    }
    palette::apply(settings.ui.accent.as_deref(), cx);
    if let Some(family) = &settings.ui.font_family {
        Theme::update(cx, |theme| theme.font_family = family.clone().into());
    }
    Locale::choose(settings.ui.language.as_deref()).apply(cx);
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

fn is_open(window: &RefCell<Option<AnyWindowHandle>>, cx: &App) -> Option<AnyWindowHandle> {
    let handle = (*window.borrow())?;
    cx.windows().contains(&handle).then_some(handle)
}

/// Bring the window forward, opening it again if it was closed.
fn show(
    window: &Rc<RefCell<Option<AnyWindowHandle>>>,
    store: &Entity<Store>,
    commands: &Commands,
    cx: &mut App,
) {
    match is_open(window, cx) {
        Some(handle) => {
            let _ = handle.update(cx, |_, window, _| window.activate_window());
        }
        None => {
            let opened = gpui_kit::open_window(window_options(cx), cx, |window, cx| {
                cx.new(|cx| AppView::new(store.clone(), commands.clone(), window, cx))
            });
            match opened {
                Ok((handle, _)) => *window.borrow_mut() = Some(handle),
                Err(error) => tracing::error!(%error, "could not open the window"),
            }
        }
    }
}

fn toggle(
    window: &Rc<RefCell<Option<AnyWindowHandle>>>,
    store: &Entity<Store>,
    commands: &Commands,
    cx: &mut App,
) {
    match is_open(window, cx) {
        Some(handle) => {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
        None => show(window, store, commands, cx),
    }
}

/// A toast in the window; logged instead while the window is closed.
fn notify(
    window: &RefCell<Option<AnyWindowHandle>>,
    severity: Severity,
    message: String,
    cx: &mut App,
) {
    let note = match severity {
        Severity::Info => Notification::info(message.clone()),
        Severity::Success => Notification::success(message.clone()),
        Severity::Error => Notification::error(message.clone()),
    };
    match is_open(window, cx) {
        Some(handle) => {
            let _ = handle.update(cx, |_, window, cx| window.push_notification(note, cx));
        }
        None => tracing::info!(?severity, %message, "notice while the window is closed"),
    }
}
