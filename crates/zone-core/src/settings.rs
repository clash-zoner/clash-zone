use std::{io, net::SocketAddr, path::Path, path::PathBuf};

use mihomo_client::{LogLevel, Mode};
use serde::{Deserialize, Serialize};

use crate::{
    atomic::write_atomic,
    core_download::{DownloadMirror, DownloadProxy},
    stats::StatsSettings,
};

/// Everything the user configures, persisted as `settings.toml`.
///
/// Missing keys take their defaults, so older files keep loading after new settings are added.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Settings {
    pub core: CoreSettings,
    pub system_proxy: SystemProxySettings,
    pub profiles: ProfileSettings,
    pub ui: UiSettings,
    pub backup: BackupSettings,
}

/// How the core runs and the keys the app enforces on every runtime config.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct CoreSettings {
    pub source: CoreSource,
    pub mode: Mode,
    pub mixed_port: u16,
    /// A second listener, on `127.0.0.1` only, that sends everything through the node picked for
    /// the unlock checks, whatever the mode and the rules say.
    pub unlock_port: u16,
    pub allow_lan: bool,
    pub log_level: LogLevel,
    pub ipv6: bool,
    pub tun: TunSettings,
    /// Traffic statistics, which ask the core to name the program behind each connection.
    pub stats: StatsSettings,
    pub controller: ControllerSettings,
    /// Where the core is downloaded from when the user asks for it; no running core reads it.
    pub download: CoreDownloadSettings,
}

impl Default for CoreSettings {
    fn default() -> Self {
        Self {
            source: CoreSource::default(),
            mode: Mode::Rule,
            mixed_port: 7890,
            // Next to the mixed port, and clear of the ports other Clash clients default to.
            unlock_port: 7889,
            allow_lan: false,
            log_level: LogLevel::Info,
            ipv6: false,
            tun: TunSettings::default(),
            stats: StatsSettings::default(),
            controller: ControllerSettings::default(),
            download: CoreDownloadSettings::default(),
        }
    }
}

impl CoreSettings {
    /// Whether a core runs alike under both: they differ at most in where the core is downloaded
    /// from and how long statistics are kept, which no running core reads, so a change of those
    /// alone leaves the core alone.
    pub fn runs_alike(&self, other: &Self) -> bool {
        Self {
            download: other.download.clone(),
            stats: StatsSettings {
                keep: other.stats.keep,
                ..self.stats
            },
            ..self.clone()
        } == *other
    }
}

/// Where a core download goes when the user asks for one: GitHub, or a mirror of it, directly or
/// through a proxy. See `core_download`. A file with a value that is neither does not load.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct CoreDownloadSettings {
    /// Where GitHub downloads go instead: a prefix put before the full URL, or a template whose
    /// `{path}` stands for the part after `https://github.com/`. Unset for github.com.
    pub mirror: Option<DownloadMirror>,
    /// The proxy downloads go through, `http://`, `https://`, `socks5://` or `socks5h://` with a
    /// host and port. Unset for direct, then through the running core's mixed port.
    pub proxy: Option<DownloadProxy>,
}

/// Where the core comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum CoreSource {
    /// The app starts mihomo itself. `binary` overrides the lookup of the TUN wrapper,
    /// `CLASH_ZONE_MIHOMO`, a `mihomo` beside the app's executable, then `mihomo` on `PATH`.
    Managed {
        #[serde(default)]
        binary: Option<PathBuf>,
    },
    /// The app controls a mihomo someone else runs, such as a system service.
    Attach {
        endpoint: AttachEndpoint,
        #[serde(default)]
        delivery: ConfigDelivery,
    },
}

/// How a runtime config reaches an attached core.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum ConfigDelivery {
    /// Sent inline with the reload; the core forgets it when it restarts (e.g. nixpkgs'
    /// `services.mihomo`, whose config file the app cannot write).
    #[default]
    Payload,
    /// Written into a directory the core's `SAFE_PATHS` allows, then reloaded by path, so it
    /// survives a restart (clash-zone's own NixOS service mode).
    SharedDir { path: PathBuf },
}

