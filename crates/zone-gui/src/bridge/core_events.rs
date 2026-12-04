//! What the worker does with the session's own events: scheduled profile updates and notices.

use rust_i18n::t;
use zone_core::{CoreEvent, ProfileId};

use super::{
    protocol::Severity,
    worker::{Worker, profiles_event},
};

impl Worker {
    pub(super) async fn on_core_event(&mut self, event: CoreEvent) {
        match event {
            // A scheduled update of the running profile reloaded the core: its groups, nodes and
            // rules are new, as after an update the user asked for.
            CoreEvent::ProfileUpdated { id } => match (self.runs(&id), &self.session) {
                (true, _) => self.after_profile_change().await,
                (false, Some(session)) => self.send(profiles_event(session)),
                (false, None) => {}
            },
            // A fetch of the running profile that worked and a reload that did not still moved
            // the system proxy to wherever the core's mixed port is then.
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
                match self.runs(&id) {
                    false => {}
                    true => self.after_profile_change().await,
                }
            }
            CoreEvent::Notice { message } => self.notice(Severity::Info, message),
        }
    }

    /// Whether `id` is the profile the session's core runs.
    fn runs(&self, id: &ProfileId) -> bool {
        self.session.as_ref().is_some_and(|session| {
            session
                .profiles()
                .active()
                .is_some_and(|active| active.id == *id)
        })
    }
}
