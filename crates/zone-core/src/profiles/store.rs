use std::{
    fmt, fs, io,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{SystemTime, UNIX_EPOCH},
};

use crate::{AppPaths, ProfileSettings, atomic::write_atomic};

use super::{
    FetchRoute, Profile, ProfileError, ProfileId, ProfileIndex, ProfileName, ProfileSource,
    UpdatePolicy,
    fetch::{fetch_subscription, parse_url},
    validate::validate,
};

/// The user's profiles on disk: `profiles.toml` plus one YAML file per profile.
///
/// A cheap-to-clone handle, so the GUI and the update loop can share one store. Every change is
/// applied to a copy of the index, saved atomically, and only then published, so memory never
/// runs ahead of the disk. A profile's YAML is written before the index that lists it, so the
/// index never names a missing file.
#[derive(Clone)]
pub struct ProfileStore {
    inner: Arc<Inner>,
}

struct Inner {
    paths: AppPaths,
    index: Mutex<ProfileIndex>,
    clock: Box<dyn Fn() -> SystemTime + Send + Sync>,
}

impl fmt::Debug for ProfileStore {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProfileStore")
            .field("paths", &self.inner.paths)
            .finish_non_exhaustive()
    }
}

impl ProfileStore {
    /// Load the index from `paths`; a missing one means no profiles yet.
    pub fn open(paths: AppPaths) -> Result<Self, ProfileError> {
        Self::open_with_clock(paths, Box::new(SystemTime::now))
    }

    pub(super) fn open_with_clock(
        paths: AppPaths,
        clock: Box<dyn Fn() -> SystemTime + Send + Sync>,
    ) -> Result<Self, ProfileError> {
        let index = match fs::read_to_string(paths.profiles_index()) {
            Ok(text) => toml::from_str(&text)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => ProfileIndex::default(),
            Err(error) => return Err(error.into()),
        };
        Ok(Self {
            inner: Arc::new(Inner {
                paths,
                index: Mutex::new(index),
                clock,
            }),
        })
    }

    /// A snapshot of the index, for [`ProfileIndex::due`] and [`ProfileIndex::next_wakeup`].
    pub fn index(&self) -> ProfileIndex {
        self.lock().clone()
    }

    pub fn list(&self) -> Vec<Profile> {
        self.lock().profiles.clone()
    }

    pub fn get(&self, id: &ProfileId) -> Option<Profile> {
        self.lock().get(id).cloned()
    }

    /// The profile the runtime config is built from, if one is selected.
    pub fn active(&self) -> Option<Profile> {
        let index = self.lock();
        index.active.as_ref().and_then(|id| index.get(id)).cloned()
    }

    /// Add a profile the user wrote or picked from a file. The YAML must be a valid config.
    pub fn add_local(&self, name: &str, yaml: &str) -> Result<Profile, ProfileError> {
        validate(yaml)?;
        self.insert(
            Profile {
                id: ProfileId::generate()?,
                name: name.to_owned(),
                updated_at: self.unix_seconds(),
                web_page: None,
                source: ProfileSource::Local,
                usage: None,
            },
            yaml,
        )
    }

    /// Download a subscription and add it as a remote profile called `name`.
    ///
    /// [`ProfileName::Announced`] names it after the response's `content-disposition`, falling
    /// back to the URL's host. Its update interval is the announced `profile-update-interval`,
    /// falling back to `settings.default_update_minutes`, where zero means manual updates only.
    #[tracing::instrument(skip_all)]
    pub async fn import_remote(
        &self,
        url: &str,
        name: ProfileName,
        settings: &ProfileSettings,
        route: FetchRoute,
    ) -> Result<Profile, ProfileError> {
        let url = parse_url(url)?;
        let subscription = fetch_subscription(&url, &settings.user_agent, route).await?;
        let update = match subscription
            .update_minutes
            .unwrap_or(settings.default_update_minutes)
        {
            0 => UpdatePolicy::Manual,
            minutes => UpdatePolicy::Every { minutes },
        };
        self.insert(
            Profile {
                id: ProfileId::generate()?,
                name: match name {
                    ProfileName::Announced => subscription
                        .name
                        .unwrap_or_else(|| url.host_str().unwrap_or_default().to_owned()),
                    ProfileName::Given(name) => name,
                },
                updated_at: self.unix_seconds(),
                web_page: subscription.web_page,
                source: ProfileSource::Remote {
                    url: url.to_string(),
                    update,
                },
                usage: subscription.usage,
            },
            &subscription.content,
        )
    }

    /// Download a remote profile again and replace its content, usage, web page and `updated_at`.
    ///
    /// The name and update policy are the user's and stay as they are. A failed download changes
    /// nothing.
    #[tracing::instrument(skip_all, fields(id = %id))]
    pub async fn update(
        &self,
        id: &ProfileId,
        settings: &ProfileSettings,
        route: FetchRoute,
    ) -> Result<Profile, ProfileError> {
        let url = match self
            .get(id)
            .ok_or_else(|| ProfileError::UnknownProfile(id.clone()))?
            .source
        {
            ProfileSource::Remote { url, .. } => parse_url(&url)?,
            ProfileSource::Local => return Err(ProfileError::NotRemote(id.clone())),
        };
        let subscription = fetch_subscription(&url, &settings.user_agent, route).await?;
        let updated_at = self.unix_seconds();
        self.edit(|index| {
            let profile = index
                .get_mut(id)
                .ok_or_else(|| ProfileError::UnknownProfile(id.clone()))?;
            write_atomic(&self.file(id), subscription.content.as_bytes())?;
            profile.updated_at = updated_at;
            profile.usage = subscription.usage;
            profile.web_page = subscription.web_page;
            Ok(profile.clone())
        })
    }

