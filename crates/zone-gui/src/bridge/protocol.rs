//! The messages between the window (GPUI thread) and the worker (tokio thread).
//!
//! Every page talks to the core only through these: a page sends a [`Command`] and renders what
//! the [`Event`]s it receives put into the store.

use std::collections::BTreeMap;

use jiff::Timestamp;
use mihomo_client::{
    Configs, Connections, LogLevel, LogLine, Memory, Mode, Proxy, ProxyProvider, Rule,
    RuleProvider, Traffic,
};
use zone_core::{
    CoreState, IpInfo, Profile, ProfileId, ProfileName, RemoteBackup, Settings, Switch,
    UnlockCheckResult, UnlockRoute, UnlockService, UpdatePolicy,
};

use super::change::SettingsChange;
use crate::tray_menu::TrayState;

/// Data the window can ask the worker to (re)load.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Data {
    Configs,
    Proxies,
    ProxyProviders,
    Rules,
    RuleProviders,
    Profiles,
    Backups,
    /// The unlock results saved by earlier checks, one `Event::Unlock` each.
    Unlock,
    /// Whether the app starts at login.
    Autostart,
}

/// A realtime stream the window can subscribe to while a page that shows it is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Feed {
    Traffic,
    Memory,
    Logs(LogLevel),
    Connections,
}

/// What a delay test measures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DelayTarget {
    /// One proxy or group, by name.
    Proxy(String),
    /// Every member of a group, each on its own (see `bridge::delay`). `members` are the ones the
    /// window shows as being tested; each gets a result, a failed one included, so none stays
    /// "testing".
    Group { group: String, members: Vec<String> },
}

/// Requests from the window to the worker.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    Refresh(Data),
    Watch(Feed, Switch),
    SetMode(Mode),
    Select {
        group: String,
        member: String,
    },
    TestDelay(DelayTarget),
    /// Clear the member a url-test or fallback group was fixed to, so it picks again by itself.
    Unfix(String),
    ActivateProfile(ProfileId),
    /// Download a subscription and add it as a profile called `name`.
    ImportProfile {
        url: String,
        name: ProfileName,
    },
    AddLocalProfile {
        name: String,
        yaml: String,
    },
    UpdateProfile(ProfileId),
    UpdateAllProfiles,
    RemoveProfile(ProfileId),
    RenameProfile(ProfileId, String),
    ReorderProfiles(Vec<ProfileId>),
    SetUpdatePolicy(ProfileId, UpdatePolicy),
    /// Open the profile's YAML, or its overlay, in the desktop's default editor.
    EditProfile(ProfileId, EditTarget),
    /// Re-apply the active profile after its files changed on disk.
    ReloadConfig,
    SetSystemProxy(Switch),
    SetTun(Switch),
    /// Start the app at login, or stop doing so.
    SetAutostart(Switch),
    /// Change the settings: what changed between the two goes onto the settings in effect (see
    /// `bridge::change`).
    SaveSettings(Box<SettingsChange>),
    CloseConnection(String),
    CloseAllConnections,
    UpdateProxyProvider(String),
    HealthcheckProxyProvider(String),
    UpdateRuleProvider(String),
    FlushDns,
    FlushFakeIp,
    RestartCore,
    /// Check `services`, sending their requests the way `route` says.
    CheckUnlock {
        services: Vec<UnlockService>,
        route: UnlockRoute,
    },
    LookupIp,
    ExportBackup(std::path::PathBuf),
    ImportBackup(std::path::PathBuf),
    UploadBackup,
    RestoreBackup(String),
    DeleteBackup(String),
    /// A `clash://` link the desktop handed the app (macOS delivers them to the running app).
    OpenLink(String),
}

/// Which file of a profile to edit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditTarget {
    Profile,
    Overlay,
}

/// How a notice is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Info,
    Success,
    Error,
}

/// What the worker tells the window.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// The session could not start; `reason` is shown in place of the pages.
    StartFailed(String),
    Core(CoreState),
    /// The settings in effect. Sent after every [`Command::SaveSettings`], whether the change was
    /// taken or put back, and whenever something else changed them.
    Settings(Box<Settings>),
    /// The worker is done with a [`Command::SaveSettings`], one event per command: it took the
    /// change, put it back, or could not save it. The [`Event::Settings`] it led to comes first.
    SaveAnswered,
    Profiles {
        profiles: Vec<Profile>,
        active: Option<ProfileId>,
    },
    /// The worker added the local profile a [`Command::AddLocalProfile`] sent, as it was sent; one
    /// it refused is answered with a notice only.
    LocalProfileAdded {
        name: String,
        yaml: String,
    },
    SystemProxy(Switch),
    Configs(Box<Configs>),
    Proxies(BTreeMap<String, Proxy>),
    ProxyProviders(BTreeMap<String, ProxyProvider>),
    Rules(Vec<Rule>),
    RuleProviders(BTreeMap<String, RuleProvider>),
    /// A delay result in milliseconds; `None` when the test failed or timed out. `at` is when it
    /// arrived, so the window can let it expire.
    Delay {
        name: String,
        delay: Option<u16>,
        at: Timestamp,
    },
    Traffic(Traffic),
    Memory(Memory),
    Logs(Vec<LogLine>),
    Connections(Box<Connections>),
    /// A realtime stream dropped and is reconnecting.
    FeedLost(Feed),
    Unlock(UnlockCheckResult),
    /// How many unlock checks run now, sent whenever the count changes. The worker refuses
    /// another node in the unlock group while any does.
    UnlockChecks(usize),
    IpInfo(Result<IpInfo, String>),
    Backups(Vec<RemoteBackup>),
    /// Whether the app starts at login; `None` when the entry cannot be read.
    Autostart(Option<Switch>),
    Notice(Severity, String),
    /// Another launch asked for the window.
    Window(WindowRequest),
    /// What the tray menu shows, for a status item the main thread owns.
    #[cfg_attr(
        target_os = "linux",
        expect(dead_code, reason = "the Linux tray lives on the worker")
    )]
    Tray(TrayState),
    /// The worker has stopped: it restored the system proxy and stopped a managed core. The app
    /// quits.
    Stopped,
    /// The worker moved to another core. Delay tests, unlock checks and exit-IP lookups still
    /// running against the old one will not report back (see `bridge::replies`).
    CoreReplaced,
}

/// What another launch, or the tray, asked the window to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowRequest {
    Show,
    Toggle,
    Quit,
}
