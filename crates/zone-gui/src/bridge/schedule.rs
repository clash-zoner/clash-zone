//! Scheduled backups: the worker uploads one when the schedule says the newest is old enough.

use std::time::SystemTime;

use rust_i18n::t;
use zone_core::{BackupSchedule, backup_due};

use super::{
    backup::{upload, webdav},
    protocol::{Data, Severity},
    worker::Worker,
};

impl Worker {
    /// Upload a backup when `backup.schedule` says one is due.
    ///
    /// The newest archive on the server decides, so a second machine or a manual upload counts.
    /// A server that reports no modification times would look empty forever, so this process also
    /// remembers when it last tried: a failed try waits a full interval before the next, and
    /// "Upload now" is the way to retry sooner.
    pub(super) async fn backup_if_due(&mut self) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let settings = &session.settings().backup;
        let schedule = settings.schedule;
        let client = match (schedule, webdav(settings)) {
            (BackupSchedule::Off, _) | (_, Err(_)) => return,
            (BackupSchedule::Daily | BackupSchedule::Weekly, Ok(client)) => client,
        };
        let newest = match client.list().await {
            Ok(backups) => backups.iter().filter_map(|backup| backup.modified).max(),
            Err(error) => {
                tracing::debug!(%error, "could not list backups to see whether one is due");
                return;
            }
        };
        let now = SystemTime::now();
        match backup_due(newest.max(self.last_scheduled_backup), schedule, now) {
            false => {}
            true => {
                self.last_scheduled_backup = Some(now);
                match upload(settings, &self.paths).await {
                    Ok(()) => {
                        self.notice(Severity::Success, t!("notice.backup_uploaded"));
                        self.refresh(Data::Backups).await;
                    }
                    Err(error) => self.notice(Severity::Error, error),
                }
            }
        }
    }
}
