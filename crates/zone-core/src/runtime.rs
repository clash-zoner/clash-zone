//! The config mihomo actually runs: the active profile, its overlay and the keys the app owns.
//!
//! [`build`] composes them into `runtime.yaml` text, [`write`] stores it atomically, and
//! [`validate`] asks mihomo itself whether it accepts the file (`mihomo -t`). The supervisor applies
//! the result; when mihomo refuses a config, [`restore_last_good`] puts the previous working one
//! back, and [`promote_last_good`] records one once it is known to work.

mod auth;
mod enforce;
mod listeners;
#[cfg(test)]
mod tests;
mod unlock;
mod validate;

use std::{io, path::PathBuf};

use mihomo_client::Mode;
use serde_yaml_ng::{Mapping, Value};

use crate::{
    atomic::write_atomic,
    overlay::{Overlay, OverlayError, compose},
    paths::AppPaths,
    platform::Platform,
    settings::{AttachEndpoint, CoreSettings, CoreSource},
};

pub(crate) use listeners::{Listener, ListenerKey, Transport, listeners};
pub use unlock::UNLOCK_GROUP;
pub use validate::{ValidationError, validate};

/// Listener ports a profile may declare besides `mixed-port`.
///
/// The app runs one listener, `mixed-port`, and its system proxy settings point at it. A profile
/// is third-party content, and the Clash defaults it tends to carry (`port: 7890`,
/// `socks-port: 7891`) are the same ones other proxy clients bind, so honouring them would make
/// mihomo fail to start with "address already in use", or silently open listeners the settings
/// page knows nothing about. `redir-port` and `tproxy-port` also need firewall rules the app does
/// not manage.
///
/// They are removed from the profile *before* its overlay is applied, so a user who wants one can
/// still opt in deliberately with `override:`.
const PROFILE_PORT_KEYS: [&str; 4] = ["port", "socks-port", "redir-port", "tproxy-port"];

/// Why a runtime config could not be built or stored.
#[derive(Debug, thiserror::Error)]
pub enum RuntimeError {
    #[error("profile is not valid YAML: {0}")]
    Profile(serde_yaml_ng::Error),
    #[error("profile is not a YAML mapping")]
    ProfileNotMapping,
    #[error(transparent)]
    Overlay(#[from] OverlayError),
    #[error("runtime config could not be encoded: {0}")]
    Encode(serde_yaml_ng::Error),
    #[error("runtime config could not be read: {0}")]
    Decode(serde_yaml_ng::Error),
    #[error("runtime config I/O failed: {0}")]
    Io(#[from] io::Error),
    /// There is no earlier working config to go back to, as on the very first start.
    #[error("there is no last-good runtime config")]
    NoLastGood,
    /// The app reaches this attached core over HTTPS. A config replaces the core's whole config,
    /// the TLS certificate its controller serves with included, which the app has no copy of;
    /// the reloaded core would answer on plain HTTP, or not at all, and the app would lose it.
    #[error(
        "a core attached over HTTPS ({0}) cannot be given a profile: it would lose the TLS \
         certificate its controller serves with. Attach over a unix socket or plain HTTP, or let \
         the core run its own config"
    )]
    TlsController(String),
}

/// Compose the YAML text of `runtime.yaml`.
///
/// The profile is parsed with anchors and `<<` merge keys resolved (subscriptions lean on them),
/// stripped of [`PROFILE_PORT_KEYS`], composed with `overlay`, and finally forced to the app's own
/// settings: the controller keys of the core the app talks to (its own socket for a managed core,
/// the attached endpoint otherwise), `mixed-port`,
/// `allow-lan`, `mode`, `log-level`, `ipv6` and `tun`. Those win over anything the profile or the
/// overlay says. The profile's `external-controller-tls` is always removed. Last, the group and
/// listener that unlock checks use to reach a chosen node are added ([`UNLOCK_GROUP`]). A profile's
/// `authentication` is skipped for connections from the core's own machine, which the app sends
/// through the mixed port without credentials (`auth.rs`).
///
/// A core the app reaches over HTTPS gets no config at all ([`RuntimeError::TlsController`]):
/// the config would replace the TLS certificate its controller serves with.
///
/// The result is not checked against mihomo; run [`validate`] on it.
pub fn build(
    profile_yaml: &str,
    overlay: &Overlay,
    core: &CoreSettings,
    paths: &AppPaths,
) -> Result<String, RuntimeError> {
    build_on(profile_yaml, overlay, core, paths, Platform::current())
}