impl Default for CoreSource {
    fn default() -> Self {
        Self::Managed { binary: None }
    }
}

/// The controller of an attached core.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum AttachEndpoint {
    Unix {
        path: PathBuf,
    },
    Http {
        url: String,
        #[serde(default)]
        secret: Option<String>,
    },
}

/// The `tun` section the app writes into the runtime config.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct TunSettings {
    pub enable: bool,
    pub stack: TunStack,
    pub auto_route: bool,
    pub auto_detect_interface: bool,
    pub dns_hijack: Vec<String>,
}

impl Default for TunSettings {
    fn default() -> Self {
        Self {
            enable: false,
            stack: TunStack::Mixed,
            auto_route: true,
            auto_detect_interface: true,
            dns_hijack: vec!["any:53".into()],
        }
    }
}

/// mihomo's TUN network stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TunStack {
    System,
    Gvisor,
    #[default]
    Mixed,
}

impl TunStack {
    /// The spelling mihomo expects in `tun.stack`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Gvisor => "gvisor",
            Self::Mixed => "mixed",
        }
    }
}

/// Optional TCP controller, for external dashboards. The app itself always uses the unix socket.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct ControllerSettings {
    pub tcp: Option<SocketAddr>,
    pub secret: Option<String>,
}

/// The desktop's proxy settings while the system proxy is on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct SystemProxySettings {
    pub enable: bool,
    /// Hosts and networks that bypass the proxy.
    pub bypass: Vec<String>,
}

impl Default for SystemProxySettings {
    fn default() -> Self {
        Self {
            enable: false,
            bypass: [
                "localhost",
                "127.0.0.0/8",
                "::1",
                "10.0.0.0/8",
                "172.16.0.0/12",
                "192.168.0.0/16",
            ]
            .map(String::from)
            .to_vec(),
        }
    }
}

/// Defaults for subscription downloads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct ProfileSettings {
    /// `User-Agent` sent when fetching subscriptions; providers pick the config format from it.
    pub user_agent: String,
    /// Update interval for new remote profiles that do not announce one, in minutes.
    pub default_update_minutes: u32,
}

impl Default for ProfileSettings {
    fn default() -> Self {
        Self {
            user_agent: "clash.meta".into(),
            default_update_minutes: 24 * 60,
        }
    }
}

/// The optional WebDAV backup target and how often the app backs up to it on its own.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct BackupSettings {
    pub webdav: Option<WebDavSettings>,
    pub schedule: BackupSchedule,
}

/// A WebDAV collection that holds backup archives, reached with HTTP basic authentication.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct WebDavSettings {
    /// The collection's URL, such as `https://dav.example.com/remote.php/dav/files/me/clash-zone/`.
    pub url: String,
    pub username: String,
    pub password: String,
}

impl std::fmt::Debug for WebDavSettings {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("WebDavSettings")
            .field("url", &self.url)
            .field("username", &self.username)
            .field("password", &"<redacted>")
            .finish()
    }
}

/// How often the app uploads a backup by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BackupSchedule {
    #[default]
    Off,
    Daily,
    Weekly,
}

/// Window and appearance preferences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct UiSettings {
    /// A locale such as `zh-CN`; the system locale when unset.
    pub language: Option<String>,
    pub theme: ThemeMode,
    /// The interface's colors while no accent is set.
    pub palette: Palette,
    /// Primary color as `#rrggbb`, which puts the interface on the slate grays whatever the
    /// palette; the palette's own when unset.
    pub accent: Option<String>,
    pub font_family: Option<String>,
    pub close_to_tray: bool,
    /// Home looks up the exit IP and its location through the proxy, from public services.
    pub show_exit_ip: bool,
    pub sidebar: SidebarLayout,
    /// How wide the unfolded sidebar is, in pixels, as its edge was last dragged.
    pub sidebar_width: u16,
    pub hotkeys: HotkeySettings,
    /// The connections table's columns as the user left them, in order; empty until they change
    /// something, which leaves the table's own layout.
    pub connection_columns: Vec<ColumnPreference>,
}

