//! The worker: owns the session on a tokio thread, runs commands, and reports events.

use std::time::{Duration, SystemTime};

use rust_i18n::t;
use tokio::{
    signal::unix::{SignalKind, signal},
    sync::{
        broadcast,
        mpsc::{UnboundedReceiver, UnboundedSender},
        watch,
    },
};
use zone_core::{
    AppPaths, CoreEvent, CoreState, DeepLink, DesktopIntegration, HotkeySettings, InstanceMessage,
    PrimaryInstance, Session, Settings, Switch, UnlockCache,
};

use super::{
    autostart,
    feeds::Feeds,
    hotkeys::{Action, Hotkeys},
    protocol::{Command, Data, Event, Severity, WindowRequest},
    tray::Tray,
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
    /// The shortcuts `hotkeys` registered, so a save that leaves them alone does not re-bind
    /// them (on Wayland that asks the user again).
    bound_hotkeys: Option<HotkeySettings>,
    hotkey_presses: UnboundedSender<Action>,
    /// Permits for delay tests, shared by all of them.
    pub(super) delay_tests: std::sync::Arc<tokio::sync::Semaphore>,
    /// When this process last tried a scheduled backup; see [`Worker::backup_if_due`].
    pub(super) last_scheduled_backup: Option<SystemTime>,
}

impl Worker {
    pub(super) fn notice(&self, severity: Severity, message: impl Into<String>) {
        let _ = self.events.send(Event::Notice(severity, message.into()));
    }

    pub(super) fn send(&self, event: Event) {
        let _ = self.events.send(event);
    }

    /// Start the session and publish everything a window shows first.
    pub(super) async fn start_session(&mut self) {
        match Session::start(self.paths.clone(), self.desktop).await {
            Ok(session) => {
                self.session = Some(session);
                self.resubscribe();
                self.publish_session();
                self.refresh_all(&RUNNING_CONFIG).await;
                if let Some(session) = &self.session {
                    self.feeds.restart_all(session.client(), &self.events);
                }
            }
            Err(error) => {
                tracing::error!(%error, "the session did not start");
                // No session has settings to publish, but the settings page is how the user
                // fixes what stopped the core, so it shows what is on disk.
                if let Ok(settings) = Settings::load(&self.paths.settings_file()) {
                    self.send(Event::Settings(Box::new(settings)));
                }
                self.send(Event::StartFailed(error.to_string()));
            }
        }
    }

    /// Stop the session and start it again from the files on disk, after they were replaced.
    pub(super) async fn restart_session(&mut self) {
        if let Some(session) = self.session.take() {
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
        self.tray.update(session);
        let wanted = session.settings().ui.hotkeys.clone();
        if self.bound_hotkeys.as_ref() != Some(&wanted) {
            self.hotkeys = Hotkeys::none();
            self.hotkeys = Hotkeys::start(&wanted, self.hotkey_presses.clone());
            self.bound_hotkeys = Some(wanted);
        }
    }

    pub(super) async fn refresh_all(&self, data: &[Data]) {
        for data in data {
            self.refresh(*data).await;
        }
    }

    pub(super) async fn refresh(&self, data: Data) {
        let Some(session) = &self.session else {
            return;
        };
        let client = session.client();
        let event = match data {
            Data::Configs => client
                .configs()
                .await
                .map(|configs| Event::Configs(Box::new(configs)))
                .map_err(|error| error.to_string()),
            Data::Proxies => client
                .proxies()
                .await
                .map(Event::Proxies)
                .map_err(|error| error.to_string()),
            Data::ProxyProviders => client
                .proxy_providers()
                .await
                .map(Event::ProxyProviders)
                .map_err(|error| error.to_string()),
            Data::Rules => client
                .rules()
                .await
                .map(Event::Rules)
                .map_err(|error| error.to_string()),
            Data::RuleProviders => client
                .rule_providers()
                .await
                .map(Event::RuleProviders)
                .map_err(|error| error.to_string()),
            Data::Profiles => Ok(profiles_event(session)),
            Data::Backups => super::handle::list_backups(session).await,
            Data::Unlock => {
                match UnlockCache::load(&self.paths.unlock_cache()) {
                    Ok(cache) => cache
                        .results
                        .into_iter()
                        .for_each(|result| self.send(Event::Unlock(result))),
                    Err(error) => tracing::debug!(?data, %error, "refresh failed"),
                }
                return;
            }
            Data::Autostart => Ok(autostart::event()),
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
            InstanceMessage::OpenUrl(link) => {
                self.send(Event::Window(WindowRequest::Show));
                match DeepLink::parse(&link) {
                    Some(DeepLink::InstallConfig { url, .. }) => {
                        self.handle(Command::ImportProfile(url)).await;
                    }
                    None => self.notice(Severity::Error, t!("notice.bad_link", link = link)),
                }
            }
        }
    }

    async fn on_hotkey(&mut self, action: Action) {
        match action {
            Action::ToggleWindow => self.send(Event::Window(WindowRequest::Toggle)),
            Action::ToggleSystemProxy => {
                let next = match self.session.as_ref().map(Session::system_proxy) {
                    Some(Switch::On) => Switch::Off,
                    Some(Switch::Off) | None => Switch::On,
                };
                self.handle(Command::SetSystemProxy(next)).await;
            }
        }
    }

    fn on_core_event(&self, event: CoreEvent) {
        match event {
            CoreEvent::ProfileUpdated { .. } => {
                if let Some(session) = &self.session {
                    self.send(profiles_event(session));
                }
            }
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
            }
            CoreEvent::Notice { message } => self.notice(Severity::Info, message),
        }
    }
}

