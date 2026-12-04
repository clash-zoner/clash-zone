//! Saving the settings, at once or once a control stands still.
//!
//! The window keeps no copy of the settings: a change goes to the worker as the store's settings
//! with the change applied, in a [`Command::SaveSettings`], and the worker answers with the
//! settings it applied. A click saves at once. A control that changes many times a second, such
//! as the accent's sliders while one is dragged or the connection columns while one is resized,
//! hands its value over as a [`Draft`] instead, and the drafts are saved together once none came
//! for [`SAVE_DELAY`]. Each save writes and syncs the settings file, so a drag saves once.
//!
//! The drafts belong to the window, not to the page that made them, and they are saved at once
//! when the page is left, when the window closes, and with any other save. They are saved when
//! the app quits too, but only from the window the app opened first: the quit handlers run in the
//! order they were added, and the app's own, which stops the worker, comes after that window's but
//! before the one of a window opened again later.

use std::{mem, time::Duration};

use gpui_kit::{App, Context, Task};
use zone_core::{ColumnPreference, Settings};

use super::AppView;
use crate::{bridge::Command, store::Startup};

/// How long the drafts must stand still before they are saved.
const SAVE_DELAY: Duration = Duration::from_millis(800);

/// A setting that a control changes many times a second, with the value it has now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Draft {
    /// The accent as `#rrggbb`; `None` for the design's own.
    Accent(Option<String>),
    ConnectionColumns(Vec<ColumnPreference>),
}

impl Draft {
    fn apply(self, settings: &mut Settings) {
        match self {
            Self::Accent(accent) => settings.ui.accent = accent,
            Self::ConnectionColumns(columns) => settings.ui.connection_columns = columns,
        }
    }
}

/// The drafts not saved yet, the latest of each setting, and the wait before they are.
#[derive(Default)]
pub struct Drafts {
    pending: Vec<Draft>,
    wait: Option<Task<()>>,
}

impl AppView {
    /// Save the settings with the drafts and then `edit` applied, unless that changes nothing.
    ///
    /// Nothing is saved before the worker has reported the settings, so the defaults the store
    /// starts with never overwrite the user's. Once the core failed to start the worker has
    /// reported what is on disk, and a save is how the user fixes it.
    pub(crate) fn save(&mut self, cx: &App, edit: impl FnOnce(&mut Settings)) {
        self.drafts.wait = None;
        let drafts = mem::take(&mut self.drafts.pending);
        let store = self.store.read(cx);
        let mut next = store.settings.clone();
        drafts.into_iter().for_each(|draft| draft.apply(&mut next));
        edit(&mut next);
        match (&store.startup, next == store.settings) {
            (Startup::Starting, _) | (Startup::Ready | Startup::Failed(_), true) => {}
            (Startup::Ready | Startup::Failed(_), false) => {
                self.commands.send(Command::SaveSettings(Box::new(next)))
            }
        }
    }

    /// Save `draft`, which replaces an earlier draft of the same setting, once no draft came for
    /// [`SAVE_DELAY`].
    pub(crate) fn save_later(&mut self, draft: Draft, cx: &mut Context<Self>) {
        self.drafts
            .pending
            .retain(|pending| mem::discriminant(pending) != mem::discriminant(&draft));
        self.drafts.pending.push(draft);
        self.drafts.wait = Some(cx.spawn(async move |view, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            _ = view.update(cx, |view, cx| view.flush(cx));
        }));
    }

    /// Save the drafts now, if there are any.
    pub(crate) fn flush(&mut self, cx: &App) {
        match self.drafts.pending.is_empty() {
            true => {}
            false => self.save(cx, |_| {}),
        }
    }
}