    /// Delete a profile and its YAML. If it was the active one, no profile is active afterwards.
    pub fn remove(&self, id: &ProfileId) -> Result<(), ProfileError> {
        self.edit(|index| {
            let position = index
                .profiles
                .iter()
                .position(|profile| &profile.id == id)
                .ok_or_else(|| ProfileError::UnknownProfile(id.clone()))?;
            index.profiles.remove(position);
            index.active = index.active.take().filter(|active| active != id);
            Ok(())
        })?;
        match fs::remove_file(self.file(id)) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            // The profile is already gone from the index; a leftover file is only clutter.
            Err(error) => tracing::warn!(%id, "could not delete the profile's file: {error}"),
        }
        Ok(())
    }

    pub fn set_active(&self, id: &ProfileId) -> Result<(), ProfileError> {
        self.edit(|index| match index.get(id) {
            Some(_) => {
                index.active = Some(id.clone());
                Ok(())
            }
            None => Err(ProfileError::UnknownProfile(id.clone())),
        })
    }

    pub fn clear_active(&self) -> Result<(), ProfileError> {
        self.edit(|index| {
            index.active = None;
            Ok(())
        })
    }

    /// Arrange the profiles as `order`, which must list every profile exactly once.
    pub fn reorder(&self, order: &[ProfileId]) -> Result<(), ProfileError> {
        self.edit(|index| {
            let mut remaining = std::mem::take(&mut index.profiles);
            let ordered = order
                .iter()
                .map(|id| {
                    remaining
                        .iter()
                        .position(|profile| &profile.id == id)
                        .map(|position| remaining.remove(position))
                        .ok_or(ProfileError::InvalidOrder)
                })
                .collect::<Result<Vec<_>, _>>()?;
            match remaining.is_empty() {
                true => {
                    index.profiles = ordered;
                    Ok(())
                }
                false => Err(ProfileError::InvalidOrder),
            }
        })
    }

    pub fn rename(&self, id: &ProfileId, name: &str) -> Result<(), ProfileError> {
        self.edit(|index| {
            index
                .get_mut(id)
                .ok_or_else(|| ProfileError::UnknownProfile(id.clone()))?
                .name = name.to_owned();
            Ok(())
        })
    }

    /// Change when a remote profile refreshes itself.
    pub fn set_update_policy(
        &self,
        id: &ProfileId,
        policy: UpdatePolicy,
    ) -> Result<(), ProfileError> {
        self.edit(|index| {
            let profile = index
                .get_mut(id)
                .ok_or_else(|| ProfileError::UnknownProfile(id.clone()))?;
            match &mut profile.source {
                ProfileSource::Remote { update, .. } => {
                    *update = policy;
                    Ok(())
                }
                ProfileSource::Local => Err(ProfileError::NotRemote(id.clone())),
            }
        })
    }

    /// The profile's YAML.
    pub fn content(&self, id: &ProfileId) -> Result<String, ProfileError> {
        Ok(fs::read_to_string(self.content_path(id)?)?)
    }

    /// Replace the profile's YAML with `yaml`, which must be a valid config. A remote profile's
    /// edit lasts until its next download.
    pub fn replace_content(&self, id: &ProfileId, yaml: &str) -> Result<(), ProfileError> {
        validate(yaml)?;
        // Hold the lock so a concurrent `remove` cannot leave the new file behind.
        let index = self.lock();
        match index.get(id) {
            Some(_) => Ok(write_atomic(&self.file(id), yaml.as_bytes())?),
            None => Err(ProfileError::UnknownProfile(id.clone())),
        }
    }

    /// Where the profile's YAML lives, for opening it in an external editor.
    pub fn content_path(&self, id: &ProfileId) -> Result<PathBuf, ProfileError> {
        self.lock()
            .get(id)
            .map(|_| self.file(id))
            .ok_or_else(|| ProfileError::UnknownProfile(id.clone()))
    }

    fn lock(&self) -> MutexGuard<'_, ProfileIndex> {
        self.inner
            .index
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn file(&self, id: &ProfileId) -> PathBuf {
        self.inner.paths.profiles_dir().join(format!("{id}.yaml"))
    }

    fn unix_seconds(&self) -> u64 {
        (self.inner.clock)()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs())
    }

    /// Apply `change` to a copy of the index, save the copy, and only then publish it.
    fn edit<T>(
        &self,
        change: impl FnOnce(&mut ProfileIndex) -> Result<T, ProfileError>,
    ) -> Result<T, ProfileError> {
        let mut published = self.lock();
        let mut next = published.clone();
        let output = change(&mut next)?;
        write_atomic(
            &self.inner.paths.profiles_index(),
            toml::to_string_pretty(&next)?.as_bytes(),
        )?;
        *published = next;
        Ok(output)
    }

    /// Write the YAML, then list the profile at the end of the index.
    fn insert(&self, profile: Profile, yaml: &str) -> Result<Profile, ProfileError> {
        self.edit(|index| {
            write_atomic(&self.file(&profile.id), yaml.as_bytes())?;
            index.profiles.push(profile.clone());
            Ok(profile)
        })
    }
}
