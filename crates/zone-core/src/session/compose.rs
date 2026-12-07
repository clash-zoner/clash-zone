//! Building the runtime config from the active profile and handing it to the core.

use std::{io, path::Path};

use mihomo_client::ReloadSource;
use serde_yaml_ng::Mapping;

use super::{SessionError, listening, shared_dir};
use crate::{
    AppPaths, ProfileStore,
    atomic::{Readers, write_atomic, write_atomic_for},
    overlay::Overlay,
    runtime,
    settings::{ConfigDelivery, CoreSource, Settings},
    supervisor::{Supervisor, preflight},
};

/// What runs when no profile is active: every connection goes direct.
const DIRECT_ONLY: &str = "rules:\n  - MATCH,DIRECT\n";

/// The YAML mihomo should run now: the active profile (or [`DIRECT_ONLY`]), its overlay, and the
/// keys the app enforces.
pub(super) fn compose(
    paths: &AppPaths,
    settings: &Settings,
    profiles: &ProfileStore,
) -> Result<String, SessionError> {
    let (profile, overlay) = match profiles.active() {
        Some(active) => (
            profiles.content(&active.id)?,
            Overlay::load(paths, active.id.as_str())?,
        ),
        None => (DIRECT_ONLY.to_owned(), Overlay::default()),
    };
    Ok(runtime::build(&profile, &overlay, &settings.core, paths)?)
}

/// Check `yaml` with `mihomo -t` from a staging file, leaving `runtime.yaml` untouched.
pub(super) async fn validate(
    paths: &AppPaths,
    binary: &Path,
    yaml: &str,
) -> Result<(), SessionError> {
    let staging = paths.core_home().join("runtime.next.yaml");
    write_atomic(&staging, yaml.as_bytes())?;
    let verdict = runtime::validate(binary, &paths.core_home(), &staging).await;
    let _ = std::fs::remove_file(&staging);
    Ok(verdict?)
}

