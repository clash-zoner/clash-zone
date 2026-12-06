//! Which app home holds the desktop's proxy.
//!
//! Each home keeps its own restore file, but there is one desktop. A second home that turned the
//! proxy on while the first had it would save the first one's address as the desktop's own
//! setting, and once both quit the desktop would point at a core that no longer runs. So one home
//! at a time holds the desktop's proxy: from before it saves the desktop's settings until it has
//! put them back, it holds an `flock` on a file every home of the user shares, and writes its
//! home there. Another home is refused meanwhile.
//!
//! The lock ends with the process, but a home killed with the proxy on leaves the desktop
//! pointing at its dead core and its restore file behind, and its path in the file. The next home
//! to take the proxy puts that restore file back first, so it never saves the dead address as the
//! desktop's own.

use std::{
    fs::{File, OpenOptions},
    io::{self, Read as _, Seek as _, Write as _},
    os::unix::fs::OpenOptionsExt as _,
    path::{Path, PathBuf},
};

use nix::{
    errno::Errno,
    fcntl::{Flock, FlockArg},
};

use super::SysProxyError;
use crate::paths::APP_ID;

/// The file the homes that change one desktop's proxy share.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxyOwner(PathBuf);

/// The desktop's proxy, held by this home until [`Claim::release`] or the process ends.
#[derive(Debug)]
pub(crate) struct Claim {
    lock: Flock<File>,
    file: PathBuf,
}

impl ProxyOwner {
    /// The user's: in the release build's data directory, whatever home or build flavor runs,
    /// since all of them change the same desktop. `None` without a data directory.
    pub fn for_user() -> Option<Self> {
        dirs::data_dir().map(|data| Self(data.join(APP_ID).join("desktop-proxy.owner")))
    }

    /// `file` in place of the user's, for a desktop of the caller's own, such as a test's.
    pub fn at(file: PathBuf) -> Self {
        Self(file)
    }

    /// Take the desktop's proxy for `home`, or [`SysProxyError::HeldByAnotherHome`] while a
    /// running app holds it for another. Never waits.
    ///
    /// Returns the claim and the home a process killed while it held the proxy left named, when
    /// that is another one: its restore file is to be put back before this home saves the
    /// desktop's settings. The file names `home` only once [`Claim::hold`] is called after that.
    pub(crate) fn claim(&self, home: &Path) -> Result<(Claim, Option<PathBuf>), SysProxyError> {
        let store = |source| SysProxyError::Store {
            path: self.0.clone(),
            source,
        };
        if let Some(dir) = self.0.parent() {
            std::fs::create_dir_all(dir).map_err(store)?;
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(&self.0)
            .map_err(store)?;
        let named = |mut file: &File| {
            let mut named = String::new();
            file.rewind()
                .and_then(|()| file.read_to_string(&mut named))
                .map(|_| PathBuf::from(named.trim()))
        };
        match Flock::lock(file, FlockArg::LockExclusiveNonblock) {
            Ok(lock) => {
                let left_by = Some(named(&lock).map_err(store)?)
                    .filter(|named| !named.as_os_str().is_empty() && named != home);
                let claim = Claim {
                    lock,
                    file: self.0.clone(),
                };
                Ok((claim, left_by))
            }
            Err((file, Errno::EWOULDBLOCK)) => Err(SysProxyError::HeldByAnotherHome {
                home: named(&file).map_err(store)?,
            }),
            Err((_, errno)) => Err(store(io::Error::from(errno))),
        }
    }
}

impl Claim {
    /// Name `home` in the file as the one holding the proxy, so that the next home puts its
    /// restore file back should this process be killed before it does.
    pub(crate) fn hold(&mut self, home: &Path) -> Result<(), SysProxyError> {
        let file: &mut File = &mut self.lock;
        file.set_len(0)
            .and_then(|()| file.rewind())
            .and_then(|()| file.write_all(home.as_os_str().as_encoded_bytes()))
            .and_then(|()| file.sync_all())
            .map_err(|source| SysProxyError::Store {
                path: self.file.clone(),
                source,
            })
    }

    /// Let another home take the proxy: this one has put the desktop's settings back.
    pub(crate) fn release(self) {
        let file: &File = &self.lock;
        if let Err(error) = file.set_len(0) {
            tracing::warn!(%error, "could not clear the desktop proxy's owner");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_home_at_a_time_holds_the_proxy_and_a_killed_ones_is_named() {
        let dir = tempfile::tempdir().unwrap();
        let owner = ProxyOwner::at(dir.path().join("owner"));
        let [first, second] = ["first", "second"].map(|home| dir.path().join(home));
        let left = |claimed: Result<(Claim, Option<PathBuf>), SysProxyError>| {
            claimed.map_err(|error| error.to_string())
        };
        let (mut held, none_left) = left(owner.claim(&first)).unwrap();
        held.hold(&first).unwrap();
        let refused = left(owner.claim(&second)).map(|(_, left_by)| left_by);
        // Killed with the proxy on: the lock goes, the name stays.
        drop(held);
        let (released, left_by) = left(owner.claim(&second)).unwrap();
        released.release();
        let after_release = left(owner.claim(&second)).map(|(_, left_by)| left_by);
        assert_eq!(
            (none_left, refused, left_by, after_release),
            (
                None,
                Err(format!(
                    "the system proxy is held by clash-zone running from {}: turn it off there \
                     first",
                    first.display()
                )),
                Some(first),
                Ok(None)
            )
        );
    }
}
