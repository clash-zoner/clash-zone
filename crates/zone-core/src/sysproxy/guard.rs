//! The only way to change the desktop's proxy: every change is preceded by a saved snapshot.

use std::{fs, io, path::Path};

use crate::{atomic::write_atomic, paths::AppPaths};

use super::{ManualProxy, SysProxyError, SystemProxy};

/// Proof that the desktop's previous proxy settings are on disk, holding the snapshot that is.
///
/// [`SystemProxy::apply`] requires one, and only [`enable_system_proxy`] can make one, after it
/// has written the restore file. Applying without a saved snapshot does not compile, and the
/// snapshot `apply` is handed is the one a restore would put back.
#[derive(Debug)]
pub struct SnapshotSaved<'a, S> {
    snapshot: &'a S,
}

impl<'a, S> SnapshotSaved<'a, S> {
    /// The snapshot in the restore file.
    pub fn snapshot(&self) -> &'a S {
        self.snapshot
    }

    /// The same proof for `part`, which must be part of [`SnapshotSaved::snapshot`]:
    /// [`super::DesktopProxy`] hands each backend its own snapshot out of the tagged one.
    pub(super) fn narrow<T>(self, part: &'a T) -> SnapshotSaved<'a, T> {
        SnapshotSaved { snapshot: part }
    }
}

/// What [`disable_system_proxy`] and [`recover_system_proxy`] found to restore.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Restoration {
    /// The saved settings were put back and the restore file deleted.
    Restored,
    /// There was no restore file, so the app had not changed the desktop.
    NothingSaved,
}

/// Reads the restore file; `None` when there is none.
fn load<S: serde::de::DeserializeOwned>(file: &Path) -> Result<Option<S>, SysProxyError> {
    match fs::read(file) {
        Ok(bytes) => serde_json::from_slice(&bytes).map(Some).map_err(|source| {
            SysProxyError::CorruptSnapshot {
                path: file.to_owned(),
                source,
            }
        }),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(SysProxyError::Store {
            path: file.to_owned(),
            source,
        }),
    }
}

/// Saves the desktop's current proxy settings, then points it at `proxy`.
///
/// If a restore file is already there, from an earlier enable or a crash, it is kept: the desktop
/// now holds this app's own proxy, and snapshotting that would lose the user's original
/// settings. It only gains, before anything changes, the settings of what this apply would change
/// that it does not hold yet ([`SystemProxy::widen`]), so that disable puts those back too. A
/// restore file that cannot be read is replaced. `apply` is handed the snapshot now on disk and
/// changes only what it holds. When applying fails the saved settings are put back, so an error
/// leaves the desktop as it was.
#[tracing::instrument(skip_all)]
pub async fn enable_system_proxy<B: SystemProxy>(
    paths: &AppPaths,
    backend: &B,
    proxy: &ManualProxy,
) -> Result<(), SysProxyError> {
    let file = paths.sysproxy_restore_file();
    let saved = match load::<B::Snapshot>(&file) {
        Ok(Some(saved)) => {
            let widened = backend.widen(&saved).await?;
            match widened == saved {
                true => {
                    tracing::debug!("keeping the saved proxy state from an earlier enable");
                    saved
                }
                false => {
                    tracing::debug!("adding what changes now to the saved proxy state");
                    store(&file, widened)?
                }
            }
        }
        Ok(None) => store(&file, backend.snapshot().await?)?,
        Err(error @ SysProxyError::CorruptSnapshot { .. }) => {
            tracing::warn!(%error, "replacing the unreadable saved proxy state");
            store(&file, backend.snapshot().await?)?
        }
        Err(error) => return Err(error),
    };
    match backend
        .apply(proxy, SnapshotSaved { snapshot: &saved })
        .await
    {
        Ok(()) => Ok(()),
        Err(error) => {
            match disable_system_proxy(paths, backend).await {
                Ok(_) => tracing::warn!(%error, "applying the system proxy failed; restored"),
                Err(restore) => {
                    tracing::error!(%error, %restore, "applying the system proxy failed and the restore failed too")
                }
            }
            Err(error)
        }
    }
}

/// Writes `snapshot` to `file` before returning it.
fn store<S: serde::Serialize>(file: &Path, snapshot: S) -> Result<S, SysProxyError> {
    let json = serde_json::to_vec_pretty(&snapshot).map_err(SysProxyError::Encode)?;
    write_atomic(file, &json)
        .map(|()| snapshot)
        .map_err(|source| SysProxyError::Store {
            path: file.to_owned(),
            source,
        })
}

