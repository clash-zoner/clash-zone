//! Headless window tests: the real view in GPUI's test platform, with the worker replaced by
//! the test, which reads the commands the view sends and hands it events.
//!
//! Text runs through a no-op text system here, so tests find elements by their accessibility id
//! and compare state, never pixels.

mod appearance;
mod connections;
mod core_download;
mod home;
mod logs;
mod navigation;
mod page_support;
mod profiles;
mod proxies;
mod quit;
mod rules;
mod settings;
mod statistics;
mod unlock;

use std::{
    sync::{RwLock, RwLockReadGuard},
    time::Duration,
};

use gpui_kit::{
    AnyWindowHandle, AppContext as _, Entity, ScrollDelta, TestAppContext, point, px,
    test::{ElementSnapshot, TestWindowExt as _},
};
use tokio::sync::mpsc::UnboundedReceiver;
use zone_core::Settings;

use crate::{
    app::AppView,
    bridge::{Command, Commands, Event, SettingsChange},
    store::{Effect, Store},
};

/// Tests read translations; one that switches the language would take this for writing.
static TRANSLATIONS: RwLock<()> = RwLock::new(());

pub(super) struct Ui<'a> {
    cx: &'a mut TestAppContext,
    window: AnyWindowHandle,
    pub(super) view: Entity<AppView>,
    pub(super) store: Entity<Store>,
    commands: UnboundedReceiver<Command>,
    _translations: RwLockReadGuard<'static, ()>,
}

impl<'a> Ui<'a> {
    /// Open the window the way the app does, before the worker reports anything.
    pub(super) fn open(cx: &'a mut TestAppContext) -> Self {
        let translations = TRANSLATIONS
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        crate::locale::Locale::En.initialize();
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::palette::apply(zone_core::Palette::default(), None, cx);
            cx.set_reduce_motion(true);
        });
        let (sender, commands) = Commands::detached();
        let store = cx.update(|cx| cx.new(|_| Store::default()));
        let (window, view) = cx
            .update(|cx| {
                let options = crate::window_options(cx);
                gpui_kit::open_window(options, cx, |window, cx| {
                    cx.new(|cx| AppView::new(store.clone(), sender, window, cx))
                })
            })
            .expect("open the window");
        let mut ui = Self {
            cx,
            window,
            view,
            store,
            commands,
            _translations: translations,
        };
        ui.settle();
        ui
    }

    /// Close the window and open another on the same store, as the app shows the window again
    /// after it was closed: the pages start over, and what the store holds stays.
    pub(super) fn reopen(&mut self) {
        self.cx
            .update_window(self.window, |_, window, _| window.remove_window())
            .expect("the window closed");
        self.settle();
        let (sender, commands) = Commands::detached();
        let store = self.store.clone();
        let (window, view) = self
            .cx
            .update(|cx| {
                gpui_kit::open_window(crate::window_options(cx), cx, |window, cx| {
                    cx.new(|cx| AppView::new(store, sender, window, cx))
                })
            })
            .expect("open the window again");
        (self.window, self.view, self.commands) = (window, view, commands);
        self.settle();
    }

    /// Draw a frame, then deliver the next one: pages update their controls between frames, as
    /// the settings page refills its fields, and the test platform has no frame loop to do that.
    pub(super) fn frames(&mut self) {
        self.find("page-title");
        self.cx
            .update_window(self.window, |_, window, cx| window.simulate_next_frame(cx))
            .expect("the window closed");
        self.settle();
        self.find("page-title");
    }

    pub(super) fn settle(&mut self) {
        self.cx.run_until_parked();
    }

    /// Scroll the element with this id as far down as it goes, so that what lies below the
    /// window's edge can be found and clicked.
    pub(super) fn scroll_to_end(&mut self, id: &str) {
        let id = gpui_kit::SharedString::from(id.to_owned());
        let delta = ScrollDelta::Pixels(point(px(0.), px(-10_000.)));
        self.cx
            .update_window(self.window, |_, window, cx| window.scroll(id, delta, cx))
            .expect("the window closed");
        self.settle();
    }

    /// Let `duration` pass on the test clock and run what became due.
    pub(super) fn advance(&mut self, duration: Duration) {
        self.cx.executor().advance_clock(duration);
        self.settle();
    }

    /// Hand the store an event as the worker does; returns the effect the app would perform.
    pub(super) fn receive(&mut self, event: Event) -> Option<Effect> {
        let effect = self.cx.update(|cx| {
            self.store.update(cx, |store, cx| {
                let effect = store.apply(event);
                cx.notify();
                effect
            })
        });
        self.settle();
        effect
    }

    /// The commands the view sent since this was last asked, oldest first.
    pub(super) fn sent(&mut self) -> Vec<Command> {
        std::iter::from_fn(|| self.commands.try_recv().ok()).collect()
    }

    pub(super) fn read<T>(&mut self, read: impl FnOnce(&AppView, &gpui_kit::App) -> T) -> T {
        self.cx.read(|cx| read(self.view.read(cx), cx))
    }

    /// The element with this id in a freshly drawn frame; panics when it is missing.
    pub(super) fn find(&mut self, id: &str) -> ElementSnapshot {
        let id = gpui_kit::SharedString::from(id.to_owned());
        self.cx
            .update_window(self.window, |_, window, cx| {
                window.render_frame(cx);
                window.find(id)
            })
            .expect("the window closed")
    }

    pub(super) fn try_find(&mut self, id: &str) -> Option<ElementSnapshot> {
        let id = gpui_kit::SharedString::from(id.to_owned());
        self.cx
            .update_window(self.window, |_, window, cx| {
                window.render_frame(cx);
                window.try_find(id)
            })
            .expect("the window closed")
    }

    pub(super) fn click(&mut self, id: &str) {
        let id = gpui_kit::SharedString::from(id.to_owned());
        self.cx
            .update_window(self.window, |_, window, cx| window.click(id, cx))
            .expect("the window closed");
        self.settle();
    }

    /// Run `act` on the window, then let it settle.
    fn act(&mut self, act: impl FnOnce(&mut gpui_kit::Window, &mut gpui_kit::App)) {
        self.cx
            .update_window(self.window, |_, window, cx| act(window, cx))
            .expect("the window closed");
        self.settle();
    }

    /// Press a key, such as "tab" or "cmd-a", on the focused element, then settle.
    pub(super) fn press(&mut self, key: &str) {
        self.act(|window, cx| window.press(key, cx));
    }

    /// Type text into the focused element, then settle.
    pub(super) fn input(&mut self, text: &str) {
        self.act(|window, cx| window.input(text, cx));
    }

    /// Replace a text field's contents by typing, as a user does.
    pub(super) fn retype(&mut self, id: &str, text: &str) {
        self.click(id);
        self.press(SELECT_ALL);
        self.input(text);
    }
}

/// The save of `next`, built on `base`, as the window sends it.
fn save(base: Settings, next: Settings) -> Command {
    Command::SaveSettings(Box::new(SettingsChange { base, next }))
}

#[cfg(target_os = "macos")]
const SELECT_ALL: &str = "cmd-a";
#[cfg(not(target_os = "macos"))]
const SELECT_ALL: &str = "ctrl-a";