impl Default for UiSettings {
    fn default() -> Self {
        Self {
            language: None,
            theme: ThemeMode::System,
            palette: Palette::default(),
            accent: None,
            font_family: None,
            close_to_tray: true,
            show_exit_ip: true,
            sidebar: SidebarLayout::default(),
            sidebar_width: 188,
            hotkeys: HotkeySettings::default(),
            connection_columns: Vec::new(),
        }
    }
}

/// Global shortcuts as `Ctrl+Alt+P`-style accelerators. Unset ones are not registered, so a
/// fresh install never grabs keys or asks the desktop for permission.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct HotkeySettings {
    pub toggle_window: Option<String>,
    pub toggle_system_proxy: Option<String>,
}

/// How the user left one column of a table: which, how wide, shown or hidden.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct ColumnPreference {
    /// The column's own key, such as `host`; keys the table no longer has are dropped on load.
    pub key: String,
    pub width: u16,
    pub visible: bool,
}

/// How much of the window the sidebar takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SidebarLayout {
    /// Each page's icon and name, with the traffic graph at the foot.
    #[default]
    Expanded,
    /// The pages' icons alone, which leaves the pages more room.
    Collapsed,
}

/// The interface's colors: blue and gray, or the coral and sand the app first had.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Palette {
    #[default]
    Slate,
    Clay,
}

/// Light, dark, or following the desktop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

/// Why settings could not be read or written.
#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    #[error("settings file I/O failed: {0}")]
    Io(#[from] io::Error),
    #[error("settings file is not valid: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("settings could not be encoded: {0}")]
    Encode(#[from] toml::ser::Error),
}

impl Settings {
    /// Read `path`, or the defaults when it does not exist yet.
    pub fn load(path: &Path) -> Result<Self, SettingsError> {
        match std::fs::read_to_string(path) {
            Ok(text) => Ok(toml::from_str(&text)?),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.into()),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), SettingsError> {
        Ok(write_atomic(
            path,
            toml::to_string_pretty(self)?.as_bytes(),
        )?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_loads_defaults() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            Settings::load(&dir.path().join("settings.toml")).unwrap(),
            Settings::default()
        );
    }

    #[test]
    fn round_trips_through_toml() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.toml");
        let settings = Settings {
            core: CoreSettings {
                source: CoreSource::Attach {
                    endpoint: AttachEndpoint::Http {
                        url: "http://127.0.0.1:9090".into(),
                        secret: Some("s3cret".into()),
                    },
                    delivery: ConfigDelivery::SharedDir {
                        path: "/var/lib/clash-zone/config".into(),
                    },
                },
                mode: Mode::Global,
                tun: TunSettings {
                    enable: true,
                    stack: TunStack::System,
                    ..TunSettings::default()
                },
                stats: StatsSettings {
                    enable: false,
                    keep: crate::stats::Keep::Week,
                },
                download: CoreDownloadSettings {
                    mirror: Some(DownloadMirror::try_new("https://mirror.example/{path}").unwrap()),
                    proxy: Some(DownloadProxy::try_new("socks5h://127.0.0.1:1080").unwrap()),
                },
                ..CoreSettings::default()
            },
            ui: UiSettings {
                language: Some("zh-CN".into()),
                theme: ThemeMode::Dark,
                sidebar: SidebarLayout::Collapsed,
                connection_columns: vec![
                    ColumnPreference {
                        key: "age".into(),
                        width: 120,
                        visible: true,
                    },
                    ColumnPreference {
                        key: "host".into(),
                        width: 300,
                        visible: false,
                    },
                ],
                ..UiSettings::default()
            },
            ..Settings::default()
        };
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path).unwrap(), settings);
    }

    #[test]
    fn partial_file_fills_defaults() {
        let parsed: Settings = toml::from_str("[core]\nmixed-port = 7899\n").unwrap();
        assert_eq!(
            parsed,
            Settings {
                core: CoreSettings {
                    mixed_port: 7899,
                    ..CoreSettings::default()
                },
                ..Settings::default()
            }
        );
    }
}
