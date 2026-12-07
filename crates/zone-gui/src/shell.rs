//! The one window, opened and closed on request while the app keeps running.

use std::{cell::RefCell, rc::Rc};

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Entity, WeakEntity,
    component::{WindowExt as _, notification::Notification},
};

use crate::{
    app::AppView,
    bridge::{Commands, Severity},
    store::Store,
};

/// The window last opened and the view it draws.
type Opened = (AnyWindowHandle, WeakEntity<AppView>);

/// What it takes to show the window: the one opened last, and what a new one draws from.
#[derive(Clone)]
pub(crate) struct Shell {
    window: Rc<RefCell<Option<Opened>>>,
    pub(crate) store: Entity<Store>,
    pub(crate) commands: Commands,
}

impl Shell {
    pub(crate) fn new(store: Entity<Store>, commands: Commands) -> Self {
        Self {
            window: Rc::default(),
            store,
            commands,
        }
    }

    fn open(&self, cx: &App) -> Option<AnyWindowHandle> {
        let (handle, _) = self.window.borrow().clone()?;
        cx.windows().contains(&handle).then_some(handle)
    }

    /// Save the settings the open window still holds as drafts. Quitting calls this before it
    /// stops the worker, which a window's own quit handler cannot be relied on to do: quit
    /// handlers run in the order they were added, so a window opened again after the app's
    /// handler was added would save after the worker stopped.
    pub(crate) fn flush(&self, cx: &mut App) {
        let view = self.window.borrow().as_ref().map(|(_, view)| view.clone());
        if let Some(view) = view {
            _ = view.update(cx, |view, cx| view.flush(cx));
        }
    }

    /// Quit: save the drafts, close the window and ask the worker to stop. The app quits once
    /// the worker reports it stopped ([`crate::store::Effect::Stopped`]), so restoring the system
    /// proxy and stopping the core, which can take seconds, never block this thread.
    pub(crate) fn quit(&self, cx: &mut App) {
        self.flush(cx);
        if let Some(handle) = self.open(cx) {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
        self.commands.stop();
    }

    /// Bring the window forward, opening it again if it was closed.
    pub(crate) fn show(&self, cx: &mut App) {
        match self.open(cx) {
            Some(handle) => {
                let _ = handle.update(cx, |_, window, _| window.activate_window());
            }
            None => {
                let opened = gpui_kit::open_window(crate::window_options(cx), cx, |window, cx| {
                    cx.new(|cx| AppView::new(self.store.clone(), self.commands.clone(), window, cx))
                });
                match opened {
                    Ok((handle, view)) => {
                        *self.window.borrow_mut() = Some((handle, view.downgrade()))
                    }
                    Err(error) => tracing::error!(%error, "could not open the window"),
                }
            }
        }
    }

    pub(crate) fn toggle(&self, cx: &mut App) {
        match self.open(cx) {
            Some(handle) => {
                let _ = handle.update(cx, |_, window, _| window.remove_window());
            }
            None => self.show(cx),
        }
    }

    /// A toast in the window; logged instead while the window is closed.
    pub(crate) fn notify(&self, severity: Severity, message: String, cx: &mut App) {
        let note = match severity {
            Severity::Info => Notification::info(message.clone()),
            Severity::Success => Notification::success(message.clone()),
            Severity::Error => Notification::error(message.clone()),
        };
        match self.open(cx) {
            Some(handle) => {
                let _ = handle.update(cx, |_, window, cx| window.push_notification(note, cx));
            }
            None => tracing::info!(?severity, %message, "notice while the window is closed"),
        }
    }
}
