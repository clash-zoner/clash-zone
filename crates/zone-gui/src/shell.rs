//! The one window, opened and closed on request while the app keeps running.

use std::{cell::RefCell, rc::Rc};

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Entity,
    component::{WindowExt as _, notification::Notification},
};

use crate::{
    app::AppView,
    bridge::{Commands, Severity},
    store::Store,
};

/// What it takes to show the window: its handle while open, and what a new one draws from.
#[derive(Clone)]
pub(crate) struct Shell {
    window: Rc<RefCell<Option<AnyWindowHandle>>>,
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
        let handle = (*self.window.borrow())?;
        cx.windows().contains(&handle).then_some(handle)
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
                    Ok((handle, _)) => *self.window.borrow_mut() = Some(handle),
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
