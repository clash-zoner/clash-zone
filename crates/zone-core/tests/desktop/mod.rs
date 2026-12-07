//! A throwaway GNOME desktop for the tests that check where the system proxy points: a gsettings
//! keyfile under a temp `XDG_CONFIG_HOME`, never the user's own settings.

use std::path::Path;

use zone_core::{
    AppPaths, DesktopIntegration, DesktopProxy, DesktopSnapshot, GnomeProxy, GnomeSetting,
    GnomeSnapshot, ProcessRunner, ProxyOwner, Settings, SystemProxySettings,
};

/// GNOME's proxy backend on a keyfile under `config_home`.
pub fn keyfile_desktop(config_home: &Path) -> DesktopProxy {
    DesktopProxy::Gnome(GnomeProxy::new(ProcessRunner::with_env([
        ("GSETTINGS_BACKEND", "keyfile".to_owned()),
        ("XDG_CONFIG_HOME", config_home.display().to_string()),
    ])))
}

/// A session on `desktop`, under `config_home` like its keyfile: the homes that change it share an
/// owner file there, never the user's own.
pub fn on_desktop(desktop: &DesktopProxy, config_home: &Path) -> DesktopIntegration {
    DesktopIntegration::Backend {
        proxy: desktop.clone(),
        owner: ProxyOwner::at(config_home.join("desktop-proxy.owner")),
    }
}

/// Turn the system proxy on in `paths`' settings, bypassing `localhost` only.
pub fn proxy_on(paths: &AppPaths) {
    let settings = Settings::load(&paths.settings_file()).unwrap();
    Settings {
        system_proxy: SystemProxySettings {
            enable: true,
            bypass: vec!["localhost".to_owned()],
        },
        ..settings
    }
    .save(&paths.settings_file())
    .unwrap();
}

/// What the desktop holds while the proxy points at `host` and `port`, as [`proxy_on`] sets it
/// up.
pub fn pointed_at(host: &str, port: u16) -> DesktopSnapshot {
    let setting = |schema: &str, key: &str, value: String| GnomeSetting {
        schema: format!("org.gnome.system.proxy{schema}"),
        key: key.to_owned(),
        value,
    };
    DesktopSnapshot::Gnome(GnomeSnapshot {
        settings: [".http", ".https", ".socks"]
            .into_iter()
            .flat_map(|schema| {
                [
                    setting(schema, "host", format!("'{host}'")),
                    setting(schema, "port", port.to_string()),
                ]
            })
            .chain([
                setting("", "ignore-hosts", "['localhost']".to_owned()),
                setting("", "mode", "'manual'".to_owned()),
            ])
            .collect(),
    })
}
