//! The running app core: settings, profiles, the supervised core and the system proxy, kept
//! consistent with each other. The GUI's bridge thread and the headless probe both own one.

mod change;
mod compose;
mod detect;
mod launch;
mod listening;
mod mode;
mod own_config;
mod ports;
mod reach;
mod relaunch;
mod shared_dir;
mod system_proxy;
mod tun;
mod updates;

use std::sync::Mutex;

use mihomo_client::Client;
use tokio::sync::{broadcast, watch};

use self::change::Change;
use crate::{
    AppPaths, Critical, ProxyAddress,
    events::{CoreEvent, CoreState},
    overlay::OverlayError,
    profiles::{Profile, ProfileError, ProfileId, ProfileName, ProfileStore},
    runtime::{RuntimeError, ValidationError},
    settings::{ConfigDelivery, CoreSource, Settings, SettingsError},
    supervisor::{Supervisor, SupervisorError},
    sysproxy::{
        Claim, DesktopProxy, ManualProxy, ProxyOwner, Restoration, SysProxyError,
        disable_system_proxy, recover_system_proxy,
    },
};

/// Whether the session may touch the desktop's proxy settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DesktopIntegration {
    /// Use the desktop's proxy backend when one is detected.
    Detect,
    /// Never touch the desktop: tests, probes, and users who set the proxy themselves.
    Disabled,
    /// This backend in place of the one this machine's desktop calls for: for callers that run
    /// the desktop's tools their own way, such as tests that point GNOME's at a throwaway keyfile.
    /// `owner` is the file the homes that change that desktop share, in place of the user's.
    Backend {
        proxy: DesktopProxy,
        owner: ProxyOwner,
    },
}

/// On or off, for the system proxy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Switch {
    On,
    Off,
}