/// [`build`] as it runs on `platform`, whose rules decide whether TUN may be on.
fn build_on(
    profile_yaml: &str,
    overlay: &Overlay,
    core: &CoreSettings,
    paths: &AppPaths,
    platform: Platform,
) -> Result<String, RuntimeError> {
    match &core.source {
        CoreSource::Attach {
            endpoint: AttachEndpoint::Http { url, .. },
            ..
        } if url
            .parse::<url::Url>()
            .is_ok_and(|parsed| parsed.scheme() == "https") =>
        {
            return Err(RuntimeError::TlsController(url.clone()));
        }
        CoreSource::Managed { .. } | CoreSource::Attach { .. } => {}
    }
    let mut profile =
        serde_yaml_ng::from_str::<Value>(profile_yaml).map_err(RuntimeError::Profile)?;
    profile.apply_merge().map_err(RuntimeError::Profile)?;
    let profile = profile
        .as_mapping()
        .ok_or(RuntimeError::ProfileNotMapping)?;
    let without_ports = Overlay {
        remove: PROFILE_PORT_KEYS.map(String::from).to_vec(),
        ..Overlay::default()
    };
    let config = compose(profile, &without_ports)?;
    let config = compose(&config, overlay)?;
    let config = compose(&config, &enforce::enforced(core, paths, platform, &config))?;
    let config = auth::exempt_own_machine(&config);
    let config = unlock::route_checks(&config, core)?;
    serde_yaml_ng::to_string(&config).map_err(RuntimeError::Encode)
}

/// Store `yaml` as `runtime.yaml` so that mihomo never reads a half-written file.
pub fn write(paths: &AppPaths, yaml: &str) -> Result<(), RuntimeError> {
    Ok(write_atomic(&paths.runtime_config(), yaml.as_bytes())?)
}

/// Change only the `mode` of `runtime.yaml`, the config the core runs, for a mode the core took
/// already, and keep the result as the last good config.
///
/// The rest stays as the core runs it: built again from the profile on disk, it could bring in an
/// edit that nothing checked, which the core's next start would then fail on. Every config takes
/// every mode, so the file stays one the core starts on.
pub fn set_mode(paths: &AppPaths, mode: Mode) -> Result<(), RuntimeError> {
    write(
        paths,
        &with_mode(&std::fs::read_to_string(paths.runtime_config())?, mode)?,
    )?;
    promote_last_good(paths)
}

/// The config `yaml` with `mode` in place of its own, and every other key as it was.
pub(crate) fn with_mode(yaml: &str, mode: Mode) -> Result<String, RuntimeError> {
    let mut config = serde_yaml_ng::from_str::<Mapping>(yaml).map_err(RuntimeError::Decode)?;
    config.insert(Value::from("mode"), Value::from(enforce::mode_name(mode)));
    serde_yaml_ng::to_string(&config).map_err(RuntimeError::Encode)
}

fn last_good_file(paths: &AppPaths) -> PathBuf {
    paths.core_home().join("runtime.last-good.yaml")
}

/// Remember the current `runtime.yaml` as the config to fall back to.
pub fn promote_last_good(paths: &AppPaths) -> Result<(), RuntimeError> {
    Ok(write_atomic(
        &last_good_file(paths),
        &std::fs::read(paths.runtime_config())?,
    )?)
}

/// Replace `runtime.yaml` with the last-good config, or [`RuntimeError::NoLastGood`] when none was
/// ever promoted.
pub fn restore_last_good(paths: &AppPaths) -> Result<(), RuntimeError> {
    match std::fs::read(last_good_file(paths)) {
        Ok(bytes) => Ok(write_atomic(&paths.runtime_config(), &bytes)?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Err(RuntimeError::NoLastGood),
        Err(error) => Err(error.into()),
    }
}
