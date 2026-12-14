//! The worker: owns the session on a tokio thread, runs commands, and reports events.

use std::time::{Duration, SystemTime};

use mihomo_client::Configs;
use tokio::sync::{
    broadcast,
    mpsc::{UnboundedReceiver, UnboundedSender},
    watch,
};
use zone_core::{
    AppPaths, CoreEvent, CoreSettings, CoreSource, CoreState, Critical, DesktopIntegration,
    InstanceMessage, PrimaryInstance, Session, SessionError, Settings, StatsSettings,
    SupervisorError, Switch, UnlockCache, sweep_core_downloads,
};

use super::{
    autostart,
    core_download::{CoreDownloads, Fetched},
    feeds::Feeds,
    hotkeys::{Action, Hotkeys, Report},
    protocol::{Command, Data, Event, Remedy, Severity, WindowRequest},
    replies::CoreGeneration,
    stop::StopRequests,
    tray::Tray,
    unlock::UnlockChecks,
};

/// How long to sleep when no profile update is scheduled.
const IDLE: Duration = Duration::from_secs(60 * 60);
/// How often the worker looks at whether a scheduled backup is due.
const BACKUP_CHECK: Duration = Duration::from_secs(30 * 60);
/// Everything that depends on which profile runs.
pub(super) const RUNNING_CONFIG: [Data; 5] = [
    Data::Configs,
    Data::Proxies,
    Data::ProxyProviders,
    Data::Rules,
    Data::RuleProviders,
];

pub(super) struct Worker {
    pub(super) paths: AppPaths,
    desktop: DesktopIntegration,
    /// `None` while a session restarts, or after it failed to start.
    pub(super) session: Option<Session>,
    pub(super) events: UnboundedSender<Event>,
    pub(super) feeds: Feeds,
    pub(super) tray: Tray,
    /// Followed while the loop waits; replaced whenever the session or its core is replaced.
    state: Option<watch::Receiver<CoreState>>,
    core_events: Option<broadcast::Receiver<CoreEvent>>,
    hotkeys: Hotkeys,
    /// Permits for delay tests, shared by all of them.
    pub(super) delay_tests: std::sync::Arc<tokio::sync::Semaphore>,
    /// When this process last tried a scheduled backup; see [`Worker::backup_if_due`].
    pub(super) last_scheduled_backup: Option<SystemTime>,
    /// Held through steps a stop must let finish.
    pub(super) critical: Critical,
    /// Advanced whenever the core the window sees through this worker is replaced.
    pub(super) core: CoreGeneration,
    /// Commands the worker queues for itself, behind the window's.
    pub(super) requeue: UnboundedSender<Command>,
    /// The unlock checks running, which the unlock group keeps its node for.
    pub(super) unlock_checks: UnlockChecks,
    /// The `/configs` the core reported when last asked, which the tray shows the mode and TUN
    /// from, as the window does; `None` before that and after an ask that failed.
    pub(super) reported: Option<Configs>,
    /// The core download running, or waiting for the user (`bridge::core_download`).
    pub(super) downloads: CoreDownloads,
}

/// What reaches the worker: commands from the window and the tray, and the requests to stop,
/// from the window or a signal, which must get through while a command still runs.
pub(super) struct Inbox {
    pub(super) commands: UnboundedReceiver<Command>,
    /// A sender on `commands`, for work the worker hands itself.
    pub(super) requeue: UnboundedSender<Command>,
    /// Made before the core starts, so a signal never finds the process without its handler.
    pub(super) stops: StopRequests,
}

/// Where a turn of the worker's loop leaves it.
enum Turn {
    Continue,
    Stop,
}

impl Worker {
    pub(super) fn notice(&self, severity: Severity, message: impl Into<String>) {
        let _ = self.events.send(Event::Notice(severity, message.into()));
    }

    pub(super) fn send(&self, event: Event) {
        let _ = self.events.send(event);
    }

    /// Start the session and publish everything a window shows first, or why it did not start.
    pub(super) async fn start_session(&mut self) {
        // The window has the reason.
        let _ = self.try_start_session().await;
    }