/// Puts the desktop's proxy back to the saved settings and deletes the restore file.
///
/// The file is deleted only after the restore succeeded, so a failure here is retried by
/// [`recover_system_proxy`] at the next start. Without a restore file nothing is touched.
#[tracing::instrument(skip_all)]
pub async fn disable_system_proxy<B: SystemProxy>(
    paths: &AppPaths,
    backend: &B,
) -> Result<Restoration, SysProxyError> {
    let file = paths.sysproxy_restore_file();
    match load::<B::Snapshot>(&file)? {
        None => Ok(Restoration::NothingSaved),
        Some(snapshot) => {
            backend.restore(&snapshot).await?;
            match fs::remove_file(&file) {
                Ok(()) => Ok(Restoration::Restored),
                Err(source) if source.kind() == io::ErrorKind::NotFound => {
                    Ok(Restoration::Restored)
                }
                Err(source) => Err(SysProxyError::Store { path: file, source }),
            }
        }
    }
}

/// Undoes a proxy a crashed run left on the desktop; call it once at startup.
///
/// It restores and deletes a leftover restore file exactly as [`disable_system_proxy`] does; the
/// separate name and the [`Restoration`] it returns let the caller tell the user about it.
pub async fn recover_system_proxy<B: SystemProxy>(
    paths: &AppPaths,
    backend: &B,
) -> Result<Restoration, SysProxyError> {
    disable_system_proxy(paths, backend).await
}

