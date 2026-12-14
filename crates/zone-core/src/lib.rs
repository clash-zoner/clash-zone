//! UI-agnostic core of clash-zone.
//!
//! It owns the app's files, runs or attaches to mihomo, manages profiles and the runtime config,
//! and integrates with the desktop (system proxy, autostart, single instance). It has no GUI
//! dependency, so everything here is testable headless.

mod atomic;
mod autostart;
mod backup;
mod core_download;
mod critical;
mod deeplink;
mod error_chain;
mod events;
#[cfg(test)]
mod fake_http;
mod http;
mod instance;
mod ipinfo;
mod overlay;
mod paths;
mod platform;
mod profiles;
mod proxy_address;
mod runtime;
mod session;
mod settings;
mod stats;
mod supervisor;
mod sysproxy;
mod unlock;

pub use autostart::{Autostart, AutostartError, AutostartRoot, Launch};
pub use backup::{
    BackupError, Manifest, RemoteBackup, WebDavClient, due as backup_due, export as export_backup,
    export_bytes as export_backup_bytes, import as import_backup,
    import_bytes as import_backup_bytes,
};
pub use core_download::{
    Checked as CheckedCore, Checksum, CoreDownloadError, Cores, DownloadMirror,
    DownloadMirrorError, DownloadProxy, DownloadProxyError, Installed as InstalledCore,
    Progress as DownloadProgress, Release as CoreRelease, Source as DownloadSource,
    Staged as StagedCore, Version as CoreVersion, cores as local_cores, download as download_core,
    latest as latest_core, release as core_release, sweep as sweep_core_downloads,
};
pub use critical::Critical;
pub use deeplink::DeepLink;
pub use events::{CoreEvent, CoreState};
pub use instance::{Instance, InstanceError, InstanceMessage, PrimaryInstance};
pub use ipinfo::{
    IpInfo, IpInfoClient, IpInfoError, Provider as IpInfoProvider,
    ProviderFailure as IpInfoProviderFailure, ProviderKind as IpInfoProviderKind,
};
pub use overlay::{Insertions, Overlay, OverlayError, compose as compose_overlay};
pub use paths::{APP_ID, AppPaths, BuildFlavor};
pub use platform::{Platform, TunSupport};
pub use profiles::{
    FetchRoute, Profile, ProfileError, ProfileId, ProfileIndex, ProfileName, ProfileSource,
    ProfileStore, SubscriptionUsage, UpdatePolicy,
};
pub use proxy_address::ProxyAddress;
pub use runtime::{
    RuntimeError, UNLOCK_GROUP, ValidationError, build as build_runtime_config, promote_last_good,
    restore_last_good, validate as validate_runtime_config, write as write_runtime_config,
};
pub use session::{DesktopIntegration, Session, SessionError, Switch, TookOver};
pub use settings::{
    AttachEndpoint, BackupSchedule, BackupSettings, ColumnPreference, ConfigDelivery,
    ControllerSettings, CoreDownloadSettings, CoreSettings, CoreSource, HotkeySettings, Palette,
    ProfileSettings, Settings, SettingsError, SidebarLayout, SystemProxySettings, ThemeMode,
    TunSettings, TunStack, UiSettings, WebDavSettings,
};
pub use stats::{
    BREAKDOWN_KEYS, Breakdown, CLOSED_KEPT, Closed, Collector, Completeness, Day, DayTotals,
    Dimension, Folded, History, Keep, Keys, Ledger, Moved, Range, Ranked, Report, StatsError,
    StatsSettings, Tally, Tallying,
};
pub use supervisor::{Ownership, Supervisor, SupervisorError};
pub use sysproxy::{
    Command, CommandRunner, DesktopProxy, DesktopSnapshot, GnomeProxy, GnomeSetting, GnomeSnapshot,
    KdeEntry, KdeProxy, KdeSnapshot, MacosAutoProxy, MacosProxy, MacosProxyEntry,
    MacosServiceSnapshot, MacosSnapshot, ManualProxy, ProcessRunner, ProxyOwner, Restoration,
    SnapshotSaved, SysProxyError, SystemProxy, disable_system_proxy, enable_system_proxy,
    recover_system_proxy,
};
pub use unlock::{
    CheckResult as UnlockCheckResult, Probe as UnlockProbe, Route as UnlockRoute,
    Service as UnlockService, Status as UnlockStatus, UnlockCache, UnlockError, UnlockRunner,
};
