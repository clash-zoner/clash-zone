//! Starting the core a session runs on.

use tokio::sync::broadcast;

use super::{SessionError, compose};
use crate::{
    AppPaths, ProfileStore,
    events::CoreEvent,
    runtime::{self, RuntimeError},
    settings::{CoreSource, Settings},
    supervisor::{self, Supervisor},
};

/// Start or attach to the core `settings` name, running the active profile.
///
/// A managed core's config is checked with `mihomo -t` first, like every later change. If mihomo
/// rejects it, or the core does not start on it, the core starts on the last config that worked
/// instead and `events` get a notice that says why: a profile that a newer mihomo or an outside
/// edit made invalid must not keep the app from starting. On the very first start there is no
/// such config, and the error is returned. An attached core gets the config through
/// [`compose::deliver`], which checks and rolls back on its own.
#[tracing::instrument(level = "debug", skip_all, err)]
pub(super) async fn start(
    paths: &AppPaths,
    settings: &Settings,
    profiles: &ProfileStore,
    events: &broadcast::Sender<CoreEvent>,
) -> Result<Supervisor, SessionError> {
    let yaml = compose::compose(paths, settings, profiles)?;
    match &settings.core.source {
        CoreSource::Managed { binary } => {
            // Without a binary there is nothing to check with; the launch reports it.
            let checked = match supervisor::locate_binary(binary.as_deref()) {
                Some(binary) => compose::validate(paths, &binary, &yaml).await,
                None => Ok(()),
            };
            let launched = match checked {
                Ok(()) => {
                    runtime::write(paths, &yaml)?;
                    Supervisor::launch(paths, &settings.core)
                        .await
                        .map_err(SessionError::from)
                }
                Err(error) => Err(error),
            };
            let supervisor = match launched {
                Ok(supervisor) => supervisor,
                Err(error) => {
                    match runtime::restore_last_good(paths) {
                        Ok(()) => {}
                        Err(RuntimeError::NoLastGood) => return Err(error),
                        Err(other) => return Err(other.into()),
                    }
                    tracing::warn!(%error, "starting the last good config instead");
                    match Supervisor::launch(paths, &settings.core).await {
                        Ok(supervisor) => {
                            let _ = events.send(CoreEvent::Notice {
                                message: format!(
                                    "The core runs the last config that worked, because the \
                                     current one did not start: {error}"
                                ),
                            });
                            supervisor
                        }
                        // The first failure is still the one to fix.
                        Err(fallback) => {
                            tracing::warn!(%fallback, "the last good config did not start");
                            return Err(error);
                        }
                    }
                }
            };
            runtime::promote_last_good(paths)?;
            Ok(supervisor)
        }
        CoreSource::Attach { .. } => {
            let supervisor = Supervisor::launch(paths, &settings.core).await?;
            if profiles.active().is_some() {
                compose::deliver(paths, settings, &supervisor, &yaml).await?;
            }
            Ok(supervisor)
        }
    }
}