    /// [`Worker::start_session`], returning why the session did not start.
    ///
    /// The core generation stays: no core ran before, or [`Worker::restart_session`] advanced it
    /// before it stopped the last one.
    pub(super) async fn try_start_session(&mut self) -> Result<(), String> {
        // Critical until the session is kept below, with no await in between: dropped earlier, a
        // core it started would have no owner to stop it.
        let started = {
            let _critical = self.critical.enter().await;
            Session::start(self.paths.clone(), self.desktop.clone()).await
        };
        match started {
            Ok(session) => {
                self.session = Some(session);
                // Whatever ran before, this is a session of its own: counts start again.
                self.feeds.tap.replace_core();
                self.resubscribe();
                self.publish_session();
                // Feeds and the tap first, as after a settings change: the statistics count from
                // the first snapshot, not after the core answered the slower requests below.
                if let Some(session) = &self.session {
                    self.feeds
                        .restart_all(session.client(), &self.core.replies());
                }
                self.refresh_all(&RUNNING_CONFIG).await;
                Ok(())
            }
            Err(error) => {
                tracing::error!(%error, "the session did not start");
                // No session has settings to publish, but the settings page is how the user
                // fixes what stopped the core, so it shows what is on disk.
                let settings = Settings::load(&self.paths.settings_file());
                if let Ok(settings) = &settings {
                    self.send(Event::Settings(Box::new(settings.clone())));
                    // The statistics saved so far stay readable with no core running.
                    self.feeds.tap.configure(settings.core.stats);
                }
                // A core that is not there can be downloaded: none was found, or the downloaded
                // one the settings name is gone, as from a backup restored on another machine.
                let downloaded = self.paths.downloaded_core();
                let remedy = match (&error, settings.map(|settings| settings.core.source)) {
                    (SessionError::Supervisor(SupervisorError::BinaryNotFound), _) => {
                        Remedy::DownloadCore
                    }
                    (
                        _,
                        Ok(CoreSource::Managed {
                            binary: Some(binary),
                        }),
                    ) if binary == downloaded && !downloaded.is_file() => Remedy::DownloadCore,
                    (_, Ok(_) | Err(_)) => Remedy::Settings,
                };
                let reason = error.to_string();
                self.send(Event::StartFailed(reason.clone(), remedy));
                // The download it offers names the latest release.
                match remedy {
                    Remedy::DownloadCore => self.look_up_cores().await,
                    Remedy::Settings => {}
                }
                Err(reason)
            }
        }
    }

    /// Stop the session and start it again from the files on disk, after they were replaced.
    pub(super) async fn restart_session(&mut self) {
        // Before the core stops: what its tasks measure from here on is not the next core's, and
        // the statistics stop counting it whether or not the next one starts.
        self.core.advance();
        self.feeds.tap.pause();
        if let Some(session) = self.session.take() {
            let _critical = self.critical.enter().await;
            session.shutdown().await;
        }
        self.start_session().await;
    }

    /// Follow the current session's core state and events; their current values are
    /// published separately, so only later changes wake the loop.
    pub(super) fn resubscribe(&mut self) {
        let Some(session) = &self.session else {
            return;
        };
        let mut state = session.core_state();
        state.borrow_and_update();
        self.state = Some(state);
        self.core_events = Some(session.subscribe());
    }

    /// Settings, profiles, core state and the system proxy, as the session has them now.
    pub(super) fn publish_session(&mut self) {
        let Some(session) = &self.session else {
            return;
        };
        self.send(Event::Core(session.core_state().borrow().clone()));
        self.send(Event::Settings(Box::new(session.settings().clone())));
        self.send(Event::SystemProxy(session.system_proxy()));
        self.send(profiles_event(session));
        self.tray.update(session, self.reported.as_ref());
        self.hotkeys.bind(&session.settings().ui.hotkeys);
        self.feeds.tap.configure(session.settings().core.stats);
    }

    pub(super) async fn refresh_all(&mut self, data: &[Data]) {
        for data in data {
            self.refresh(*data).await;
        }
    }

    /// Send the window `data` as it is now; data that comes from a session has none to send while
    /// no session runs. The core's `/configs` reaches the tray too.
    pub(super) async fn refresh(&mut self, data: Data) {
        let event = match (data, &self.session) {
            (Data::Configs, Some(session)) => {
                let configs = session.client().configs().await;
                self.reported = configs.as_ref().ok().cloned();
                self.tray.update(session, self.reported.as_ref());
                configs
                    .map(|configs| Event::Configs(Box::new(configs)))
                    .map_err(|error| error.to_string())
            }
            (Data::Proxies, Some(session)) => session
                .client()
                .proxies()
                .await
                .map(Event::Proxies)
                .map_err(|error| error.to_string()),
            (Data::ProxyProviders, Some(session)) => session
                .client()
                .proxy_providers()
                .await
                .map(Event::ProxyProviders)
                .map_err(|error| error.to_string()),
            (Data::Rules, Some(session)) => session
                .client()
                .rules()
                .await
                .map(Event::Rules)
                .map_err(|error| error.to_string()),
            (Data::RuleProviders, Some(session)) => session
                .client()
                .rule_providers()
                .await
                .map(Event::RuleProviders)
                .map_err(|error| error.to_string()),
            (Data::Profiles, Some(session)) => Ok(profiles_event(session)),
            (
                Data::Configs
                | Data::Proxies
                | Data::ProxyProviders
                | Data::Rules
                | Data::RuleProviders
                | Data::Profiles,
                None,
            ) => return,
            // The rest is in files of the home or the servers they name, with or without a core.
            (Data::Backups, _) => match self.backup_settings() {
                Ok(settings) => super::backup::list_backups(&settings).await,
                Err(error) => Err(error),
            },
            (Data::Unlock, _) => {
                match UnlockCache::load(&self.paths.unlock_cache()) {
                    Ok(cache) => cache
                        .results
                        .into_iter()
                        .for_each(|result| self.send(Event::Unlock(result))),
                    Err(error) => tracing::debug!(?data, %error, "refresh failed"),
                }
                return;
            }
            (Data::Autostart, _) => Ok(autostart::event(&self.paths)),
            (Data::CoreRelease, _) => {
                self.look_up_cores().await;
                return;
            }
        };
        match event {
            Ok(event) => self.send(event),
            Err(error) => tracing::debug!(?data, %error, "refresh failed"),
        }
    }