/// Why a session operation failed.
#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error(transparent)]
    Settings(#[from] SettingsError),
    #[error(transparent)]
    Profile(#[from] ProfileError),
    #[error(transparent)]
    Overlay(#[from] OverlayError),
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
    #[error("mihomo rejected the new config: {0}")]
    Validation(#[from] ValidationError),
    #[error(transparent)]
    Supervisor(#[from] SupervisorError),
    #[error("the core did not accept the change: {0}")]
    Core(#[from] mihomo_client::Error),
    /// An attached core runs its own config while no profile is active, and these settings only
    /// reach it in a config the app hands it.
    #[error(
        "the attached core runs its own config, so {0} cannot change while it runs; activate a \
         profile to change it"
    )]
    NeedsProfile(String),
    /// An attached core opens its TCP controller and takes its secret when it starts, and a config
    /// the app delivers does not change either, so the app has no way to.
    #[error(
        "an attached core opens its TCP controller and takes its secret when it starts, so the app \
         cannot change them; set them in that core's own config"
    )]
    AttachedController,
    /// An attached core took a change of these keys but did not apply it, such as TUN without
    /// the rights to open a device; it was put back as it was.
    #[error("the attached core did not apply {0}; its log says why")]
    NotApplied(String),
    /// The mixed port and the unlock check port are one port, which only one listener can have.
    #[error("the mixed port and the unlock check port cannot both be {0}")]
    SamePort(u16),
    /// A port the new config listens on is taken by another program, so the core was not
    /// reloaded and runs the config it ran before.
    #[error("the core keeps its config, because {0}")]
    PortTaken(String),
    /// The core took a new config but did not open these of its listeners, or its TUN device; it
    /// was put back on the config it ran before, where the app has a copy of that.
    #[error("the core did not open {0}; its log says why")]
    NotListening(String),
    #[error(transparent)]
    SystemProxy(#[from] SysProxyError),
    #[error("this desktop's proxy settings are not supported; point apps at {0}")]
    NoDesktopProxy(ProxyAddress),
    /// The attached core runs on another machine and does not accept connections from this one,
    /// or the app has no address of it to connect to, so nothing here can use its listeners.
    #[error("the attached core at {host} does not accept connections from this machine")]
    CoreNotReachable { host: String },
    /// The core reports no mixed port open to point the system proxy, the checks or a profile
    /// fetch at: an attached core's own config opens none, or the listener did not open.
    #[error("the core has no mixed port open")]
    NoMixedPort,
    /// The core the system proxy pointed at was replaced by one with no mixed port open, or none
    /// this machine can reach, so the desktop has its own proxy settings back.
    #[error(
        "the core serves no mixed port this machine can reach, so the system proxy was turned off"
    )]
    SystemProxyOff,
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// One running core with everything the app keeps in sync around it.
#[derive(Debug)]
pub struct Session {
    paths: AppPaths,
    settings: Settings,
    profiles: ProfileStore,
    supervisor: Supervisor,
    desktop: Option<system_proxy::Desktop>,
    /// Where the desktop's proxy points while this session has it on.
    system_proxy: Option<ManualProxy>,
    /// The desktop's proxy, held while this home has it on, or its settings to put back.
    proxy_claim: Option<Claim>,
    events: broadcast::Sender<CoreEvent>,
    /// Holds the notices sent while starting, when nobody could subscribe yet, for the first
    /// [`Session::subscribe`].
    startup_events: Mutex<Option<broadcast::Receiver<CoreEvent>>>,
    retries: updates::Retries,
}

impl Session {
    /// Undo a system proxy left behind by a crash, load settings and profiles, start or attach
    /// to the core with the active profile, and turn the system proxy on if the user wants it.
    ///
    /// The crash recovery comes first and needs only the restore file, so a desktop left pointing
    /// at a core that died with the last run is put back even when the app's own files no longer
    /// load and the start fails.
    pub async fn start(paths: AppPaths, desktop: DesktopIntegration) -> Result<Self, SessionError> {
        let backend = match desktop {
            DesktopIntegration::Detect => DesktopProxy::detect()
                .zip(ProxyOwner::for_user())
                .map(|(proxy, owner)| system_proxy::Desktop { proxy, owner }),
            DesktopIntegration::Disabled => None,
            DesktopIntegration::Backend { proxy, owner } => {
                Some(system_proxy::Desktop { proxy, owner })
            }
        };
        Self::boot(paths, backend).await
    }

    #[tracing::instrument(skip_all, fields(home = %paths.home().display()), err)]
    async fn boot(
        paths: AppPaths,
        desktop: Option<system_proxy::Desktop>,
    ) -> Result<Self, SessionError> {
        let (events, startup_events) = broadcast::channel(64);
        // Put back under the desktop's claim, and not while another home holds the proxy: that
        // one took it over, and the desktop is its now.
        if let Some(desktop) = &desktop
            && paths.sysproxy_restore_file().exists()
        {
            match desktop.claim(&paths).await {
                Ok(claim) => {
                    let restored = recover_system_proxy(&paths, &desktop.proxy).await;
                    claim.release();
                    if let Restoration::Restored = restored? {
                        let _ = events.send(CoreEvent::Notice {
                            message: "Restored the system proxy left on by an earlier run.".into(),
                        });
                    }
                }
                Err(SessionError::SystemProxy(error @ SysProxyError::HeldByAnotherHome { .. })) => {
                    tracing::warn!(%error, "not restoring the system proxy an earlier run left on");
                }
                Err(error) => return Err(error),
            }
        }
        paths.create_private_dirs()?;
        crate::backup::finish_interrupted_restore(&paths)?;
        let settings = detect::service_source(
            Settings::load(&paths.settings_file())?,
            &paths.settings_file(),
            &detect::NIXOS_SERVICE,
        )
        .await?;
        let profiles = ProfileStore::open(paths.clone())?;
        let supervisor = launch::start(&paths, &settings, &profiles, &events).await?;
        let wanted = match settings.system_proxy.enable {
            true => Switch::On,
            false => Switch::Off,
        };
        let mut session = Self {
            paths,
            settings,
            profiles,
            supervisor,
            desktop,
            system_proxy: None,
            proxy_claim: None,
            events,
            startup_events: Mutex::new(Some(startup_events)),
            retries: updates::Retries::default(),
        };
        if let Err(error) = session.apply_system_proxy(wanted).await {
            let _ = session.events.send(CoreEvent::Notice {
                message: format!("The system proxy could not be turned on: {error}"),
            });
        }
        Ok(session)
    }

    pub fn paths(&self) -> &AppPaths {
        &self.paths
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// The profile store, for reads and edits that do not change what the core runs (rename,
    /// reorder, update policy). Use the session's methods for anything that does.
    pub fn profiles(&self) -> &ProfileStore {
        &self.profiles
    }

    pub fn client(&self) -> &Client {
        self.supervisor.client()
    }

    pub fn core_state(&self) -> watch::Receiver<CoreState> {
        self.supervisor.state()
    }

    /// Recent output of a managed core.
    pub fn core_output(&self) -> Vec<String> {
        self.supervisor.output()
    }

    /// Follow background events; the first receiver also gets the notices sent while starting,
    /// such as a system proxy restored after a crash.
    pub fn subscribe(&self) -> broadcast::Receiver<CoreEvent> {
        self.startup_events
            .lock()
            .ok()
            .and_then(|mut first| first.take())
            .unwrap_or_else(|| self.events.subscribe())
    }

    /// Rebuild the runtime config and hand it to the core.
    ///
    /// An attached core with no active profile that took no config from the app runs its own,
    /// and is left on it until the user picks a profile; [`Session::save_settings`] patches
    /// settings changes into it instead. One that took a config from the app, such as the profile
    /// that was active until it was deleted, gets the direct-only config a managed core runs
    /// without a profile, so that it stops routing through that profile.
    async fn apply_config(&self) -> Result<(), SessionError> {
        match (
            &self.settings.core.source,
            self.profiles.active(),
            self.supervisor.last_config(),
        ) {
            (CoreSource::Attach { .. }, None, None) => Ok(()),
            (CoreSource::Managed { .. }, _, _)
            | (CoreSource::Attach { .. }, Some(_), _)
            | (CoreSource::Attach { .. }, None, Some(_)) => {
                let yaml = compose::compose(&self.paths, &self.settings, &self.profiles)?;
                compose::deliver(&self.paths, &self.settings, &self.supervisor, &yaml).await
            }
        }
    }

    /// Make `id` the active profile; if the core rejects it, the previous one stays active.
    ///
    /// The first profile an attached core runs replaces its own config and with it the mixed
    /// port, so a system proxy that is on follows it there. It does so whether the activation
    /// worked or not, as [`Session::reload_config`] does: a core that took the config and did
    /// not open all of its ports serves the new mixed port, when it took no config of the app's
    /// before that it could be put back on.
    pub async fn activate_profile(&mut self, id: &ProfileId) -> Result<(), SessionError> {
        let previous = self.profiles.active().map(|profile| profile.id);
        self.profiles.set_active(id)?;
        let applied = self.apply_config().await;
        self.follow_core_port().await;
        match applied {
            Ok(()) => Ok(()),
            Err(error) => {
                match previous {
                    Some(previous) => self.profiles.set_active(&previous)?,
                    None => self.profiles.clear_active()?,
                }
                Err(error)
            }
        }
    }

    /// Import a subscription called `name`, falling back to the core's own proxy when a direct
    /// fetch fails.
    pub async fn import_profile(
        &self,
        url: &str,
        name: ProfileName,
    ) -> Result<Profile, SessionError> {
        Ok(self
            .profiles
            .import_remote(url, name, &self.settings.profiles, self.fetch_route().await)
            .await?)
    }

    /// Fetch a subscription again, and reload the core if it is the active profile
    /// ([`Session::reload_if_active`]).
    ///
    /// Only the reload is `critical`: the fetch, which may wait on the network for minutes,
    /// changes nothing until its content is written in one step, and may be dropped before.
    pub async fn update_profile(
        &mut self,
        id: &ProfileId,
        critical: &Critical,
    ) -> Result<Profile, SessionError> {
        let profile = self
            .profiles
            .update(id, &self.settings.profiles, self.fetch_route().await)
            .await?;
        let _critical = critical.enter().await;
        self.reload_if_active(id).await?;
        Ok(profile)
    }

    /// Replace a profile's YAML, and reload the core if it is the active profile
    /// ([`Session::reload_if_active`]).
    pub async fn edit_profile(&mut self, id: &ProfileId, yaml: &str) -> Result<(), SessionError> {
        self.profiles.replace_content(id, yaml)?;
        self.reload_if_active(id).await
    }

    /// Build the runtime config again from the active profile and its overlay, which may have
    /// been edited outside the app, hand it to the core, and point a system proxy that is on at
    /// the mixed port the core serves then.
    ///
    /// The reload can move that port: an attached core that kept its own config because the
    /// profile's did not reach it takes the settings' port once the new content does. The proxy
    /// follows whether the reload worked or not, since it is pointed at the port the core
    /// reports, and is left alone when that did not move.
    pub async fn reload_config(&mut self) -> Result<(), SessionError> {
        let reloaded = self.apply_config().await;
        self.follow_core_port().await;
        reloaded
    }

    /// [`Session::reload_config`] after profile `id`'s content changed, if it is the active
    /// profile.
    async fn reload_if_active(&mut self, id: &ProfileId) -> Result<(), SessionError> {
        match self.profiles.active() {
            Some(active) if active.id == *id => self.reload_config().await,
            Some(_) | None => Ok(()),
        }
    }

    /// Delete a profile; deleting the active one leaves the core on direct-only rules, and a
    /// system proxy that is on at the port the core then reports, whether that config took or
    /// not, as [`Session::reload_config`] has it. An attached core gets the direct-only config
    /// only if it ran the deleted profile, or another config of the app's: one that never took
    /// one runs its own and keeps it ([`Session::apply_config`]).
    pub async fn remove_profile(&mut self, id: &ProfileId) -> Result<(), SessionError> {
        let was_active = self
            .profiles
            .active()
            .is_some_and(|active| active.id == *id);
        self.profiles.remove(id)?;
        match was_active {
            true => {
                let applied = self.apply_config().await;
                self.follow_core_port().await;
                applied
            }
            false => Ok(()),
        }
    }

    /// Restart the core: a managed process is replaced, an attached core restarts itself.
    ///
    /// A managed core starts again on `runtime.yaml`, the config it ran. An attached core comes
    /// back on the config it was started with: a shared-directory service on the `config.yaml`
    /// the app wrote, a core that took payloads on its own, and with its own mixed port. That one
    /// is handed the active profile again, built and checked as at a start ([`Session::start`]).
    /// A system proxy that is on follows the mixed port an attached core reports then, whether
    /// the profile reached it or not.
    pub async fn restart_core(&mut self) -> Result<(), SessionError> {
        self.supervisor.restart().await?;
        match &self.settings.core.source {
            CoreSource::Managed { .. } => Ok(()),
            CoreSource::Attach {
                delivery: ConfigDelivery::SharedDir { .. },
                ..
            } => {
                self.follow_core_port().await;
                Ok(())
            }
            CoreSource::Attach {
                delivery: ConfigDelivery::Payload,
                ..
            } => {
                // A payload is lost with the process: a mode change or a rollback must not take
                // the one before the restart for what the core runs.
                self.supervisor.forget_config();
                let delivered = self.apply_config().await;
                self.follow_core_port().await;
                delivered
            }
        }
    }

    /// Save `next` and bring the core and the system proxy in line with it.
    ///
    /// A different core source, or a different TCP controller or secret of a managed core,
    /// relaunches the core, since mihomo opens its controller and sets its secret only as it
    /// starts; other core settings reload the config. An attached core refuses a change of either
    /// before anything is saved ([`SessionError::AttachedController`]): it starts them itself. An
    /// attached core that runs its own config, with no profile active and no config of the app's
    /// delivered ([`Session::apply_config`]), gets the changed keys patched in instead, which
    /// last only until that core restarts; settings a patch cannot change fail. If the core does
    /// not take the change, the previous settings stay, on disk too, so the next start does not
    /// build the refused config again; a system proxy that is on still follows the mixed port the
    /// core reports then, which a config the core took and did not open all of can have moved
    /// ([`Session::reload_config`]).
    pub async fn save_settings(&mut self, next: Settings) -> Result<(), SessionError> {
        // The one pair of ports the settings alone show to clash, whatever core runs: a managed
        // core's preflight finds it too, but an attached one is not checked for ports.
        (next.core.unlock_port != next.core.mixed_port)
            .then_some(())
            .ok_or(SessionError::SamePort(next.core.mixed_port))?;
        // Before anything is written: a change the core cannot take is refused as it is.
        let change = Change::of(&self.settings.core, &next.core)?;
        next.save(&self.paths.settings_file())?;
        let previous = std::mem::replace(&mut self.settings, next);
        // Where the proxy points follows the bypass list and what the core serves and who it
        // accepts: any change of the core's settings can move that, such as LAN access closing
        // the address this machine reached it at.
        let proxy_may_move = previous.system_proxy.bypass != self.settings.system_proxy.bypass
            || previous.core != self.settings.core;
        let changed = match change {
            Change::Relaunch => self.relaunch(previous).await,
            Change::Reload => {
                // A core that runs a config of the app's, the direct-only one included, gets it
                // rebuilt; only one that runs its own is patched.
                let applied = match (
                    &self.settings.core.source,
                    self.profiles.active(),
                    self.supervisor.last_config(),
                ) {
                    (CoreSource::Attach { .. }, None, None) => {
                        own_config::apply(self.client(), &previous.core, &self.settings.core).await
                    }
                    (CoreSource::Managed { .. }, _, _)
                    | (CoreSource::Attach { .. }, Some(_), _)
                    | (CoreSource::Attach { .. }, None, Some(_)) => self.apply_config().await,
                };
                match applied {
                    Ok(()) => Ok(()),
                    // The core did not take the new settings, so the session keeps the previous
                    // ones even when they cannot be written back; that error is the one to tell,
                    // once the system proxy below has followed the core.
                    Err(error) => {
                        let kept = previous.save(&self.paths.settings_file());
                        self.settings = previous;
                        kept.map_err(SessionError::from).and(Err(error))
                    }
                }
            }
            Change::Nothing => Ok(()),
        };
        match changed {
            Ok(()) => {
                let wanted = match self.settings.system_proxy.enable {
                    true => Switch::On,
                    false => Switch::Off,
                };
                match (wanted, self.system_proxy(), proxy_may_move) {
                    (Switch::On, Switch::Off, _) | (Switch::Off, Switch::On, _) => {
                        self.apply_system_proxy(wanted).await
                    }
                    (Switch::On, Switch::On, true) => self.repoint_system_proxy().await,
                    (Switch::On, Switch::On, false) | (Switch::Off, Switch::Off, _) => Ok(()),
                }
            }
            Err(error) => {
                self.follow_core_port().await;
                Err(error)
            }
        }
    }

    /// Restore the desktop's proxy wherever a restore file says the app changed it, and stop a
    /// managed core.
    ///
    /// The file decides, not [`Session::system_proxy`]: an enable that changed part of the
    /// desktop and could not put it back leaves the file and the switch off, and the desktop may
    /// take the restore by now. Without the file nothing is touched, as at the start's crash
    /// recovery, which runs the same restore.
    pub async fn shutdown(self) {
        if let (Some(desktop), Some(claim)) = (&self.desktop, self.proxy_claim) {
            match disable_system_proxy(&self.paths, &desktop.proxy).await {
                Ok(_) => claim.release(),
                Err(error) => tracing::warn!(%error, "could not restore the system proxy"),
            }
        }
        self.supervisor.shutdown().await;
    }
}