/// Hand `yaml` to the running core the way its source expects.
///
/// A managed core's config is validated first with its mihomo. An attached core checks a config
/// against its own files as it takes it, and refuses one it cannot run: checked here, a path in its
/// home would be outside the app's. After the reload the core has to show the inbound ports the new config opened or moved, and TUN on where
/// the config turned it on ([`listening::opened`]); a reload that left one closed fails like a
/// refused one.
///
/// A managed core is checked for ports another program holds first, and not reloaded on one. It is
/// reloaded from `runtime.yaml`, which counts as the last good config only once the core serves
/// it; if the reload fails, the last good config is put back and reloaded, so the core never keeps
/// running a half-applied change. A shared directory gets its previous `config.yaml` back the same
/// way, so the service does not restart on a config that did not work. A core that takes payloads
/// gets the last one it took back. An attached core records each config it took
/// ([`Supervisor::took_config`]).
#[tracing::instrument(level = "debug", skip_all, err)]
pub(super) async fn deliver(
    paths: &AppPaths,
    settings: &Settings,
    supervisor: &Supervisor,
    yaml: &str,
) -> Result<(), SessionError> {
    let client = supervisor.client();
    if let Some(binary) = supervisor.binary() {
        validate(paths, binary, yaml).await?;
    }
    let next = listening::of(yaml);
    match &settings.core.source {
        CoreSource::Managed { .. } => {
            // What the core runs now: the config it took last, or the last good one put back.
            let running = std::fs::read_to_string(paths.runtime_config())
                .map(|running| listening::of(&running))
                .unwrap_or_default();
            preflight::check(&next.listeners, &running.listeners)
                .map_err(SessionError::PortTaken)?;
            runtime::write(paths, yaml)?;
            let file = ReloadSource::Path(paths.runtime_config());
            // A listener widened to every interface was not bound beforehand: it is checked now.
            let reloaded = match client.reload_config(&file).await {
                Ok(()) => listening::opened(client, &running, &next)
                    .await
                    .and_then(|()| {
                        preflight::widened_open(&next.listeners, &running.listeners)
                            .map_err(SessionError::NotListening)
                    }),
                Err(error) => Err(error.into()),
            };
            match reloaded {
                Ok(()) => Ok(runtime::promote_last_good(paths)?),
                Err(error) => {
                    tracing::warn!(%error, "reload failed; restoring the last good config");
                    match runtime::restore_last_good(paths) {
                        Ok(()) => {
                            // mihomo does not open again a listener of the config before that it
                            // closed for one it then could not open: reloaded without its
                            // `listeners` first, the core opens each of them anew.
                            let bare = std::fs::read_to_string(paths.runtime_config())
                                .ok()
                                .and_then(|yaml| serde_yaml_ng::from_str::<Mapping>(&yaml).ok())
                                .map(|mut config| {
                                    config.remove("listeners");
                                    config
                                })
                                .and_then(|config| serde_yaml_ng::to_string(&config).ok());
                            if let Some(bare) = bare {
                                let _ = client.reload_config(&ReloadSource::Payload(bare)).await;
                            }
                            let _ = client.reload_config(&file).await;
                        }
                        Err(restore) => tracing::warn!(%restore, "no last good config to restore"),
                    }
                    Err(error)
                }
            }
        }
        CoreSource::Attach {
            delivery: ConfigDelivery::Payload,
            ..
        } => {
            let last = supervisor.last_config();
            let running = last.as_deref().map(listening::of).unwrap_or_default();
            let reloaded = match client
                .reload_config(&ReloadSource::Payload(yaml.to_owned()))
                .await
            {
                Ok(()) => listening::opened(client, &running, &next).await,
                Err(error) => Err(error.into()),
            };
            match reloaded {
                Ok(()) => {
                    supervisor.took_config(yaml);
                    Ok(())
                }
                Err(error) => {
                    // The core refused the payload, did not open its ports, or took it and its
                    // answer was lost. Either way the last one it took puts it back on the config
                    // the app's state describes. Before it took any, it runs a config of its own,
                    // which the app has no copy of.
                    match last {
                        Some(last) => {
                            tracing::warn!(%error, "reload failed; restoring the last payload");
                            let _ = client.reload_config(&ReloadSource::Payload(last)).await;
                        }
                        None => {
                            tracing::warn!(%error, "reload failed; no earlier payload to restore")
                        }
                    }
                    Err(error)
                }
            }
        }
        CoreSource::Attach {
            delivery: ConfigDelivery::SharedDir { path },
            ..
        } => {
            // Held from reading the file before this one to putting it back: another member of the
            // directory delivering meanwhile would take the wrong one for its own, or lose its own.
            let _members = shared_dir::lock(path).await?;
            let file = path.join("config.yaml");
            let previous = match std::fs::read(&file) {
                Ok(bytes) => Some(bytes),
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                Err(error) => return Err(error.into()),
            };
            let running = previous
                .as_deref()
                .map(|bytes| listening::of(&String::from_utf8_lossy(bytes)))
                .unwrap_or_default();
            // The directory's group reads it too: the next member to deliver reads it back first.
            write_atomic_for(&file, yaml.as_bytes(), Readers::DirectoryGroup)?;
            let reload = ReloadSource::Path(file.clone());
            let reloaded = match client.reload_config(&reload).await {
                Ok(()) => listening::opened(client, &running, &next).await,
                Err(error) => Err(error.into()),
            };
            match reloaded {
                Ok(()) => {
                    supervisor.took_config(yaml);
                    Ok(())
                }
                Err(error) => {
                    tracing::warn!(%error, "reload failed; restoring the shared config");
                    // Without an earlier file the new one is only removed: mihomo reloading a
                    // missing path would write and run a default config there.
                    match previous
                        .map(|bytes| write_atomic_for(&file, &bytes, Readers::DirectoryGroup))
                    {
                        Some(Ok(())) => {
                            let _ = client.reload_config(&reload).await;
                        }
                        Some(Err(restore)) => {
                            tracing::warn!(%restore, "could not restore the shared config")
                        }
                        None => {
                            if let Err(remove) = std::fs::remove_file(&file) {
                                tracing::warn!(%remove, "could not remove the refused config")
                            }
                        }
                    }
                    Err(error)
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
