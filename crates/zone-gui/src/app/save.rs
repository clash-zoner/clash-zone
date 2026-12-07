//! Saving the settings, at once or once a control stands still.
//!
//! A change goes to the worker in a [`Command::SaveSettings`] as the settings it was built on and
//! the settings with the change applied. The worker applies what differs between the two onto
//! the settings in effect, which the tray may have changed meanwhile ([`SettingsChange`]), and
//! answers with the settings in effect, then [`crate::bridge::Event::SaveAnswered`]. Until it has
//! answered every save, a change builds on the last settings the window sent rather than on the
//! ones in effect, so a second change made before the first is answered keeps the first (see
//! [`crate::store::Store::unanswered`]). A click saves at once. A control that changes many
//! times a second, such as the accent's sliders while one is dragged, the connection columns
//! while one is resized or the sidebar's edge while it is dragged, hands its value over as a
//! [`Draft`] instead, and the drafts are saved together once none came for [`SAVE_DELAY`]. Each
//! save writes and syncs the settings file, so a drag saves once.
//!
//! The drafts belong to the window, not to the page that made them, and they are saved at once
//! when the page is left, when the window closes, and with any other save. When the app quits,
//! [`crate::shell::Shell::quit`] (or, for a quit the app did not start, its quit handler) saves
//! them through [`crate::shell::Shell::flush`] before it stops the worker, and the worker writes
//! a save that arrives with the stop.

use std::{mem, time::Duration};

use gpui_kit::{App, Context, Task};
use zone_core::{ColumnPreference, Settings};

use super::AppView;
use crate::{
    bridge::{Command, SettingsChange},
    store::{Startup, Store},
};

/// How long the drafts must stand still before they are saved.
const SAVE_DELAY: Duration = Duration::from_millis(800);

/// A setting that a control changes many times a second, with the value it has now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Draft {
    /// The accent as `#rrggbb`; `None` for the design's own.
    Accent(Option<String>),
    ConnectionColumns(Vec<ColumnPreference>),
    /// How wide the unfolded sidebar is, in pixels.
    SidebarWidth(u16),
}

impl Draft {
    fn apply(self, settings: &mut Settings) {
        match self {
            Self::Accent(accent) => settings.ui.accent = accent,
            Self::ConnectionColumns(columns) => settings.ui.connection_columns = columns,
            Self::SidebarWidth(width) => settings.ui.sidebar_width = width,
        }
    }
}

/// The drafts not saved yet, the latest of each setting, and the wait before they are.
#[derive(Default)]
pub struct Drafts {
    pending: Pending,
    wait: Option<Task<()>>,
}

/// The drafts not saved yet, the latest of each setting. Everything a save decides is decided
/// here, on the store alone, so the properties in `properties` run the code the window runs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Pending(Vec<Draft>);

impl Pending {
    /// Keep `draft` in place of an earlier draft of the same setting.
    fn hold(&mut self, draft: Draft) {
        self.0
            .retain(|pending| mem::discriminant(pending) != mem::discriminant(&draft));
        self.0.push(draft);
    }

    /// Take the drafts into a save of `edit`: the settings changes build on, with the drafts and
    /// then `edit` applied, unless that changes nothing. What is sent is noted in `store`.
    ///
    /// Nothing is saved before the worker has reported the settings
    /// ([`Store::reported_settings`]), so no change builds on the defaults the store starts with;
    /// a running core does not tell, as a session reports it first. Once the core failed to
    /// start a save is how the user fixes it: the worker has reported what is on disk, or, when
    /// the file did not load, nothing, and the save replaces it.
    fn save(
        &mut self,
        store: &mut Store,
        edit: impl FnOnce(&mut Settings),
    ) -> Option<SettingsChange> {
        let base = store.settings_to_change().clone();
        let mut next = base.clone();
        mem::take(&mut self.0)
            .into_iter()
            .for_each(|draft| draft.apply(&mut next));
        edit(&mut next);
        let next = match (store.reported_settings(), &store.startup, next == base) {
            (_, _, true) | (None, Startup::Starting | Startup::Ready, false) => None,
            (Some(_), _, false) | (None, Startup::Failed(..), false) => Some(next),
        }?;
        store.sent_settings(next.clone());
        Some(SettingsChange { base, next })
    }
}

impl AppView {
    /// Save the settings with the drafts and then `edit` applied, unless that changes nothing
    /// (see [`Pending::save`]).
    pub(crate) fn save(&mut self, cx: &mut App, edit: impl FnOnce(&mut Settings)) {
        self.drafts.wait = None;
        let pending = &mut self.drafts.pending;
        if let Some(change) = self.store.update(cx, |store, _| pending.save(store, edit)) {
            self.commands.send(Command::SaveSettings(Box::new(change)));
        }
    }

    /// Save `draft`, which replaces an earlier draft of the same setting, once no draft came for
    /// [`SAVE_DELAY`].
    pub(crate) fn save_later(&mut self, draft: Draft, cx: &mut Context<Self>) {
        self.drafts.pending.hold(draft);
        self.drafts.wait = Some(cx.spawn(async move |view, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            _ = view.update(cx, |view, cx| view.flush(cx));
        }));
    }

    /// Save the drafts now, if there are any.
    pub(crate) fn flush(&mut self, cx: &mut App) {
        match self.drafts.pending.0.is_empty() {
            true => {}
            false => self.save(cx, |_| {}),
        }
    }

    /// How wide the unfolded sidebar is set: as a drag of its edge left it, saved or not yet.
    pub(crate) fn sidebar_width(&self, cx: &App) -> u16 {
        self.drafts
            .pending
            .0
            .iter()
            .find_map(|draft| match draft {
                Draft::SidebarWidth(width) => Some(*width),
                Draft::Accent(_) | Draft::ConnectionColumns(_) => None,
            })
            .unwrap_or_else(|| self.store.read(cx).settings_to_change().ui.sidebar_width)
    }
}

#[cfg(test)]
mod properties;
