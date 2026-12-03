//! Runs a managed mihomo, or attaches to one that is already running.
//!
//! "Ready" means the controller answers. mihomo serves its API a moment before its tunnel runs
//! and drops proxy connections that arrive in between; that window is short and the UI treats
//! the core as running once the controller answers.

mod managed;
mod output;

use std::{
    os::unix::fs::DirBuilderExt as _,
    path::{Path, PathBuf},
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
const TUN_WRAPPER: &str = "/run/wrappers/bin/clash-zone-mihomo";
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
}

impl Supervisor {
    /// Start the managed core or attach to the external one named by `core.source`.
    ///
    /// A managed core needs `paths.runtime_config()` written first; it restarts on its own after
    /// a crash, and this returns only once it answered or failed to start.
    #[tracing::instrument(level = "debug", skip_all, err)]
    pub async fn launch(paths: &AppPaths, core: &CoreSettings) -> Result<Self, SupervisorError> {
        match &core.source {
            CoreSource::Managed { binary } => Self::manage(paths, core, binary.as_deref()).await,
            CoreSource::Attach { endpoint, .. } => Self::attach(endpoint).await,
        }
    }

    async fn manage(
        paths: &AppPaths,
        core: &CoreSettings,
        configured: Option<&Path>,
    ) -> Result<Self, SupervisorError> {
        let launch_binary = locate_binary(configured).ok_or(SupervisorError::BinaryNotFound)?;
        let config = paths.runtime_config();
        match config.is_file() {
            true => {}
            false => return Err(SupervisorError::MissingRuntimeConfig(config)),
        }
        // The controller socket is world-writable; this directory is what keeps it private.
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(paths.core_home())?;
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
                mixed_port: core.mixed_port,
                client: client.clone(),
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
        let (_, state) = watch::channel(CoreState::Attached { version });
        Ok(Self {
            client,
            binary: locate_binary(None),
            state,
            commands: None,
            output: OutputRing::default(),
        })
    }

    pub fn client(&self) -> &Client {
        &self.client
    }

    /// The mihomo binary used to validate configs: the one a managed core runs, or a local one
    /// when attached (none if mihomo is not installed).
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

    /// Restart the core: a managed process is stopped and started again, an attached core is
    /// asked to restart itself.
    pub async fn restart(&self) -> Result<(), SupervisorError> {
        match &self.commands {
            Some(commands) => commands
                .send(Command::Restart)
                .await
                .map_err(|_| SupervisorError::Start("the supervisor stopped".into())),
            None => Ok(self.client.restart().await?),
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

/// The mihomo to run: the configured path, the TUN-capable wrapper, `CLASH_ZONE_MIHOMO`, then
/// `mihomo` on `PATH`.
fn locate_binary(configured: Option<&Path>) -> Option<PathBuf> {
    configured
        .map(Path::to_path_buf)
        .or_else(|| Some(PathBuf::from(TUN_WRAPPER)).filter(|wrapper| wrapper.is_file()))
        .or_else(|| std::env::var_os(BINARY_ENV).map(PathBuf::from))
        .or_else(|| {
            std::env::var_os("PATH").and_then(|path| {
                std::env::split_paths(&path)
                    .map(|dir| dir.join("mihomo"))
                    .find(|candidate| candidate.is_file())
            })
        })
}