#[cfg(test)]
mod tests {
    use std::{
        path::PathBuf,
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering},
        },
    };

    use serde::{Deserialize, Serialize};

    use super::*;
    use crate::ProxyAddress;

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    struct FakeSnapshot(String);

    /// What one apply found in the restore file, and the snapshot it was handed.
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct SeenAtApply {
        on_disk: Option<FakeSnapshot>,
        handed: FakeSnapshot,
    }

    /// A desktop whose whole proxy state is one string, shared so a "restarted" backend sees it.
    #[derive(Debug, Clone)]
    struct FakeDesktop {
        state: Arc<Mutex<String>>,
        restore_file: PathBuf,
        seen_at_apply: Arc<Mutex<Vec<SeenAtApply>>>,
        fail_apply: Arc<AtomicBool>,
    }

    impl FakeDesktop {
        fn new(paths: &AppPaths) -> Self {
            Self {
                state: Arc::new(Mutex::new("direct".to_owned())),
                restore_file: paths.sysproxy_restore_file(),
                seen_at_apply: Arc::default(),
                fail_apply: Arc::default(),
            }
        }

        fn state(&self) -> String {
            self.state.lock().unwrap().clone()
        }
    }

    impl SystemProxy for FakeDesktop {
        type Snapshot = FakeSnapshot;

        async fn snapshot(&self) -> Result<FakeSnapshot, SysProxyError> {
            Ok(FakeSnapshot(self.state()))
        }

        async fn widen(&self, saved: &FakeSnapshot) -> Result<FakeSnapshot, SysProxyError> {
            Ok(saved.clone())
        }

        async fn apply(
            &self,
            proxy: &ManualProxy,
            saved: SnapshotSaved<'_, FakeSnapshot>,
        ) -> Result<(), SysProxyError> {
            let seen = SeenAtApply {
                on_disk: load(&self.restore_file).unwrap(),
                handed: saved.snapshot().clone(),
            };
            self.seen_at_apply.lock().unwrap().push(seen);
            *self.state.lock().unwrap() = format!("manual:{}", proxy.address.port());
            match self.fail_apply.load(Ordering::SeqCst) {
                true => Err(SysProxyError::SnapshotMismatch),
                false => Ok(()),
            }
        }

        async fn restore(&self, snapshot: &FakeSnapshot) -> Result<(), SysProxyError> {
            *self.state.lock().unwrap() = snapshot.0.clone();
            Ok(())
        }
    }

    fn proxy(port: u16) -> ManualProxy {
        ManualProxy {
            address: ProxyAddress::loopback(port),
            bypass: vec!["localhost".to_owned()],
        }
    }

    #[tokio::test]
    async fn enable_saves_the_snapshot_before_applying() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::at(dir.path());
        let desktop = FakeDesktop::new(&paths);
        enable_system_proxy(&paths, &desktop, &proxy(7890))
            .await
            .unwrap();
        assert_eq!(
            (
                desktop.state(),
                desktop.seen_at_apply.lock().unwrap().clone(),
                load::<FakeSnapshot>(&paths.sysproxy_restore_file()).unwrap(),
            ),
            (
                "manual:7890".to_owned(),
                vec![SeenAtApply {
                    on_disk: Some(FakeSnapshot("direct".to_owned())),
                    handed: FakeSnapshot("direct".to_owned()),
                }],
                Some(FakeSnapshot("direct".to_owned())),
            )
        );
    }

    #[tokio::test]
    async fn disable_restores_then_deletes_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::at(dir.path());
        let desktop = FakeDesktop::new(&paths);
        enable_system_proxy(&paths, &desktop, &proxy(7890))
            .await
            .unwrap();
        let restoration = disable_system_proxy(&paths, &desktop).await.unwrap();
        assert_eq!(
            (
                restoration,
                desktop.state(),
                paths.sysproxy_restore_file().exists()
            ),
            (Restoration::Restored, "direct".to_owned(), false)
        );
    }

    #[tokio::test]
    async fn disable_without_a_saved_snapshot_touches_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::at(dir.path());
        let desktop = FakeDesktop::new(&paths);
        *desktop.state.lock().unwrap() = "user-chose-this".to_owned();
        let restoration = disable_system_proxy(&paths, &desktop).await.unwrap();
        assert_eq!(
            (restoration, desktop.state()),
            (Restoration::NothingSaved, "user-chose-this".to_owned())
        );
    }

    #[tokio::test]
    async fn recover_restores_what_a_crashed_run_left_behind() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::at(dir.path());
        let crashed = FakeDesktop::new(&paths);
        enable_system_proxy(&paths, &crashed, &proxy(7890))
            .await
            .unwrap();
        let restarted = crashed.clone();
        let first = recover_system_proxy(&paths, &restarted).await.unwrap();
        let second = recover_system_proxy(&paths, &restarted).await.unwrap();
        assert_eq!(
            (
                first,
                second,
                restarted.state(),
                paths.sysproxy_restore_file().exists()
            ),
            (
                Restoration::Restored,
                Restoration::NothingSaved,
                "direct".to_owned(),
                false
            )
        );
    }

    #[tokio::test]
    async fn enabling_twice_keeps_the_users_original_settings() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::at(dir.path());
        let desktop = FakeDesktop::new(&paths);
        enable_system_proxy(&paths, &desktop, &proxy(7890))
            .await
            .unwrap();
        enable_system_proxy(&paths, &desktop, &proxy(7891))
            .await
            .unwrap();
        let during = desktop.state();
        disable_system_proxy(&paths, &desktop).await.unwrap();
        assert_eq!(
            (during, desktop.state()),
            ("manual:7891".to_owned(), "direct".to_owned())
        );
    }

    #[tokio::test]
    async fn a_failed_apply_leaves_the_desktop_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::at(dir.path());
        let desktop = FakeDesktop::new(&paths);
        desktop.fail_apply.store(true, Ordering::SeqCst);
        let error = enable_system_proxy(&paths, &desktop, &proxy(7890))
            .await
            .unwrap_err();
        assert_eq!(
            (
                matches!(error, SysProxyError::SnapshotMismatch),
                desktop.state(),
                paths.sysproxy_restore_file().exists()
            ),
            (true, "direct".to_owned(), false)
        );
    }

    #[tokio::test]
    async fn an_unreadable_restore_file_is_replaced_on_enable_but_kept_on_recover() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::at(dir.path());
        let desktop = FakeDesktop::new(&paths);
        write_atomic(&paths.sysproxy_restore_file(), b"{ not json").unwrap();
        let recovery = recover_system_proxy(&paths, &desktop).await;
        let kept = paths.sysproxy_restore_file().exists();
        enable_system_proxy(&paths, &desktop, &proxy(7890))
            .await
            .unwrap();
        assert_eq!(
            (
                matches!(recovery, Err(SysProxyError::CorruptSnapshot { .. })),
                kept,
                load::<FakeSnapshot>(&paths.sysproxy_restore_file()).unwrap(),
            ),
            (true, true, Some(FakeSnapshot("direct".to_owned())))
        );
    }
}
