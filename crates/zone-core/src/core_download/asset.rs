//! Which of a release's assets runs on this machine.
//!
//! MetaCubeX/mihomo's build workflow names each build `mihomo-<os>-<output>-<tag>.gz`. For amd64
//! it builds every x86-64 microarchitecture level, as `amd64-v1`, `amd64-v2` and `amd64-v3`; the
//! bare `amd64` is v3 too, and `amd64-compatible` is v1 under the old name the workflow says it
//! will drop. The download takes the explicit level this processor runs. The plain darwin builds
//! use the project's patched Go, which runs on macOS 10.13 and later, so the `-goNNN` builds for
//! older macOS are left out.

use super::Version;

/// An operating system the release has a build for, and the app runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Os {
    Linux,
    Darwin,
}

/// An x86-64 microarchitecture level, which an amd64 build needs at least.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Level {
    V1,
    V2,
    V3,
}

/// A processor the release has a build for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Arch {
    Arm64,
    Amd64(Level),
}

/// A machine a release asset runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Target {
    pub os: Os,
    pub arch: Arch,
}

impl Target {
    /// This machine; `None` where the release has no build the app downloads.
    pub(super) fn current() -> Option<Self> {
        let os = match std::env::consts::OS {
            "linux" => Some(Os::Linux),
            "macos" => Some(Os::Darwin),
            _ => None,
        }?;
        let arch = match std::env::consts::ARCH {
            "aarch64" => Some(Arch::Arm64),
            "x86_64" => Some(Arch::Amd64(level())),
            _ => None,
        }?;
        Some(Self { os, arch })
    }

    /// The name of this machine's asset in the release of `version`, such as
    /// `mihomo-linux-amd64-v3-v1.19.34.gz`.
    pub(super) fn asset(self, version: &Version) -> String {
        let os = match self.os {
            Os::Linux => "linux",
            Os::Darwin => "darwin",
        };
        let arch = match self.arch {
            Arch::Arm64 => "arm64",
            Arch::Amd64(Level::V1) => "amd64-v1",
            Arch::Amd64(Level::V2) => "amd64-v2",
            Arch::Amd64(Level::V3) => "amd64-v3",
        };
        format!("mihomo-{os}-{arch}-{}.gz", version.tag())
    }
}

/// The highest x86-64 microarchitecture level this processor runs, as Go checks it before an
/// amd64 build of that level starts.
#[cfg(target_arch = "x86_64")]
fn level() -> Level {
    use std::arch::is_x86_feature_detected as has;
    let v2 = has!("cmpxchg16b")
        && has!("popcnt")
        && has!("sse3")
        && has!("ssse3")
        && has!("sse4.1")
        && has!("sse4.2");
    let v3 = v2
        && has!("avx")
        && has!("avx2")
        && has!("bmi1")
        && has!("bmi2")
        && has!("f16c")
        && has!("fma")
        && has!("lzcnt")
        && has!("movbe");
    match (v2, v3) {
        (_, true) => Level::V3,
        (true, false) => Level::V2,
        (false, false) => Level::V1,
    }
}

/// Only an x86-64 processor has levels; any other is never asked.
#[cfg(not(target_arch = "x86_64"))]
fn level() -> Level {
    Level::V1
}

#[cfg(test)]
mod tests {
    use super::{Arch, Level, Os, Target};
    use crate::core_download::Version;

    #[test]
    fn each_machine_gets_its_own_build_of_the_release() {
        let version = Version::from_tag("v1.19.34\n").unwrap();
        let asset = |os, arch| Target { os, arch }.asset(&version);
        assert_eq!(
            [
                asset(Os::Linux, Arch::Arm64),
                asset(Os::Linux, Arch::Amd64(Level::V1)),
                asset(Os::Linux, Arch::Amd64(Level::V2)),
                asset(Os::Linux, Arch::Amd64(Level::V3)),
                asset(Os::Darwin, Arch::Arm64),
                asset(Os::Darwin, Arch::Amd64(Level::V3)),
            ],
            [
                "mihomo-linux-arm64-v1.19.34.gz",
                "mihomo-linux-amd64-v1-v1.19.34.gz",
                "mihomo-linux-amd64-v2-v1.19.34.gz",
                "mihomo-linux-amd64-v3-v1.19.34.gz",
                "mihomo-darwin-arm64-v1.19.34.gz",
                "mihomo-darwin-amd64-v3-v1.19.34.gz",
            ]
            .map(str::to_owned)
        );
    }
}
