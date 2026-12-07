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

/// What x86-64-v2 adds to v1, as Go checks it before a v2 build starts.
const V2: [Feature; 7] = [
    Feature::Cmpxchg16b,
    Feature::LahfSahf,
    Feature::Popcnt,
    Feature::Sse3,
    Feature::Ssse3,
    Feature::Sse41,
    Feature::Sse42,
];
/// What x86-64-v3 adds to v2.
const V3: [Feature; 8] = [
    Feature::Avx,
    Feature::Avx2,
    Feature::Bmi1,
    Feature::Bmi2,
    Feature::F16c,
    Feature::Fma,
    Feature::Lzcnt,
    Feature::Movbe,
];

/// A processor feature an x86-64 level needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Feature {
    Cmpxchg16b,
    /// LAHF and SAHF in 64-bit mode.
    LahfSahf,
    Popcnt,
    Sse3,
    Ssse3,
    Sse41,
    Sse42,
    Avx,
    Avx2,
    Bmi1,
    Bmi2,
    F16c,
    Fma,
    Lzcnt,
    Movbe,
}

/// The highest x86-64 level a processor with the features `has` says it has runs: one that lacks
/// any feature of a level falls back to the one below.
fn level_with(has: impl Fn(Feature) -> bool) -> Level {
    match (V2.into_iter().all(&has), V3.into_iter().all(&has)) {
        (true, true) => Level::V3,
        (true, false) => Level::V2,
        (false, _) => Level::V1,
    }
}

/// The highest x86-64 level this processor runs.
#[cfg(target_arch = "x86_64")]
fn level() -> Level {
    use std::arch::is_x86_feature_detected as has;
    level_with(|feature| match feature {
        Feature::Cmpxchg16b => has!("cmpxchg16b"),
        // CPUID's extended leaf 0x8000_0001, which every x86-64 processor has, says it in ECX's
        // lowest bit; the standard library does not detect it.
        Feature::LahfSahf => std::arch::x86_64::__cpuid(0x8000_0001).ecx & 1 == 1,
        Feature::Popcnt => has!("popcnt"),
        Feature::Sse3 => has!("sse3"),
        Feature::Ssse3 => has!("ssse3"),
        Feature::Sse41 => has!("sse4.1"),
        Feature::Sse42 => has!("sse4.2"),
        Feature::Avx => has!("avx"),
        Feature::Avx2 => has!("avx2"),
        Feature::Bmi1 => has!("bmi1"),
        Feature::Bmi2 => has!("bmi2"),
        Feature::F16c => has!("f16c"),
        Feature::Fma => has!("fma"),
        Feature::Lzcnt => has!("lzcnt"),
        Feature::Movbe => has!("movbe"),
    })
}

/// Only an x86-64 processor has levels; any other is never asked.
#[cfg(not(target_arch = "x86_64"))]
fn level() -> Level {
    Level::V1
}

#[cfg(test)]
mod tests {
    use super::{Arch, Feature, Level, Os, Target, V2, V3, level_with};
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
                asset(Os::Darwin, Arch::Amd64(Level::V1)),
                asset(Os::Darwin, Arch::Amd64(Level::V2)),
                asset(Os::Darwin, Arch::Amd64(Level::V3)),
            ],
            [
                "mihomo-linux-arm64-v1.19.34.gz",
                "mihomo-linux-amd64-v1-v1.19.34.gz",
                "mihomo-linux-amd64-v2-v1.19.34.gz",
                "mihomo-linux-amd64-v3-v1.19.34.gz",
                "mihomo-darwin-arm64-v1.19.34.gz",
                "mihomo-darwin-amd64-v1-v1.19.34.gz",
                "mihomo-darwin-amd64-v2-v1.19.34.gz",
                "mihomo-darwin-amd64-v3-v1.19.34.gz",
            ]
            .map(str::to_owned)
        );
    }

    #[test]
    fn a_processor_that_lacks_a_feature_of_a_level_falls_back_to_the_one_below() {
        let without = |missing: &'static [Feature]| {
            level_with(move |feature| {
                (V2.contains(&feature) || V3.contains(&feature)) && !missing.contains(&feature)
            })
        };
        assert_eq!(
            [
                without(&[]),
                without(&[Feature::Movbe]),
                without(&[Feature::LahfSahf]),
                without(&[Feature::Cmpxchg16b, Feature::Avx2]),
                without(&V2),
            ],
            [Level::V3, Level::V2, Level::V1, Level::V1, Level::V1]
        );
    }
}
