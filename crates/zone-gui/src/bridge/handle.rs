//! What the worker does for each command.

use std::fmt::Display;

use rust_i18n::t;
use zone_core::{
    DeepLink, IpInfoClient, Session, Settings, Switch, UnlockCache, UnlockError, UnlockProbe,
    UnlockRunner, WebDavClient, export_backup, export_backup_bytes, import_backup,
    import_backup_bytes,
};

use super::{
    autostart,
    protocol::{Command, Data, EditTarget, Event, Severity, WindowRequest},
    worker::{RUNNING_CONFIG, Worker, profiles_event},
};

/// Written the first time a profile's overlay is opened, so the format explains itself.
const OVERLAY_TEMPLATE: &str = "\
# clash-zone overlay: applied on top of this profile every time it runs.
#
# prepend:            # added before the profile's own entries
#   rules: []         #   e.g. - DOMAIN-SUFFIX,example.com,DIRECT
#   proxies: []       #   a proxy with an existing name replaces it
#   proxy-groups: []
# append:             # added after the profile's own entries
#   rules: []
# override: {}        # top-level keys merged over the profile's (maps merge deeply)
# remove: []          # top-level keys to drop from the profile
";

impl Worker {
    /// Show an error as a notice; `None` when there was one.
    fn report<T, E: Display>(&self, result: Result<T, E>) -> Option<T> {
        match result {
            Ok(value) => Some(value),
            Err(error) => {
                self.notice(Severity::Error, error.to_string());
                None
            }
        }
    }

