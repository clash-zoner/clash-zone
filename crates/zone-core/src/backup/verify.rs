use super::BackupError;
use crate::{
    AppPaths, ProfileStore, Settings,
    overlay::Overlay,
    runtime,
    settings::{CoreSettings, CoreSource},
};

/// Check that the app would start from the restored files in `staged` and could switch to any of
/// its profiles, by running the loaders startup itself runs: the settings, the profile store, and
/// for every profile in the index its content and overlay composed into a runtime config.
///
/// The runtime config is built for the real `home`, as startup would, but only to see that it
/// builds: nothing is written. mihomo is not asked, because startup does not ask it either.
///
/// The profiles are built for a managed core, whatever core the settings name: this checks the
/// profiles' content, not whether that core can be handed a config. A core attached over HTTPS
/// is handed none, and startup accepts that.
pub(super) fn staged(staged: &AppPaths, home: &AppPaths) -> Result<(), BackupError> {
    let settings = Settings::load(&staged.settings_file()).map_err(BackupError::InvalidSettings)?;
    let core = CoreSettings {
        source: CoreSource::Managed { binary: None },
        ..settings.core
    };
    let profiles = ProfileStore::open(staged.clone()).map_err(BackupError::InvalidProfiles)?;
    profiles.list().into_iter().try_for_each(|profile| {
        let content =
            profiles
                .content(&profile.id)
                .map_err(|source| BackupError::UnreadableProfile {
                    id: profile.id.clone(),
                    source,
                })?;
        Overlay::load(staged, profile.id.as_str())
            .map_err(runtime::RuntimeError::from)
            .and_then(|overlay| runtime::build(&content, &overlay, &core, home))
            .map(|_| ())
            .map_err(|source| BackupError::UnusableProfile {
                id: profile.id,
                source,
            })
    })
}
