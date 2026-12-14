//! What the worker does for each command.

use std::fmt::Display;

use rust_i18n::t;
use zone_core::{DeepLink, IpInfoClient, Settings, Switch, UNLOCK_GROUP};

use super::{
    autostart,
    core_events::runs,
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
    pub(super) fn report<T, E: Display>(&self, result: Result<T, E>) -> Option<T> {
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
            // Forgetting the traffic statistics needs no core either.
            // The core is followed again with a new subscription, so nothing taken before the
            // clear counts after it.
            Command::ClearStats => {
                if self.report(self.feeds.tap.clear()).is_some() {
                    if let Some(session) = &self.session {
                        self.feeds.tap.start(session.client(), &self.core.replies());
                    }
                    self.notice(Severity::Success, t!("notice.stats_cleared"));
                }
                return;
            }
            // Each kind of data says whether it needs a core; opening a page asks for its data
            // before anything has started, so a missing core is nothing to report.
            Command::Refresh(data) => {
                self.refresh(data).await;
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
                        // Where the core is downloaded from is no change of the core.
                        match settings.core.runs_alike(&core_before) {
                            true => {}
                            false => self.core.advance(),
                        }
                        // Another source or controller relaunches the core (`session::change`),
                        // whose counts start again. Marked before, as for Restart Core: one that
                        // fails to take over brings the previous managed core back as another
                        // process, and the tap may fold a snapshot of either meanwhile. One refused
                        // costs a snapshot's worth of attribution, never a wrong count.
                        if settings.core.source != core_before.source
                            || settings.core.controller != core_before.controller
                        {
                            self.feeds.tap.replace_core();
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
                            && self.session.as_ref().is_some_and(|session| {
                                session.settings().core.runs_alike(&core_before)
                            });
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
                    Some(DeepLink::InstallConfig { url, name }) => {
                        Command::ImportProfile { url, name }
                    }
                    None => {
                        self.notice(Severity::Error, t!("notice.bad_link", link = link));
                        return;
                    }
                }
            }
            command => command,
        };
        // Backups need no core: see `bridge::backup`.
        let Some(command) = self.handle_backup(command).await else {
            return;
        };
        // Nor does a core download: see `bridge::core_download`.
        let Some(command) = self.handle_core_download(command).await else {
            return;
        };
        let Some(session) = self.session.as_mut() else {
            match command {
                // Answered even without a core, so the window stops showing it as running.
                Command::TestDelay(target) => self.test_delay(target),
                _ => self.notice(Severity::Error, t!("notice.core_not_running")),
            }
            return;
        };
        match command {
            // The core switches before the copies of its config the app keeps follow: the steps
            // that hand the core a config or restart it are critical, and finish before a stop.
            Command::SetMode(mode) => {
                let done = {
                    let _critical = self.critical.enter().await;
                    session.set_mode(mode).await
                };
                if self.report(done).is_some() {
                    self.publish_session();
                    self.refresh(Data::Configs).await;
                }
            }
            // The checks on a chosen node go through the unlock group: another node picked while
            // one runs would take the rest of its requests, and its result would mix two nodes.
            Command::Select { group, member } => {
                match group == UNLOCK_GROUP && self.unlock_checks.any() {
                    true => self.notice(Severity::Error, t!("notice.unlock_node_busy")),
                    false => {
                        let done = session.client().select(&group, &member).await;
                        self.report(done);
                        self.refresh(Data::Proxies).await;
                    }
                }
            }
            Command::TestDelay(target) => self.test_delay(target),
            Command::Unfix(group) => {
                let done = session.client().unfix(&group).await;
                self.report(done);
                self.refresh(Data::Proxies).await;
            }
            // A config the core is handed can have a node of the same name that is another node:
            // what tasks measure through the config it runs falls silent first, as before a core
            // change.
            Command::ActivateProfile(id) => {
                self.core.advance();
                let done = {
                    let _critical = self.critical.enter().await;
                    session.activate_profile(&id).await
                };
                self.report(done);
                self.after_profile_change().await;
            }
            Command::ImportProfile { url, name } => {
                let imported = session.import_profile(&url, name).await;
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
                if self.report(added).is_some() {
                    self.send(Event::LocalProfileAdded { name, yaml });
                }
                self.refresh(Data::Profiles).await;
            }
            Command::UpdateProfile(id) => {
                match runs(session, &id) {
                    false => {}
                    true => self.core.advance(),
                }
                let updated = session.update_profile(&id, &self.critical).await;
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
                match remote.iter().any(|id| runs(session, id)) {
                    false => {}
                    true => self.core.advance(),
                }
                for id in remote {
                    let updated = match self.session.as_mut() {
                        Some(session) => session.update_profile(&id, &self.critical).await,
                        None => return,
                    };
                    self.report(updated);
                }
                self.after_profile_change().await;
            }
            Command::RemoveProfile(id) => {
                match runs(session, &id) {
                    false => {}
                    true => self.core.advance(),
                }
                let removed = {
                    let _critical = self.critical.enter().await;
                    session.remove_profile(&id).await
                };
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
                self.core.advance();
                let applied = {
                    let _critical = self.critical.enter().await;
                    session.reload_config().await
                };
                if self.report(applied).is_some() {
                    self.notice(Severity::Success, t!("notice.config_reloaded"));
                }
                self.after_profile_change().await;
            }
            Command::SetSystemProxy(switch) => {
                let done = {
                    let _critical = self.critical.enter().await;
                    session.set_system_proxy(switch).await
                };
                self.report(done);
                self.publish_session();
            }
            // The switch shows what the core runs, so the core gets the state asked for even when
            // the settings hold it already, and may take another config for it: what tasks
            // measure through the config before falls silent first, as before a core change.
            Command::SetTun(switch) => {
                self.core.advance();
                let set = {
                    let _critical = self.critical.enter().await;
                    session.set_tun(switch).await
                };
                self.report(set);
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
            // the new one. An attached core comes back on another mixed port, which the system
            // proxy follows, or turns off at when the desktop refuses. It also comes back on the
            // config it was started with, its own mode in it, and tells no state change that
            // would fetch that: what it runs is fetched here, also when the restart or handing
            // it the active profile failed, since the process may have restarted all the same.
            Command::RestartCore => {
                self.core.advance();
                self.feeds.tap.replace_core();
                let restarted = {
                    let _critical = self.critical.enter().await;
                    session.restart_core().await
                };
                self.report(restarted);
                self.after_profile_change().await;
            }
            // Both go through a port of the current core, and report only while it is still the
            // worker's: the answer of a core replaced meanwhile describes another way out.
            Command::CheckUnlock { services, route } => self.check_unlock(services, route).await,
            Command::LookupIp => {
                let address = session.mixed_address().await;
                let replies = self.core.replies();
                tokio::spawn(async move {
                    let found = match address
                        .map(|address| IpInfoClient::through_mixed_port(&address))
                    {
                        Ok(Ok(client)) => client.lookup().await.map_err(|error| error.to_string()),
                        Ok(Err(error)) => Err(error.to_string()),
                        Err(error) => Err(error.to_string()),
                    };
                    let _ = replies.send(Event::IpInfo(found));
                });
            }
            // Handled before the core is needed: autostart directly, a link as an import, and
            // data, settings, feeds, backups, core downloads and the statistics with or without a
            // core.
            Command::SetAutostart(_)
            | Command::ClearStats
            | Command::OpenLink(_)
            | Command::Refresh(_)
            | Command::SaveSettings(_)
            | Command::Watch(..)
            | Command::ExportBackup(_)
            | Command::ImportBackup(_)
            | Command::UploadBackup
            | Command::RestoreBackup(_)
            | Command::DeleteBackup(_)
            | Command::DownloadCore(_)
            | Command::ConfirmUnverifiedCore
            | Command::CancelCoreDownload => {}
        }
    }

    /// The core may run another config: show it, with the profiles and the system proxy. Handing
    /// the core a config can move its mixed port, and the system proxy follows it there, or is
    /// off when the desktop refused to follow, whether or not the core took the config.
    ///
    /// The core generation moved on before the core was handed a config, which silenced the
    /// feeds: they start again on the new one.
    pub(super) async fn after_profile_change(&mut self) {
        if let Some(session) = &self.session {
            self.send(profiles_event(session));
            self.send(Event::SystemProxy(session.system_proxy()));
            self.tray.update(session, self.reported.as_ref());
            self.feeds
                .restart_all(session.client(), &self.core.replies());
        }
        self.refresh_all(&RUNNING_CONFIG).await;
    }

    /// A settings change may have relaunched the core: follow the new one. The core generation
    /// moved on before the change, if it changed the core.
    pub(super) async fn after_settings_change(&mut self) {
        self.resubscribe();
        self.publish_session();
        if let Some(session) = &self.session {
            self.feeds
                .restart_all(session.client(), &self.core.replies());
        }
        self.refresh_all(&RUNNING_CONFIG).await;
    }
}