pub(super) fn profiles_event(session: &Session) -> Event {
    Event::Profiles {
        profiles: session.profiles().list(),
        active: session.profiles().active().map(|profile| profile.id),
    }
}

/// Run the worker until the window sends [`Command::Quit`] or goes away.
pub(super) async fn run(
    paths: AppPaths,
    desktop: DesktopIntegration,
    mut instance: PrimaryInstance,
    mut commands: UnboundedReceiver<Command>,
    commands_for_tray: UnboundedSender<Command>,
    events: UnboundedSender<Event>,
) {
    let (hotkey_presses, mut hotkeys) = tokio::sync::mpsc::unbounded_channel();
    let mut worker = Worker {
        tray: Tray::start(commands_for_tray, events.clone()).await,
        paths,
        desktop,
        session: None,
        events,
        feeds: Feeds::default(),
        state: None,
        core_events: None,
        hotkeys: Hotkeys::none(),
        bound_hotkeys: None,
        hotkey_presses,
        delay_tests: std::sync::Arc::new(tokio::sync::Semaphore::new(
            super::handle::DELAY_TESTS_AT_ONCE,
        )),
        last_scheduled_backup: None,
    };
    worker.start_session().await;
    let mut backup_check = tokio::time::interval(BACKUP_CHECK);
    backup_check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // A signal quits like the tray's Quit, so the core stops and the proxy is restored.
    let mut terminate = signal(SignalKind::terminate()).ok();
    let mut interrupt = signal(SignalKind::interrupt()).ok();
    loop {
        let wake = worker
            .session
            .as_ref()
            .and_then(|session| session.next_profile_update(SystemTime::now()))
            .unwrap_or(IDLE);
        // Taken out for the wait so the branches below may borrow the worker; put back after,
        // unless a command replaced them meanwhile.
        let mut state = worker.state.take();
        let mut core_events = worker.core_events.take();
        tokio::select! {
            command = commands.recv() => match command {
                Some(Command::Quit) | None => break,
                Some(command) => worker.handle(command).await,
            },
            Some(changed) = async { Some(state.as_mut()?.changed().await) } => {
                let current = state.as_mut().map(|state| state.borrow_and_update().clone());
                match (changed, current) {
                    (Ok(()), Some(current)) => {
                        let running = matches!(current, CoreState::Running { .. } | CoreState::Attached { .. });
                        worker.send(Event::Core(current));
                        if running {
                            worker.refresh_all(&RUNNING_CONFIG).await;
                        }
                    }
                    // The supervisor behind this receiver is gone; a new one is followed once
                    // the session resubscribes.
                    (Err(_), _) | (Ok(()), None) => state = None,
                }
            }
            Some(received) = async { Some(core_events.as_mut()?.recv().await) } => {
                match received {
                    Ok(event) => worker.on_core_event(event),
                    Err(broadcast::error::RecvError::Lagged(_)) => worker.publish_session(),
                    Err(broadcast::error::RecvError::Closed) => core_events = None,
                }
            }
            Some(message) = instance.recv() => worker.on_instance(message).await,
            Some(action) = hotkeys.recv() => worker.on_hotkey(action).await,
            Some(()) = async { terminate.as_mut()?.recv().await } => {
                worker.send(Event::Window(WindowRequest::Quit));
            }
            Some(()) = async { interrupt.as_mut()?.recv().await } => {
                worker.send(Event::Window(WindowRequest::Quit));
            }
            _ = backup_check.tick() => worker.backup_if_due().await,
            () = tokio::time::sleep(wake) => {
                if let Some(session) = worker.session.as_mut() {
                    session.update_due_profiles(SystemTime::now()).await;
                }
            }
        }
        if worker.state.is_none() {
            worker.state = state;
        }
        if worker.core_events.is_none() {
            worker.core_events = core_events;
        }
    }
    worker.feeds.stop_all();
    if let Some(session) = worker.session.take() {
        session.shutdown().await;
    }
    worker.send(Event::Stopped);
}
