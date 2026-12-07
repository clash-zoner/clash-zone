//! A downloaded core's way into `<home>/bin`: staged under a name of its own, checked, and swapped
//! in for the one before, which stays as `mihomo.previous` to go back to.

use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, BufReader, Read as _, Write as _},
    os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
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

/// A core downloaded and unpacked into `<home>/bin`, which nothing ran yet: one whose checksum
/// is [`Checksum::Unknown`] runs only once the user trusts it ([`Staged::check`]). Dropped, it is
/// removed.
#[derive(Debug)]
pub struct Staged {
    /// The release's, which the core has to report.
    version: Version,
    checksum: Checksum,
    file: Scratch,
}

/// A core that reported the release's version and took the runtime config, waiting in
/// `<home>/bin` to be installed. Dropped, it is removed.
#[derive(Debug)]
pub struct Checked {
    version: Version,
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

/// Download `release` into `<home>/bin` under a staging name, check the `.gz` against its digest
/// and the source's limits, and unpack it, without running it. `progress` hears of every chunk
/// that arrives.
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
    // A hop whose answer breaks off hands the download to the next, which writes it over.
    let digest = source
        .fetch(&release.url, |mut response| {
            let (progress, packed) = (&progress, packed.path());
            async move {
                let total = response.content_length().or(release.size);
                match total.is_none_or(|total| total <= limits.download) {
                    true => {}
                    false => return Err(CoreDownloadError::TooLarge(limits.download)),
                }
                let mut file = tokio::fs::File::create(packed).await?;
                let mut digest = Context::new(&SHA256);
                let mut received = 0_u64;
                progress(Progress::Receiving { received, total });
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
                    progress(Progress::Receiving { received, total });
                }
                file.flush().await?;
                Ok(digest.finish())
            }
        })
        .await?;
    progress(Progress::Checking);
    let checksum = match release.digest {
        Some(expected) => match digest.as_ref() == expected.as_slice() {
            true => Checksum::Matched,
            false => return Err(CoreDownloadError::DigestMismatch),
        },
        None => Checksum::Unknown,
    };
    // The unpacking owns both files, and stops at its next chunk once this download is dropped:
    // it runs on a thread of its own, which a cancel does not stop, and has to take them along.
    let halted = Arc::new(AtomicBool::new(false));
    let _halt = Halt(Arc::clone(&halted));
    let core = tokio::task::spawn_blocking(move || unpack(packed, core, limits.core, &halted))
        .await
        .map_err(io::Error::other)??;
    Ok(Staged {
        version: release.version.clone(),
        checksum,
        file: core,
    })
}

/// Raises its flag when dropped, as a download is when it is cancelled or the app quits.
struct Halt(Arc<AtomicBool>);

impl Drop for Halt {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Gunzip `packed` into `core`, an executable of at most `limit` bytes, written to disk, and give
/// `core` back; `packed` goes either way. A raised `halted` stops it at the next chunk, and both
/// go then.
fn unpack(
    packed: Scratch,
    core: Scratch,
    limit: u64,
    halted: &AtomicBool,
) -> Result<Scratch, CoreDownloadError> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o755)
        .open(core.path())?;
    let mut gzip = GzDecoder::new(BufReader::new(File::open(packed.path())?));
    let mut chunk = vec![0_u8; 64 * 1024];
    let mut unpacked = 0_u64;
    loop {
        if halted.load(Ordering::Relaxed) {
            return Err(io::Error::from(io::ErrorKind::Interrupted).into());
        }
        let read = gzip.read(&mut chunk).map_err(CoreDownloadError::NotGzip)?;
        unpacked += read as u64;
        match (read, unpacked > limit) {
            (0, _) => break,
            (_, true) => return Err(CoreDownloadError::TooLarge(limit)),
            (_, false) => file.write_all(&chunk[..read])?,
        }
    }
    file.sync_all()?;
    Ok(core)
}

impl Staged {
    pub fn version(&self) -> &Version {
        &self.version
    }

    pub fn checksum(&self) -> Checksum {
        self.checksum
    }

    /// Run the core for the first time: its `-v` has to report the release's version, and
    /// `mihomo -t` has to take the runtime config the app runs, when there is one. Running it is
    /// trusting it, which a core whose checksum is unknown needs the user for first.
    pub async fn check(self, paths: &AppPaths) -> Result<Checked, CoreDownloadError> {
        let reported = version::of(self.file.path()).await?;
        match reported == self.version {
            true => {}
            false => {
                return Err(CoreDownloadError::OtherVersion {
                    expected: self.version,
                    reported,
                });
            }
        }
        // Before the first start there is none, and the start checks the config itself.
        let config = paths.runtime_config();
        if config.is_file() {
            runtime::validate(self.file.path(), &paths.core_home(), &config)
                .await
                .map_err(CoreDownloadError::Rejected)?;
        }
        Ok(Checked {
            version: reported,
            file: self.file,
        })
    }
}

impl Checked {
    pub fn version(&self) -> &Version {
        &self.version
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

#[cfg(test)]
mod tests {
    use std::{fs, io::Write as _, sync::atomic::AtomicBool};

    use flate2::{Compression, write::GzEncoder};

    use super::{Scratch, unpack};

    #[test]
    fn an_unpacking_whose_download_was_dropped_stops_and_leaves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(&[0; 1024 * 1024]).unwrap();
        let packed = dir.path().join(".mihomo-00.part");
        fs::write(&packed, encoder.finish().unwrap()).unwrap();
        let unpacked = unpack(
            Scratch(Some(packed)),
            Scratch(Some(dir.path().join(".mihomo-00"))),
            1 << 30,
            &AtomicBool::new(true),
        );
        assert_eq!(
            (
                unpacked.map(|_| ()).map_err(|error| error.to_string()),
                fs::read_dir(dir.path()).unwrap().count()
            ),
            (
                Err("the downloaded core could not be stored: operation interrupted".to_owned()),
                0
            )
        );
    }
}
