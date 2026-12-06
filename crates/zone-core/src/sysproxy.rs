//! Turns the desktop's system proxy on and off, and restores it after quit or a crash.
//!
//! One [`SystemProxy`] backend per desktop shells out to that desktop's own tools: `gsettings` on
//! GNOME, `kwriteconfig6` on KDE and `networksetup` on macOS. Processes run through a
//! [`CommandRunner`], so the backends are tested with a fake runner that records commands.
//!
//! The previous desktop state is saved to the app's restore file before anything is changed; the
//! functions in [`guard`] are the only way to apply a proxy, because only they can hand out the
//! [`SnapshotSaved`] proof that `apply` demands. The proof holds the snapshot that was saved, and
//! `apply` changes nothing that snapshot does not hold, so a restore puts back all it changed.
//!
//! One app home at a time holds the desktop's proxy ([`ProxyOwner`]): the session takes it before
//! it saves the desktop's settings and lets it go once they are back.

mod desktop;
mod gnome;
mod guard;
mod kde;
mod macos;
mod owner;
mod runner;

use std::{future::Future, io, path::PathBuf};

use serde::{Serialize, de::DeserializeOwned};

use crate::ProxyAddress;

pub use desktop::{DesktopProxy, DesktopSnapshot};
pub use gnome::{GnomeProxy, GnomeSetting, GnomeSnapshot};
pub use guard::{
    Restoration, SnapshotSaved, disable_system_proxy, enable_system_proxy, recover_system_proxy,
};
pub use kde::{KdeEntry, KdeProxy, KdeSnapshot};
pub use macos::{MacosAutoProxy, MacosProxy, MacosProxyEntry, MacosServiceSnapshot, MacosSnapshot};
pub(crate) use owner::Claim;
pub use owner::ProxyOwner;
pub use runner::{Command, CommandRunner, ProcessRunner};

/// The manual proxy the desktop is pointed at while the system proxy is on.
///
/// HTTP, HTTPS and SOCKS all go to `address`, the core's mixed listener: loopback for a core on
/// this machine, the core's own host for one attached on another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManualProxy {
    pub address: ProxyAddress,
    /// Hosts, domains and networks that go direct, in the desktop's own bypass syntax.
    pub bypass: Vec<String>,
}

/// One desktop's system proxy settings.
///
/// Implementations only talk to the desktop; saving and restoring across crashes is the job of
/// [`enable_system_proxy`], [`disable_system_proxy`] and [`recover_system_proxy`].
pub trait SystemProxy: Send + Sync {
    /// Everything [`SystemProxy::apply`] overwrites, in a form [`SystemProxy::restore`] can put
    /// back. It is written to the restore file as JSON, so it must round-trip through serde.
    type Snapshot: Serialize + DeserializeOwned + PartialEq + Send + Sync;

    /// Reads the desktop's current proxy settings.
    fn snapshot(&self) -> impl Future<Output = Result<Self::Snapshot, SysProxyError>> + Send;

    /// `saved`, plus the current settings of whatever the desktop now has for
    /// [`SystemProxy::apply`] to change that `saved` does not hold.
    ///
    /// [`enable_system_proxy`] keeps the snapshot of an earlier enable, since the desktop holds
    /// this app's proxy by then, and saves what this returns before it applies again: the desktop
    /// may have more for `apply` to change than when the snapshot was taken, such as a macOS
    /// network service enabled since, whose own settings have to come back on disable too.
    /// `apply` is then handed what this returned and changes only what it holds.
    /// Implementations read only what `saved` lacks and keep what it holds as it is. A backend
    /// whose `apply` always changes the settings its snapshot reads returns `saved` unchanged.
    fn widen(
        &self,
        saved: &Self::Snapshot,
    ) -> impl Future<Output = Result<Self::Snapshot, SysProxyError>> + Send;

    /// Points the desktop at `proxy`, changing only what the snapshot in `saved` holds.
    ///
    /// Callers never construct `saved`: only the guard functions can, once its snapshot is on
    /// disk, so that snapshot is exactly what a restore puts back. Anything the desktop gained
    /// after it was read, such as a macOS network service enabled in between, keeps its own
    /// settings until the next enable widens the snapshot to hold it. A backend whose snapshot
    /// always holds every setting it writes may ignore which snapshot `saved` carries.
    /// Implementations should write the settings that switch the proxy on last, so a failure
    /// part-way never leaves a half-configured proxy enabled.
    fn apply(
        &self,
        proxy: &ManualProxy,
        saved: SnapshotSaved<'_, Self::Snapshot>,
    ) -> impl Future<Output = Result<(), SysProxyError>> + Send;

    /// Puts the desktop back to `snapshot`. It must be idempotent, because a crash during a
    /// restore means it runs again at the next start.
    fn restore(
        &self,
        snapshot: &Self::Snapshot,
    ) -> impl Future<Output = Result<(), SysProxyError>> + Send;
}

/// What can go wrong changing or restoring the desktop's proxy.
#[derive(Debug, thiserror::Error)]
pub enum SysProxyError {
    #[error("cannot run {program}: {source}")]
    Spawn {
        program: String,
        #[source]
        source: io::Error,
    },
    #[error("`{command}` failed ({status}): {stderr}")]
    CommandFailed {
        command: String,
        status: String,
        stderr: String,
    },
    #[error("`{command}` did not finish in time")]
    Timeout { command: String },
    #[error("cannot understand the output of `{command}`: {output:?}")]
    Parse { command: String, output: String },
    /// A macOS proxy with a username and password, which `networksetup` does not show and so
    /// cannot put back.
    #[error(
        "the {proxy} proxy of network service {service} has a username and password, which the \
         app could not put back"
    )]
    AuthenticatedProxy {
        service: String,
        proxy: &'static str,
    },
    #[error("cannot read or write the saved proxy state {path}: {source}")]
    Store {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("the saved proxy state {path} is unreadable: {source}")]
    CorruptSnapshot {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("cannot encode the proxy state: {0}")]
    Encode(#[source] serde_json::Error),
    #[error("the saved proxy state belongs to a different desktop than this one")]
    SnapshotMismatch,
    /// Another app home holds the desktop's proxy (`owner.rs`): only one may at a time.
    #[error("the system proxy is held by clash-zone running from {}: turn it off there first", home.display())]
    HeldByAnotherHome { home: PathBuf },
}
