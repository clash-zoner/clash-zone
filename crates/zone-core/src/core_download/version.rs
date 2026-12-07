//! mihomo's versions: a release's tag, as `version.txt` names it, and what a core reports with
//! `-v`.

use std::{fmt, io, path::Path, process::Stdio, time::Duration};

use nutype::nutype;
use tokio::process::Command;

use super::CoreDownloadError;

/// How long `mihomo -v` may take; it prints and exits at once.
const REPORT_WITHIN: Duration = Duration::from_secs(10);
/// How often a core just written is run again while the system says it is still being written:
/// another thread's child can hold it open for writing between its fork and its exec.
const BUSY_RETRIES: u32 = 20;

/// The version the core at `binary` reports with `-v`.
pub(super) async fn of(binary: &Path) -> Result<Version, CoreDownloadError> {
    let mut busy = 0;
    let output = loop {
        let run = tokio::time::timeout(
            REPORT_WITHIN,
            Command::new(binary)
                .arg("-v")
                .stdin(Stdio::null())
                .kill_on_drop(true)
                .output(),
        )
        .await
        .map_err(|_| CoreDownloadError::NoReport(binary.to_owned()))?;
        match run {
            Err(error)
                if error.kind() == io::ErrorKind::ExecutableFileBusy && busy < BUSY_RETRIES =>
            {
                busy += 1;
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(source) => {
                return Err(CoreDownloadError::Run {
                    binary: binary.to_owned(),
                    source,
                });
            }
            Ok(output) => break output,
        }
    };
    Version::reported(&String::from_utf8_lossy(&output.stdout))
        .ok_or_else(|| CoreDownloadError::NoReport(binary.to_owned()))
}

/// A mihomo version such as `v1.19.34`, the same whether a release's tag or a core named it.
///
/// It is held trimmed and without the leading `v`, which a release build prints and a build from
/// source does not, and only as digits, letters, dots and dashes that start with a digit: it goes
/// into a URL and a file name.
#[nutype(
    sanitize(with = |version: String| {
        let version = version.trim();
        version.strip_prefix('v').unwrap_or(version).to_owned()
    }),
    validate(predicate = |bare: &str| {
        bare.starts_with(|c: char| c.is_ascii_digit())
            && bare.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
    }),
    derive(Debug, Clone, PartialEq, Eq, AsRef)
)]
pub struct Version(String);

impl Version {
    /// The tag `version.txt` names, such as `v1.19.34` and a newline. Anything else, such as a
    /// mirror's error page, is `None`.
    pub(super) fn from_tag(text: &str) -> Option<Self> {
        match text.trim().starts_with('v') {
            true => Self::try_new(text).ok(),
            false => None,
        }
    }

    /// The version in `mihomo -v`'s output, whose first line reads
    /// `Mihomo Meta v1.19.34 linux amd64 with go1.26.0 …`.
    pub(super) fn reported(output: &str) -> Option<Self> {
        match output
            .lines()
            .next()?
            .split_whitespace()
            .collect::<Vec<_>>()[..]
        {
            ["Mihomo", "Meta", version, ..] => Self::try_new(version).ok(),
            _ => None,
        }
    }

    /// The release's tag: `v1.19.34`.
    pub fn tag(&self) -> String {
        format!("v{}", self.as_ref())
    }
}

/// The tag: `v1.19.34`.
impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "v{}", self.as_ref())
    }
}

#[cfg(test)]
mod tests {
    use super::Version;

    #[test]
    fn a_tag_is_a_v_and_a_version_that_fits_in_a_url() {
        assert_eq!(
            [
                "v1.19.34\n",
                " v1.20.0-rc1 ",
                "1.19.34",
                "v1.19.34/../x",
                "<html>",
                "",
            ]
            .map(|text| Version::from_tag(text).map(|version| version.tag())),
            [
                Some("v1.19.34".to_owned()),
                Some("v1.20.0-rc1".to_owned()),
                None,
                None,
                None,
                None,
            ]
        );
    }

    #[test]
    fn a_core_reports_its_version_with_or_without_the_v() {
        assert_eq!(
            [
                // A release build.
                "Mihomo Meta v1.19.34 linux amd64 with go1.26.0 Mon Nov 24 03:14:15 UTC 2026\n\
                 Use tags: with_gvisor\n",
                // mihomo 1.19.34 as nixpkgs builds it.
                "Mihomo Meta 1.19.34 linux amd64 with go1.27.4 unknown time\n\
                 Use tags: with_gvisor\n",
                "Clash v1.18.0 linux amd64\n",
                "",
            ]
            .map(Version::reported),
            [
                Version::from_tag("v1.19.34"),
                Version::from_tag("v1.19.34"),
                None,
                None,
            ]
        );
    }
}
