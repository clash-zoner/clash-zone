//! mihomo's versions: a release's tag, as `version.txt` names it, and what a core reports with
//! `-v`.

use std::fmt;

/// A mihomo version such as `v1.19.34`, the same whether a release's tag or a core named it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version(
    /// Without the leading `v`, which a release build prints and a build from source does not.
    String,
);

impl Version {
    /// The tag `version.txt` names, such as `v1.19.34` and a newline. Anything else, such as a
    /// mirror's error page, is `None`: the tag goes into a URL and a file name.
    pub(super) fn from_tag(text: &str) -> Option<Self> {
        Self::parse(text.trim().strip_prefix('v')?)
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
            ["Mihomo", "Meta", version, ..] => {
                Self::parse(version.strip_prefix('v').unwrap_or(version))
            }
            _ => None,
        }
    }

    fn parse(bare: &str) -> Option<Self> {
        Some(bare)
            .filter(|bare| {
                bare.starts_with(|c: char| c.is_ascii_digit())
                    && bare
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
            })
            .map(|bare| Self(bare.to_owned()))
    }

    /// The release's tag: `v1.19.34`.
    pub fn tag(&self) -> String {
        format!("v{}", self.0)
    }
}

/// The tag: `v1.19.34`.
impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "v{}", self.0)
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