    pub(super) async fn handle(&mut self, command: Command) {
        // The login entry is a file in the user's config directory: no core is involved.
        let command = match command {
            Command::SetAutostart(switch) => {
                let done = autostart::set(&self.paths, switch);
                self.report(done);
                self.send(autostart::event(&self.paths));
                return;
            }
            Command::Refresh(Data::Autostart) => {
                self.send(autostart::event(&self.paths));
                return;
            }
            // The window asks for a feed once. With no core running it is kept, and starts with
            // the next session (`Worker::start_session`).
            Command::Watch(feed, Switch::On) => {
                match &self.session {
                    Some(session) => {
                        self.feeds
                            .start(feed, session.client(), &self.core.replies());
                    }
                    None => self.feeds.wait(feed),
                }
                return;
            }
            Command::Watch(feed, Switch::Off) => {
                self.feeds.stop(feed);
                return;
            }
            // Only what the window changed: the tray, a hotkey or a restore may have changed
            // other settings since it built the change.
            Command::SaveSettings(change) => {
                match self.session.as_mut() {
                    // With no core running the settings page is how the user fixes what stopped
                    // it: saving writes the file and tries to start the core again. A file that
                    // does not load is replaced.
                    None => {
                        let file = self.paths.settings_file();
                        let settings = Settings::load(&file)
                            .map_or_else(|_| change.next.clone(), |current| change.onto(&current));
                        match settings.save(&file) {
                            Ok(()) => self.start_session().await,
                            Err(error) => self.notice(Severity::Error, error.to_string()),
                        }
                    }
                    Some(session) => {
                        let core_before = session.settings().core.clone();
                        let settings = change.onto(session.settings());
                        // A core change may stop the core tasks talk to: they fall silent first.
                        match settings.core == core_before {
                            true => {}
                            false => self.core.advance(),
                        }
                        // May relaunch the core and change the desktop's proxy.
                        let saved = {
                            let _critical = self.critical.enter().await;
                            session.save_settings(settings).await
                        };
                        // Only a core change (or a failed one, which relaunches the old core)
                        // replaces what the feeds and data come from; a column width or a theme
                        // does not.
                        let core_unchanged = saved.is_ok()
                            && self
                                .session
                                .as_ref()
                                .is_some_and(|session| session.settings().core == core_before);
                        self.report(saved);
                        match core_unchanged {
                            true => self.publish_session(),
                            false => self.after_settings_change().await,
                        }
                    }
                }
                // Whatever became of the change, after the settings it led to: the window builds
                // its changes on the ones it sent until each is answered (`Store::unanswered`).
                self.send(Event::SaveAnswered);
                return;
            }
            // A link brings the window forward, then imports what it names like any import.
            Command::OpenLink(link) => {
                self.send(Event::Window(WindowRequest::Show));
                match DeepLink::parse(&link) {
                    Some(DeepLink::InstallConfig { url, .. }) => Command::ImportProfile(url),
                    None => {
                        self.notice(Severity::Error, t!("notice.bad_link", link = link));
                        return;
                    }
                }
            }
            command => command,
        };
        let Some(session) = self.session.as_mut() else {
            match command {
                // Opening a page asks for its data before anything has started; nothing to say.
                Command::Refresh(_) => {}
                // Answered even without a core, so the window stops showing it as running.
                Command::TestDelay(target) => self.test_delay(target),
                _ => self.notice(Severity::Error, t!("notice.core_not_running")),
            }
            return;
        };
        match command {
            Command::Refresh(data) => self.refresh(data).await,
            Command::SetMode(mode) => {
                let done = session.set_mode(mode).await;
                if self.report(done).is_some() {
                    self.publish_session();
                    self.refresh(Data::Configs).await;
                }
            }
            Command::Select { group, member } => {
                let done = session.client().select(&group, &member).await;
                self.report(done);
                self.refresh(Data::Proxies).await;
            }
            Command::TestDelay(target) => self.test_delay(target),
            Command::Unfix(group) => {
                let done = session.client().unfix(&group).await;
                self.report(done);
                self.refresh(Data::Proxies).await;
            }
            Command::ActivateProfile(id) => {
                let done = session.activate_profile(&id).await;
                self.report(done);
                self.after_profile_change().await;
            }
            Command::ImportProfile(url) => {
                let imported = session.import_profile(&url).await;
                if let Some(profile) = self.report(imported) {
                    self.notice(
                        Severity::Success,
                        t!("notice.profile_imported", name = profile.name),
                    );
                }
                self.refresh(Data::Profiles).await;
            }
            Command::AddLocalProfile { name, yaml } => {
                let added = session.profiles().add_local(&name, &yaml);
                self.report(added);
                self.refresh(Data::Profiles).await;
            }
            Command::UpdateProfile(id) => {
                let updated = session.update_profile(&id).await;
                if let Some(profile) = self.report(updated) {
                    self.notice(
                        Severity::Success,
                        t!("notice.profile_updated", name = profile.name),
                    );
                }
                self.after_profile_change().await;
            }
            Command::UpdateAllProfiles => {
                let remote: Vec<_> = session
                    .profiles()
                    .list()
                    .into_iter()
                    .filter(|profile| {
                        matches!(profile.source, zone_core::ProfileSource::Remote { .. })
                    })
                    .map(|profile| profile.id)
                    .collect();
                for id in remote {
                    let updated = match self.session.as_ref() {
                        Some(session) => session.update_profile(&id).await,
                        None => return,
                    };
                    self.report(updated);
                }
                self.after_profile_change().await;
            }
            Command::RemoveProfile(id) => {
                let removed = session.remove_profile(&id).await;
                self.report(removed);
                self.after_profile_change().await;
            }
            Command::RenameProfile(id, name) => {
                let renamed = session.profiles().rename(&id, &name);
                self.report(renamed);
                self.refresh(Data::Profiles).await;
            }
            Command::ReorderProfiles(order) => {
                let reordered = session.profiles().reorder(&order);
                self.report(reordered);
                self.refresh(Data::Profiles).await;
            }
            Command::SetUpdatePolicy(id, policy) => {
                let set = session.profiles().set_update_policy(&id, policy);
                self.report(set);
                self.refresh(Data::Profiles).await;
            }
            Command::EditProfile(id, target) => {
                let path = match target {
                    EditTarget::Profile => session
                        .profiles()
                        .content_path(&id)
                        .map_err(|error| error.to_string()),
                    EditTarget::Overlay => {
                        let path = self.paths.overlays_dir().join(format!("{id}.yaml"));
                        match path.exists() {
                            true => Ok(path),
                            false => std::fs::create_dir_all(self.paths.overlays_dir())
                                .and_then(|()| std::fs::write(&path, OVERLAY_TEMPLATE))
                                .map(|()| path)
                                .map_err(|error| error.to_string()),
                        }
                    }
                };
                if let Some(path) = self.report(path) {
                    let opener = match cfg!(target_os = "macos") {
                        true => ["open", "-t"].as_slice(),
                        false => ["xdg-open"].as_slice(),
                    };
                    let opened = std::process::Command::new(opener[0])
                        .args(&opener[1..])
                        .arg(&path)
                        .spawn();
                    self.report(opened);
                }
            }
            Command::ReloadConfig => {
                let applied = session.apply_config().await;
                if self.report(applied).is_some() {
                    self.notice(Severity::Success, t!("notice.config_reloaded"));
                }
                self.refresh_all(&RUNNING_CONFIG).await;
            }
            Command::SetSystemProxy(switch) => {
                let done = {
                    let _critical = self.critical.enter().await;
                    session.set_system_proxy(switch).await
                };
                self.report(done);
                self.publish_session();
            }
            Command::SetTun(switch) => {
                let mut settings = session.settings().clone();
                settings.core.tun.enable = switch == Switch::On;
                // A core change may stop the core tasks talk to: they fall silent first.
                match settings.core == session.settings().core {
                    true => {}
                    false => self.core.advance(),
                }
                let saved = {
                    let _critical = self.critical.enter().await;
                    session.save_settings(settings).await
                };
                self.report(saved);
                self.after_settings_change().await;
            }
            Command::CloseConnection(id) => {
                let closed = session.client().close_connection(&id).await;
                self.report(closed);
            }
            Command::CloseAllConnections => {
                let closed = session.client().close_all_connections().await;
                self.report(closed);
            }
            Command::UpdateProxyProvider(name) => {
                let updated = session.client().update_proxy_provider(&name).await;
                self.report(updated);
                self.refresh_all(&[Data::ProxyProviders, Data::Proxies])
                    .await;
            }
            Command::HealthcheckProxyProvider(name) => {
                let checked = session.client().healthcheck_proxy_provider(&name).await;
                self.report(checked);
                self.refresh_all(&[Data::ProxyProviders, Data::Proxies])
                    .await;
            }
            Command::UpdateRuleProvider(name) => {
                let updated = session.client().update_rule_provider(&name).await;
                self.report(updated);
                self.refresh_all(&[Data::RuleProviders, Data::Rules]).await;
            }
            Command::FlushDns => {
                let flushed = session.client().flush_dns_cache().await;
                if self.report(flushed).is_some() {
                    self.notice(Severity::Success, t!("notice.dns_flushed"));
                }
            }
            Command::FlushFakeIp => {
                let flushed = session.client().flush_fakeip_cache().await;
                if self.report(flushed).is_some() {
                    self.notice(Severity::Success, t!("notice.fakeip_flushed"));
                }
            }
            // The core stops and starts again: its tasks fall silent first, and the feeds follow
            // the new one.
            Command::RestartCore => {
                self.core.advance();
                let restarted = session.restart_core().await;
                self.feeds
                    .restart_all(session.client(), &self.core.replies());
                self.report(restarted);
            }
            // Both go through a port of the current core, and report only while it is still the
            // worker's: the answer of a core replaced meanwhile describes another way out.
            Command::CheckUnlock { services, route } => {
                let port = route.port(&session.settings().core);
                let cache = self.paths.unlock_cache();
                let replies = self.core.replies();
                tokio::spawn(async move {
                    let checked = match UnlockProbe::through_port(port) {
                        Ok(probe) => Ok(UnlockRunner::new(probe).run(&services).await),
                        Err(error) => Err(error),
                    };
                    // Saved with the earlier results as `UnlockRunner::refresh` would, but only
                    // for the current core, so the next visit does not show a replaced one's.
                    let _ = replies.record(|| match checked {
                        Ok(results) => {
                            let saved = match UnlockCache::load(&cache) {
                                Ok(kept) => Ok(kept),
                                Err(UnlockError::Cache(error)) => {
                                    tracing::warn!(%error, "discarding the unreadable unlock cache");
                                    Ok(UnlockCache::default())
                                }
                                Err(error) => Err(error),
                            }
                            .and_then(|mut kept| {
                                results.iter().cloned().for_each(|result| kept.record(result));
                                kept.save(&cache)
                            });
                            results
                                .into_iter()
                                .map(Event::Unlock)
                                .chain(saved.err().map(|error| {
                                    Event::Notice(Severity::Error, error.to_string())
                                }))
                                .collect()
                        }
                        Err(error) => vec![Event::Notice(Severity::Error, error.to_string())],
                    });
                });
            }
            Command::LookupIp => {
                let port = session.settings().core.mixed_port;
                let replies = self.core.replies();
                tokio::spawn(async move {
                    let found = match IpInfoClient::through_mixed_port(port) {
                        Ok(client) => client.lookup().await.map_err(|error| error.to_string()),
                        Err(error) => Err(error.to_string()),
                    };
                    let _ = replies.send(Event::IpInfo(found));
                });
            }
            Command::ExportBackup(path) => {
                if self.report(export_backup(&self.paths, &path)).is_some() {
                    self.notice(Severity::Success, t!("notice.backup_exported"));
                }
            }
            Command::ImportBackup(path) => {
                if self.report(import_backup(&self.paths, &path)).is_some() {
                    self.restart_session().await;
                    self.notice(Severity::Success, t!("notice.backup_restored"));
                }
            }
            Command::UploadBackup => {
                let uploaded = upload(session, &self.paths).await;
                if self.report(uploaded).is_some() {
                    self.notice(Severity::Success, t!("notice.backup_uploaded"));
                }
                self.refresh(Data::Backups).await;
            }
            Command::RestoreBackup(name) => {
                let downloaded = match webdav(session) {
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
                    self.restart_session().await;
                    self.notice(Severity::Success, t!("notice.backup_restored"));
                }
            }
            Command::DeleteBackup(name) => {
                let deleted = match webdav(session) {
                    Ok(client) => client
                        .delete(&name)
                        .await
                        .map_err(|error| error.to_string()),
                    Err(error) => Err(error),
                };
                self.report(deleted);
                self.refresh(Data::Backups).await;
            }
            // Handled before the core is needed: autostart directly, a link as an import, and
            // settings and feeds with or without a core.
            Command::SetAutostart(_)
            | Command::OpenLink(_)
            | Command::SaveSettings(_)
            | Command::Watch(..) => {}
        }
    }

