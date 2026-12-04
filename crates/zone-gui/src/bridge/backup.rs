//! Backups to a file or to the WebDAV server the settings name.
//!
//! None of it needs a core. A restore is how the user repairs a home the session does not start
//! from, such as one with a profile index that does not load, so with no session the settings
//! are read from their file, and a restore starts the session, as a save of the settings does.

use rust_i18n::t;
use zone_core::{
    AppPaths, BackupSettings, Settings, WebDavClient, export_backup, export_backup_bytes,
    import_backup, import_backup_bytes,
};

use super::{
    protocol::{Command, Data, Event, Severity},
    worker::Worker,
};

impl Worker {
    /// Run `command` when it is about backups; any other is handed back to run.
    pub(super) async fn handle_backup(&mut self, command: Command) -> Option<Command> {
        match command {
            Command::ExportBackup(path) => {
                if self.report(export_backup(&self.paths, &path)).is_some() {
                    self.notice(Severity::Success, t!("notice.backup_exported"));
                }
            }
            Command::ImportBackup(path) => {
                if self.report(import_backup(&self.paths, &path)).is_some() {
                    self.restored().await;
                }
            }
            Command::UploadBackup => {
                let uploaded = match self.backup_settings() {
                    Ok(settings) => upload(&settings, &self.paths).await,
                    Err(error) => Err(error),
                };
                if self.report(uploaded).is_some() {
                    self.notice(Severity::Success, t!("notice.backup_uploaded"));
                }
                self.refresh(Data::Backups).await;
            }
            Command::RestoreBackup(name) => {
                let downloaded = match self
                    .backup_settings()
                    .and_then(|settings| webdav(&settings))
                {
                    Ok(client) => client
                        .download(&name)
                        .await
                        .map_err(|error| error.to_string()),
                    Err(error) => Err(error),
                };
                let restored = downloaded.and_then(|bytes| {
                    import_backup_bytes(&self.paths, &bytes).map_err(|error| error.to_string())
                });
                if self.report(restored).is_some() {
                    self.restored().await;
                }
            }
            Command::DeleteBackup(name) => {
                let deleted = match self
                    .backup_settings()
                    .and_then(|settings| webdav(&settings))
                {
                    Ok(client) => client
                        .delete(&name)
                        .await
                        .map_err(|error| error.to_string()),
                    Err(error) => Err(error),
                };
                self.report(deleted);
                self.refresh(Data::Backups).await;
            }
            command => return Some(command),
        }
        None
    }

    /// The backup settings in effect: the session's, or the file's while no session runs.
    pub(super) fn backup_settings(&self) -> Result<BackupSettings, String> {
        match &self.session {
            Some(session) => Ok(session.settings().backup.clone()),
            None => Settings::load(&self.paths.settings_file())
                .map(|settings| settings.backup)
                .map_err(|error| error.to_string()),
        }
    }

    /// The home was replaced by a backup: start again from it, or for the first time when the
    /// session had not started.
    async fn restored(&mut self) {
        self.restart_session().await;
        self.notice(Severity::Success, t!("notice.backup_restored"));
    }
}

pub(super) fn webdav(settings: &BackupSettings) -> Result<WebDavClient, String> {
    settings
        .webdav
        .as_ref()
        .ok_or_else(|| t!("notice.webdav_not_set").to_string())
        .and_then(|settings| WebDavClient::new(settings).map_err(|error| error.to_string()))
}

pub(super) async fn upload(settings: &BackupSettings, paths: &AppPaths) -> Result<(), String> {
    let bytes = export_backup_bytes(paths).map_err(|error| error.to_string())?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    webdav(settings)?
        .upload(&format!("clash-zone-{stamp}.zip"), &bytes)
        .await
        .map_err(|error| error.to_string())
}

/// The backups on the WebDAV server; none when no server is set.
pub(super) async fn list_backups(settings: &BackupSettings) -> Result<Event, String> {
    match settings.webdav {
        Some(_) => webdav(settings)?
            .list()
            .await
            .map(Event::Backups)
            .map_err(|error| error.to_string()),
        None => Ok(Event::Backups(Vec::new())),
    }
}