    async fn on_instance(&mut self, message: InstanceMessage) {
        match message {
            InstanceMessage::Show => self.send(Event::Window(WindowRequest::Show)),
            InstanceMessage::ToggleWindow => self.send(Event::Window(WindowRequest::Toggle)),
            InstanceMessage::OpenUrl(link) => self.handle(Command::OpenLink(link)).await,
        }
    }

    async fn on_hotkey(&mut self, report: Report) {
        match report {
            Report::Pressed(Action::ToggleWindow) => {
                self.send(Event::Window(WindowRequest::Toggle));
            }
            Report::Pressed(Action::ToggleSystemProxy) => {
                let next = match self.session.as_ref().map(Session::system_proxy) {
                    Some(Switch::On) => Switch::Off,
                    Some(Switch::Off) | None => Switch::On,
                };
                self.handle(Command::SetSystemProxy(next)).await;
            }
            Report::Unbound(unbound) => unbound
                .iter()
                .for_each(|unbound| self.notice(Severity::Error, unbound.notice())),
        }
    }
}

pub(super) fn profiles_event(session: &Session) -> Event {
    Event::Profiles {
        profiles: session.profiles().list(),
        active: session.profiles().active().map(|profile| profile.id),
    }
}

/// Run the worker until it is asked to stop (see [`StopRequests`]) or the window goes away.
pub(super) async fn run(
    paths: AppPaths,
    desktop: DesktopIntegration,
    mut instance: PrimaryInstance,
    tray: Tray,
    inbox: Inbox,
    events: UnboundedSender<Event>,
) {
    let Inbox {
        mut commands,
        requeue,
        mut stops,
    } = inbox;
    let (hotkey_reports, mut hotkeys) = tokio::sync::mpsc::unbounded_channel();
    let (fetched_cores, mut fetched) = tokio::sync::mpsc::unbounded_channel::<Fetched>();
    let critical = Critical::default();
    // What a download that never finished left, as when the app was killed during one.
    sweep_core_downloads(&paths);
    let feeds = Feeds::new(&paths, events.clone());
    let mut worker = Worker {
        downloads: CoreDownloads::new(fetched_cores),
        tray,
        paths,
        desktop,
        session: None,
        core: CoreGeneration::new(events.clone()),
        unlock_checks: UnlockChecks::new(events.clone()),
        reported: None,
        requeue,
        events,
        feeds,
        state: None,
        core_events: None,
        hotkeys: Hotkeys::new(hotkey_reports),
        delay_tests: std::sync::Arc::new(tokio::sync::Semaphore::new(
            super::delay::DELAY_TESTS_AT_ONCE,
        )),
        last_scheduled_backup: None,
        critical: critical.clone(),
    };
    // Starting is a turn like the others, which a stop drops at its next await once the critical
    // step in it is done: a session it started is kept by then, and stopped below.
    let mut turn = tokio::select! {
        biased;
        _held = stops.arrived(&critical) => Turn::Stop,
        () = worker.start_session() => Turn::Continue,
    };
    let mut backup_check = tokio::time::interval(BACKUP_CHECK);
    backup_check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    while let Turn::Continue = turn {
        let wake = worker
            .session
            .as_ref()
            .and_then(|session| session.next_profile_update(SystemTime::now()))
            .unwrap_or(IDLE);
        // Taken out for the wait so the branches below may borrow the worker; put back after,
        // unless a command replaced them meanwhile.
        let mut state = worker.state.take();
        let mut core_events = worker.core_events.take();
        // Wait for the next thing to do, and do it.
        let next = async {
            tokio::select! {
                command = commands.recv() => match command {
                    Some(command) => {
                        worker.handle(command).await;
                        Turn::Continue
                    }
                    None => Turn::Stop,
                },
                Some(changed) = async { Some(state.as_mut()?.changed().await) } => {
                    let current = state.as_mut().map(|state| state.borrow_and_update().clone());
                    match (changed, current) {
                        (Ok(()), Some(current)) => {
                            let running = matches!(current, CoreState::Running { .. } | CoreState::Attached { .. });
                            worker.send(Event::Core(current));
                            if running {
                                worker.core_answers().await;
                            }
                        }
                        // The supervisor behind this receiver is gone; a new one is followed
                        // once the session resubscribes.
                        (Err(_), _) | (Ok(()), None) => state = None,
                    }
                    Turn::Continue
                }
                Some(received) = async { Some(core_events.as_mut()?.recv().await) } => {
                    match received {
                        Ok(event) => worker.on_core_event(event).await,
                        // What was missed may be an update that reloaded the core.
                        Err(broadcast::error::RecvError::Lagged(_)) => {
                            worker.publish_session();
                            worker.after_profile_change().await;
                        }
                        Err(broadcast::error::RecvError::Closed) => core_events = None,
                    }
                    Turn::Continue
                }
                Some(message) = instance.recv() => {
                    worker.on_instance(message).await;
                    Turn::Continue
                }
                Some(report) = hotkeys.recv() => {
                    worker.on_hotkey(report).await;
                    Turn::Continue
                }
                Some(core) = fetched.recv() => {
                    worker.on_core_fetched(core).await;
                    Turn::Continue
                }
                _ = backup_check.tick() => {
                    worker.backup_if_due().await;
                    Turn::Continue
                }
                () = tokio::time::sleep(wake) => {
                    worker.update_due_profiles().await;
                    Turn::Continue
                }
            }
        };
        // A stop does not wait for the turn, which may be a WebDAV transfer or a subscription
        // fetch with minutes of timeout: the turn is dropped at its next await. That is safe
        // because files are written atomically and a dropped request changes nothing; the steps
        // where it is not are critical, and finish first.
        turn = tokio::select! {
            biased;
            _held = stops.arrived(&critical) => Turn::Stop,
            turn = next => turn,
        };
        if worker.state.is_none() {
            worker.state = state;
        }
        if worker.core_events.is_none() {
            worker.core_events = core_events;
        }
    }
    // The window saves the drafts it still holds and then asks to stop, so that save is queued
    // behind the stop, which wins. The changes queued are written, one after the other onto the
    // settings in effect, but with the settings the core runs on: a core change would relaunch a
    // core that is about to stop, and on the next start it would bypass the check that puts
    // rejected core settings back. Where the core is downloaded from no core checks, so a change
    // of that is kept.
    let queued_commands: Vec<Command> = std::iter::from_fn(|| commands.try_recv().ok()).collect();
    // A clear the user confirmed is done as well, before the totals are written the last time, so
    // what they asked to forget is not written back.
    let clear = queued_commands
        .iter()
        .any(|command| matches!(command, Command::ClearStats));
    let changes: Vec<_> = queued_commands
        .into_iter()
        .filter_map(|command| match command {
            Command::SaveSettings(change) => Some(*change),
            _ => None,
        })
        .collect();
    let queued = changes
        .first()
        .map(|first| {
            let in_effect = match worker.session.as_ref() {
                Some(session) => session.settings().clone(),
                None => Settings::load(&worker.paths.settings_file())
                    .unwrap_or_else(|_| first.base.clone()),
            };
            changes
                .iter()
                .fold(in_effect, |settings, change| change.onto(&settings))
        })
        .map(|settings| match worker.session.as_ref() {
            // What no running core reads is kept as queued: where downloads come from, and how long
            // statistics are kept.
            Some(session) => Settings {
                core: CoreSettings {
                    download: settings.core.download.clone(),
                    stats: StatsSettings {
                        keep: settings.core.stats.keep,
                        ..session.settings().core.stats
                    },
                    ..session.settings().core.clone()
                },
                ..settings
            },
            None => settings,
        });
    if let Some(settings) = queued {
        match settings.save(&worker.paths.settings_file()) {
            // How long statistics are kept holds for the last write too: days a shorter retention
            // no longer keeps are not left on disk until the next start.
            Ok(()) => worker.feeds.tap.configure(settings.core.stats),
            Err(error) => tracing::warn!(%error, "could not save the settings on the way out"),
        }
    }
    if clear && let Err(error) = worker.feeds.tap.clear() {
        tracing::warn!(%error, "could not forget the traffic statistics on the way out");
    }
    worker.feeds.stop_all();
    // A quit never waits for a download: it is dropped, with what it fetched.
    worker.downloads.cancel();
    if let Some(session) = worker.session.take() {
        session.shutdown().await;
    }
    worker.send(Event::Stopped);
}
