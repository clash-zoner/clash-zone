//! Scheduled profile updates, and what the worker does with the session's own events.

use std::time::SystemTime;

use rust_i18n::t;
use zone_core::{CoreEvent, ProfileId, Session};

use super::{
    protocol::Severity,
    worker::{RUNNING_CONFIG, Worker, profiles_event},
};

impl Worker {
    /// Fetch the subscriptions that are due; what came of each arrives as an event of the
    /// session ([`Worker::on_core_event`]).
    ///
    /// When the running profile is one of them the core gets its new config, so the core
    /// generation moves on first, as before every other config the core is handed.
    pub(super) async fn update_due_profiles(&mut self) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let now = SystemTime::now();
        match session.due_profiles(now).iter().any(|id| runs(session, id)) {
            false => {}
            true => self.core.advance(),
        }
        session.update_due_profiles(now, &self.critical).await;
    }

    /// The core answers, after a start or a restart: what it runs is fetched again.
    ///
    /// An attached core back from a restart the app did not ask for, such as systemd's, runs the
    /// config it was started with and lost one the app handed it: it is brought in line as after
    /// Restart Core, the profile handed again and the system proxy at its mixed port. It is another
    /// process, so what tasks measure through the one before falls silent first.
    pub(super) async fn core_answers(&mut self) {
        let restarted = self
            .session
            .as_ref()
            .is_some_and(Session::take_core_restart);
        match (restarted, self.session.as_mut()) {
            (true, Some(session)) => {
                self.core.advance();
                self.feeds.tap.replace_core();
                let followed = {
                    let _critical = self.critical.enter().await;
                    session.follow_core_restart().await
                };
                self.report(followed);
                self.after_profile_change().await;
            }
            (false, _) | (_, None) => self.refresh_all(&RUNNING_CONFIG).await,
        }
    }

    pub(super) async fn on_core_event(&mut self, event: CoreEvent) {
        let running = match &event {
            CoreEvent::ProfileUpdated { id } | CoreEvent::ProfileUpdateFailed { id, .. } => self
                .session
                .as_ref()
                .is_some_and(|session| runs(session, id)),
            CoreEvent::Notice { .. } => false,
        };
        match event {
            // A scheduled update of the running profile reloaded the core: its groups, nodes and
            // rules are new, as after an update the user asked for.
            CoreEvent::ProfileUpdated { .. } => match (running, &self.session) {
                (true, _) => self.after_profile_change().await,
                (false, Some(session)) => self.send(profiles_event(session)),
                (false, None) => {}
            },
            // A fetch of the running profile that worked and a reload that did not still moved
            // the system proxy to wherever the core's mixed port is then, and the generation
            // moved on before either.
            CoreEvent::ProfileUpdateFailed { id, reason } => {
                let name = self
                    .session
                    .as_ref()
                    .and_then(|session| session.profiles().get(&id))
                    .map_or_else(|| id.to_string(), |profile| profile.name);
                self.notice(
                    Severity::Error,
                    t!("notice.update_failed", name = name, reason = reason),
                );
                match running {
                    false => {}
                    true => self.after_profile_change().await,
                }
            }
            CoreEvent::Notice { message } => self.notice(Severity::Info, message),
        }
    }
}

/// Whether `id` is the profile `session`'s core runs, whose new content reaches the core.
pub(super) fn runs(session: &Session, id: &ProfileId) -> bool {
    session
        .profiles()
        .active()
        .is_some_and(|active| active.id == *id)
}
