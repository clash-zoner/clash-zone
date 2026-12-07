//! Runs a managed mihomo, or attaches to one that is already running.
//!
//! "Ready" means the controller answers. mihomo serves its API a moment before its tunnel runs
//! and drops proxy connections that arrive in between; that window is short and the UI treats
//! the core as running once the controller answers.

mod attached;
mod managed;
mod orphan;
mod output;
pub(crate) mod preflight;

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
};

use mihomo_client::{Client, Endpoint, Secret};
use tokio::sync::{mpsc, oneshot, watch};

use self::{
    managed::{Command, Launch},
    output::OutputRing,
};
use crate::{
    AppPaths,
    events::CoreState,
    settings::{AttachEndpoint, CoreSettings, CoreSource},
};

/// The mihomo the NixOS module wraps with network capabilities for TUN.
pub(crate) const TUN_WRAPPER: &str = "/run/wrappers/bin/clash-zone-mihomo";
/// Set by the Nix package's wrapper to the packaged mihomo.
const BINARY_ENV: &str = "CLASH_ZONE_MIHOMO";

/// Why the core could not be started or reached.
#[derive(Debug, thiserror::Error)]
pub enum SupervisorError {
    #[error("no mihomo binary found: set one in settings, install mihomo, or set {BINARY_ENV}")]
    BinaryNotFound,
    #[error("the runtime config {0} has not been written yet")]
    MissingRuntimeConfig(PathBuf),
    #[error("could not prepare the core directory: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid controller endpoint: {0}")]
    Endpoint(#[from] url::ParseError),
    #[error(transparent)]
    Client(#[from] mihomo_client::Error),
    #[error("the core did not start: {0}")]
    Start(String),
    /// An attached core asked to restart did not take this step of it in time.
    #[error("the core did not {step} within {within} s of its restart")]
    Restart { step: &'static str, within: u64 },
}

/// Whether the app owns the core process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ownership {
    Managed,
    Attached,
}

/// A running core and its controller client.
#[derive(Debug)]
pub struct Supervisor {
    client: Client,
    binary: Option<PathBuf>,
    state: watch::Receiver<CoreState>,
    commands: Option<mpsc::Sender<Command>>,
    output: OutputRing,
    /// The last config the core took from this supervisor, as a payload or from the shared
    /// directory. It is kept no longer than the supervisor, so it is only ever handed back to the
    /// core that took it.
    delivered: Mutex<Option<String>>,
    /// An attached core's returns from restarts the app did not ask for (`attached::follow`).
    returns: Arc<attached::Returns>,
    /// Follows an attached core while this supervisor lives.
    _follower: Option<Follower>,
}

/// The task that follows an attached core; it ends with the supervisor.
#[derive(Debug)]
struct Follower(tokio::task::JoinHandle<()>);

impl Drop for Follower {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Supervisor {
    /// Start the managed core or attach to the external one named by `core.source`.
    ///
    /// A managed core needs `paths.runtime_config()` written first; it restarts on its own after
    /// a crash, and this returns only once it answered or failed to start.
    #[tracing::instrument(level = "debug", skip_all, err)]
    pub async fn launch(paths: &AppPaths, core: &CoreSettings) -> Result<Self, SupervisorError> {
        match &core.source {
            CoreSource::Managed { binary } => Self::manage(paths, binary.as_deref()).await,
            CoreSource::Attach { endpoint, .. } => Self::attach(endpoint).await,
        }
    }

    async fn manage(paths: &AppPaths, configured: Option<&Path>) -> Result<Self, SupervisorError> {
        let launch_binary = locate_binary(configured).ok_or(SupervisorError::BinaryNotFound)?;
        let config = paths.runtime_config();
        match config.is_file() {
            true => {}
            false => return Err(SupervisorError::MissingRuntimeConfig(config)),
        }
        // The controller socket is world-writable; its directory is what keeps it private.
        paths.create_private_dirs()?;
        let socket = paths.controller_socket();
        let client = Client::new(Endpoint::Unix(socket.clone()))?;
        let (commands, receiver) = mpsc::channel(4);
        let (state_sender, mut state) = watch::channel(CoreState::Stopped);
        let output = OutputRing::default();
        tokio::spawn(managed::run(
            Launch {
                binary: launch_binary.clone(),
                home: paths.core_home(),
                config,
                socket,
                client: client.clone(),
                ready_within: managed::READY_WITHIN,
            },
            receiver,
            state_sender,
            output.clone(),
        ));
        let first = state
            .wait_for(|current| match current {
                CoreState::Running { .. }
                | CoreState::Restarting { .. }
                | CoreState::Failed { .. } => true,
                CoreState::Stopped | CoreState::Starting | CoreState::Attached { .. } => false,
            })
            .await
            .map(|current| current.clone())
            .map_err(|_| SupervisorError::Start("the supervisor stopped".into()))?;
        let supervisor = Self {
            client,
            binary: Some(launch_binary),
            state,
            commands: Some(commands),
            output,
            delivered: Mutex::default(),
            returns: Arc::default(),
            _follower: None,
        };
        let reason = match first {
            CoreState::Running { .. } => return Ok(supervisor),
            CoreState::Restarting { reason, .. } | CoreState::Failed { reason } => reason,
            CoreState::Stopped | CoreState::Starting | CoreState::Attached { .. } => {
                "the supervisor stopped".into()
            }
        };
        supervisor.shutdown().await;
        Err(SupervisorError::Start(reason))
    }

    async fn attach(endpoint: &AttachEndpoint) -> Result<Self, SupervisorError> {
        let client = Client::new(match endpoint {
            AttachEndpoint::Unix { path } => Endpoint::Unix(path.clone()),
            AttachEndpoint::Http { url, secret } => Endpoint::Http {
                base: url.parse()?,
                secret: secret.clone().map(Secret::new),
            },
        })?;
        let version = client.version().await?.version;
        let (sender, state) = watch::channel(CoreState::Attached { version });
        let returns = Arc::<attached::Returns>::default();
        let follower = Follower(tokio::spawn(attached::follow(
            client.clone(),
            sender,
            Arc::clone(&returns),
        )));
        Ok(Self {
            client,
            // An attached core checks a config against its own files as it reloads, and refuses one
            // it cannot run; checked here, a path in its home would be outside the app's.
            binary: None,
            state,
            commands: None,
            output: OutputRing::default(),
            delivered: Mutex::default(),
            returns,
            _follower: Some(follower),
        })
    }

    pub fn client(&self) -> &Client {
        &self.client
    }

    /// The config the core took last from the app, as [`Supervisor::took_config`] recorded it;
    /// `None` while it runs a config of its own.
    pub(crate) fn last_config(&self) -> Option<String> {
        self.delivered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Record `yaml` as the config the core runs now, delivered by the app.
    pub(crate) fn took_config(&self, yaml: &str) {
        *self
            .delivered
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(yaml.to_owned());
    }

    /// Whether the attached core came back from a restart the app did not ask for since this was
    /// last asked: it runs the config it was started with then, and not one the app handed it.
    pub(crate) fn take_restart(&self) -> bool {
        self.returns.take()
    }

    /// Forget the config the core took: it runs one of its own again, as after a restart.
    pub(crate) fn forget_config(&self) {
        *self
            .delivered
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// The mihomo binary used to validate configs: the one a managed core runs. None when attached,
    /// since the core checks a config against its own files as it reloads it.
    pub fn binary(&self) -> Option<&Path> {
        self.binary.as_deref()
    }

    pub fn ownership(&self) -> Ownership {
        match self.commands {
            Some(_) => Ownership::Managed,
            None => Ownership::Attached,
        }
    }

    /// Follow the core's state; the receiver sees every change from now on.
    pub fn state(&self) -> watch::Receiver<CoreState> {
        self.state.clone()
    }

    /// Recent stdout/stderr of a managed core; empty when attached.
    pub fn output(&self) -> Vec<String> {
        self.output.snapshot()
    }

    /// Restart the core: a managed process is stopped and started again on `runtime.yaml`, an
    /// attached core is asked to restart itself, and this waits until its new process answers,
    /// reporting its config's mixed port where that has one.
    pub async fn restart(&self) -> Result<(), SupervisorError> {
        match &self.commands {
            Some(commands) => commands
                .send(Command::Restart)
                .await
                .map_err(|_| SupervisorError::Start("the supervisor stopped".into())),
            None => {
                self.returns.expect();
                attached::restart(&self.client)
                    .await
                    .inspect_err(|_| self.returns.not_expected())
            }
        }
    }

    /// Stop a managed core and wait for it to exit. An attached core keeps running.
    pub async fn shutdown(self) {
        self.stop().await;
    }

    /// Like [`Supervisor::shutdown`], for a caller that replaces this supervisor afterwards.
    pub(crate) async fn stop(&self) {
        if let Some(commands) = &self.commands {
            let (done, stopped) = oneshot::channel();
            if commands.send(Command::Stop(done)).await.is_ok() {
                let _ = stopped.await;
            }
        }
    }
}

/// The mihomo to run; see [`Lookup`] for the order.
pub(crate) fn locate_binary(configured: Option<&Path>) -> Option<PathBuf> {
    Lookup {
        configured,
        wrapper: Path::new(TUN_WRAPPER),
        env: std::env::var_os(BINARY_ENV),
        exe: std::env::current_exe().ok(),
        path: std::env::var_os("PATH"),
    }
    .find()
}

/// Where to look for mihomo, in order:
///
/// 1. the path set in settings;
/// 2. the TUN-capable wrapper the NixOS module installs, which only it can provide;
/// 3. `CLASH_ZONE_MIHOMO`, which the Nix package's wrapper sets;
/// 4. a `mihomo` beside the app's own executable, as the macOS `.app` ships one in
///    `Contents/MacOS`;
/// 5. `mihomo` on `PATH`.
///
/// A choice someone made on purpose, in settings or in the environment, wins over the bundled
/// core. The bundled core wins over `PATH`, because it is the version the app was built and
/// tested with, while `PATH` has whatever else is installed.
struct Lookup<'a> {
    configured: Option<&'a Path>,
    wrapper: &'a Path,
    env: Option<OsString>,
    /// The app's own executable.
    exe: Option<PathBuf>,
    path: Option<OsString>,
}

impl Lookup<'_> {
    fn find(self) -> Option<PathBuf> {
        let file = |candidate: PathBuf| Some(candidate).filter(|candidate| candidate.is_file());
        self.configured
            .map(Path::to_path_buf)
            .or_else(|| file(self.wrapper.to_path_buf()))
            .or_else(|| self.env.map(PathBuf::from))
            .or_else(|| file(self.exe.as_deref()?.parent()?.join("mihomo")))
            .or_else(|| std::env::split_paths(&self.path?).find_map(|dir| file(dir.join("mihomo"))))
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::Lookup;

    #[test]
    fn prefers_explicit_choices_then_the_bundled_core_then_path() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str| {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "").unwrap();
            path
        };
        let configured = dir.path().join("configured/mihomo");
        let wrapper = file("wrappers/clash-zone-mihomo");
        let env = dir.path().join("env/mihomo");
        let bundled = file("app/mihomo");
        let on_path = file("bin/mihomo");
        let missing = dir.path().join("missing");
        let full = || Lookup {
            configured: Some(&configured),
            wrapper: &wrapper,
            env: Some(env.clone().into()),
            exe: Some(dir.path().join("app/clash-zone")),
            path: std::env::join_paths([dir.path().join("empty"), dir.path().join("bin")]).ok(),
        };
        let without_explicit = || Lookup {
            configured: None,
            wrapper: &missing,
            env: None,
            ..full()
        };
        assert_eq!(
            [
                full(),
                Lookup {
                    configured: None,
                    ..full()
                },
                Lookup {
                    configured: None,
                    wrapper: &missing,
                    ..full()
                },
                without_explicit(),
                Lookup {
                    exe: Some(dir.path().join("bin-less/clash-zone")),
                    ..without_explicit()
                },
                Lookup {
                    exe: None,
                    path: None,
                    ..without_explicit()
                },
            ]
            .map(Lookup::find),
            [
                Some(configured.clone()),
                Some(wrapper.clone()),
                Some(env.clone()),
                Some(bundled),
                Some(on_path),
                None::<PathBuf>,
            ]
        );
    }
}
