//! Forgetting the traffic statistics, which needs no core.

use rust_i18n::t;

use super::{
    protocol::{Command, Severity},
    worker::Worker,
};

impl Worker {
    /// Run `command` when it is about the statistics; any other is handed back to run.
    pub(super) fn handle_stats(&mut self, command: Command) -> Option<Command> {
        let Command::ClearStats = command else {
            return Some(command);
        };
        if self.report(self.feeds.tap.clear()).is_some() {
            self.notice(Severity::Success, t!("notice.stats_cleared"));
        }
        None
    }
}
