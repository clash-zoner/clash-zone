//! A downloaded core's way into `<home>/bin`: staged under a name of its own, checked, and swapped
//! in for the one before, which stays as `mihomo.previous` to go back to.

use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, BufReader, Read as _},
    os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _},
    path::{Path, PathBuf},
};

use aws_lc_rs::digest::{Context, SHA256};
use flate2::read::GzDecoder;
use tokio::io::AsyncWriteExt as _;

use super::{CoreDownloadError, Progress, Release, Source, Version, version};
use crate::{AppPaths, runtime};

/// What the files a download stages in `<home>/bin` start with.
const STAGING: &str = ".mihomo-";
/// The core that was at `<home>/bin/mihomo` before the last install.
const PREVIOUS: &str = "mihomo.previous";

/// Whether a download matched the digest GitHub lists for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Checksum {
    Matched,
    /// GitHub's API could not be reached, or lists none: only the user can say whether to trust
    /// what came, from a mirror maybe.
    Unknown,
}

/// A core downloaded and checked, waiting in `<home>/bin` to be installed; dropped, it is removed.
#[derive(Debug)]
pub struct Staged {
    version: Version,
    checksum: Checksum,
    file: Scratch,
}

/// A core just installed at `<home>/bin/mihomo`.
#[derive(Debug)]
pub struct Installed {
    pub version: Version,
    previous: Previous,
}

/// Whether an install kept a core from before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Previous {
    Kept,
    None,
}

/// A file a download writes, removed when dropped unless kept: a download cancelled or failed
/// leaves nothing behind.
#[derive(Debug)]
struct Scratch(Option<PathBuf>);

impl Scratch {
    fn path(&self) -> &Path {
        self.0.as_deref().unwrap_or(Path::new(""))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = fs::remove_file(path);
        }
    }
}

/// Download `release` into `<home>/bin` under a staging name, and check it: the `.gz` against
/// its digest and the source's limits, the core in it against the release's version (`-v`) and
/// the runtime config the app runs (`mihomo -t`), when there is one. `progress` hears of every
/// chunk that arrives.
pub(super) async fn stage(
    source: &Source,
    paths: &AppPaths,
    release: &Release,
    progress: impl Fn(Progress),
) -> Result<Staged, CoreDownloadError> {
    let target = paths.downloaded_core();
    let dir = target.parent().unwrap_or(paths.home()).to_owned();
    DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;
    let mut random = [0_u8; 8];
    getrandom::fill(&mut random).map_err(io::Error::other)?;
    let name = random
        .iter()
        .fold(STAGING.to_owned(), |name, byte| format!("{name}{byte:02x}"));
    let packed = Scratch(Some(dir.join(format!("{name}.part"))));
    let core = Scratch(Some(dir.join(&name)));
    let limits = source.limits;
    let mut response = source.get(&release.url).await?;
    let total = response.content_length().or(release.size);
    match total.is_none_or(|total| total <= limits.download) {
        true => {}
        false => return Err(CoreDownloadError::TooLarge(limits.download)),
    }
    let mut file = tokio::fs::File::create(packed.path()).await?;
    let mut digest = Context::new(&SHA256);
    let mut received = 0_u64;
    progress(Progress { received, total });
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| CoreDownloadError::Interrupted(error.without_url()))?
    {
        received += chunk.len() as u64;
        match received <= limits.download {
            true => {}
            false => return Err(CoreDownloadError::TooLarge(limits.download)),
        }
        digest.update(&chunk);
        file.write_all(&chunk).await?;
        progress(Progress { received, total });
    }
    file.flush().await?;
    drop(file);
    let checksum = match release.digest {
        Some(expected) => match digest.finish().as_ref() == expected.as_slice() {
            true => Checksum::Matched,
            false => return Err(CoreDownloadError::DigestMismatch),
        },
        None => Checksum::Unknown,
    };
    let (from, to) = (packed.path().to_owned(), core.path().to_owned());
    tokio::task::spawn_blocking(move || unpack(&from, &to, limits.core))
        .await
        .map_err(io::Error::other)??;
    drop(packed);
    let reported = version::of(core.path()).await?;
    match reported == release.version {
        true => {}
        false => {
            return Err(CoreDownloadError::OtherVersion {
                expected: release.version.clone(),
                reported,
            });
        }
    }
    // Before the first start there is none, and the start checks the config itself.
    let config = paths.runtime_config();
    if config.is_file() {
        runtime::validate(core.path(), &paths.core_home(), &config)
            .await
            .map_err(CoreDownloadError::Rejected)?;
    }
    Ok(Staged {
        version: reported,
        checksum,
        file: core,
    })
}

/// Gunzip `from` into `to`, an executable of at most `limit` bytes, written to disk.
fn unpack(from: &Path, to: &Path, limit: u64) -> Result<(), CoreDownloadError> {
    let mut core = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o755)
        .open(to)?;
    let unpacked = io::copy(
        &mut GzDecoder::new(BufReader::new(File::open(from)?)).take(limit + 1),
        &mut core,
    )
    .map_err(CoreDownloadError::NotGzip)?;
    match unpacked > limit {
        true => Err(CoreDownloadError::TooLarge(limit)),
        false => Ok(core.sync_all()?),
    }
}

impl Staged {
    pub fn version(&self) -> &Version {
        &self.version
    }

    pub fn checksum(&self) -> Checksum {
        self.checksum
    }

    /// Put this core at `<home>/bin/mihomo` in one step, the core there before kept as
    /// `mihomo.previous` to go back to ([`Installed::roll_back`]).
    pub fn install(mut self, paths: &AppPaths) -> Result<Installed, CoreDownloadError> {
        let target = paths.downloaded_core();
        let previous = target.with_file_name(PREVIOUS);
        match fs::remove_file(&previous) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let kept = match fs::hard_link(&target, &previous) {
            Ok(()) => Previous::Kept,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Previous::None,
            Err(error) => return Err(error.into()),
        };
        fs::rename(self.file.path(), &target)?;
        self.file.0 = None;
        if let Some(dir) = target.parent() {
            File::open(dir)?.sync_all()?;
        }
        Ok(Installed {
            version: self.version.clone(),
            previous: kept,
        })
    }
}

impl Installed {
    /// Put the core that was at `<home>/bin/mihomo` before this install back. A first install
    /// had none, and leaves the new one there: it runs only while the settings name it.
    pub fn roll_back(&self, paths: &AppPaths) -> io::Result<()> {
        let target = paths.downloaded_core();
        match self.previous {
            Previous::Kept => fs::rename(target.with_file_name(PREVIOUS), target),
            Previous::None => Ok(()),
        }
    }
}

/// Remove what downloads that never finished left in `<home>/bin`, as a crash or a kill can.
pub(super) fn sweep(paths: &AppPaths) {
    let target = paths.downloaded_core();
    let Some(listing) = target.parent().and_then(|dir| fs::read_dir(dir).ok()) else {
        return;
    };
    listing
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(STAGING))
        .for_each(|entry| {
            if let Err(error) = fs::remove_file(entry.path()) {
                tracing::warn!(%error, file = %entry.path().display(), "could not remove a stale download");
            }
        });
}