    async fn after_profile_change(&mut self) {
        if let Some(session) = &self.session {
            self.send(profiles_event(session));
            self.tray.update(session);
        }
        self.refresh_all(&RUNNING_CONFIG).await;
    }

    /// A settings change may have relaunched the core: follow the new one. The core generation
    /// moved on before the change, if it changed the core.
    async fn after_settings_change(&mut self) {
        self.resubscribe();
        self.publish_session();
        if let Some(session) = &self.session {
            self.feeds
                .restart_all(session.client(), &self.core.replies());
        }
        self.refresh_all(&RUNNING_CONFIG).await;
    }
}

pub(super) fn webdav(session: &Session) -> Result<WebDavClient, String> {
    session
        .settings()
        .backup
        .webdav
        .as_ref()
        .ok_or_else(|| t!("notice.webdav_not_set").to_string())
        .and_then(|settings| WebDavClient::new(settings).map_err(|error| error.to_string()))
}

pub(super) async fn upload(session: &Session, paths: &zone_core::AppPaths) -> Result<(), String> {
    let bytes = export_backup_bytes(paths).map_err(|error| error.to_string())?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    webdav(session)?
        .upload(&format!("clash-zone-{stamp}.zip"), &bytes)
        .await
        .map_err(|error| error.to_string())
}

/// The backups on the WebDAV server; none when no server is set.
pub(super) async fn list_backups(session: &Session) -> Result<Event, String> {
    match session.settings().backup.webdav {
        Some(_) => webdav(session)?
            .list()
            .await
            .map(Event::Backups)
            .map_err(|error| error.to_string()),
        None => Ok(Event::Backups(Vec::new())),
    }
}
