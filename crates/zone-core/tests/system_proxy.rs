//! The session and the desktop's system proxy. The desktop is GNOME's backend on a throwaway
//! gsettings keyfile (`GSETTINGS_BACKEND=keyfile` under a temp `XDG_CONFIG_HOME`), never the
//! user's own settings; `gsettings` and the proxy schema come from the devshell.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used)]

use std::path::Path;

use zone_core::{
    AppPaths, DesktopProxy, GnomeProxy, ManualProxy, ProcessRunner, Session, SessionError,
    Settings, SystemProxy, enable_system_proxy,
};

/// GNOME's proxy backend on a keyfile under `config_home`.
fn keyfile_desktop(config_home: &Path) -> DesktopProxy {
    DesktopProxy::Gnome(GnomeProxy::new(ProcessRunner::with_env([
        ("GSETTINGS_BACKEND", "keyfile".to_owned()),
        ("XDG_CONFIG_HOME", config_home.display().to_string()),
    ])))
}

#[tokio::test]
async fn a_proxy_a_crash_left_on_is_restored_when_the_settings_or_profiles_do_not_load() {
    let untouched = tempfile::tempdir().unwrap();
    let users_own = keyfile_desktop(untouched.path()).snapshot().await.unwrap();
    // Both files broken, then only the profiles, so each load in turn is the one that fails.
    let breakages: [fn(&AppPaths); 2] = [
        |paths| {
            std::fs::write(paths.settings_file(), "core = = broken\n").unwrap();
            std::fs::write(paths.profiles_index(), "[[profiles\n").unwrap();
        },
        |paths| {
            Settings::default().save(&paths.settings_file()).unwrap();
            std::fs::write(paths.profiles_index(), "[[profiles\n").unwrap();
        },
    ];
    let mut outcomes = Vec::new();
    for breakage in breakages {
        let (config_home, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (desktop, paths) = (
            keyfile_desktop(config_home.path()),
            AppPaths::at(home.path()),
        );
        // The run that crashed had turned the proxy on.
        let proxy = ManualProxy {
            port: 7890,
            bypass: vec![],
        };
        enable_system_proxy(&paths, &desktop, &proxy).await.unwrap();
        breakage(&paths);
        let failed = match Session::start_with_desktop(paths.clone(), desktop.clone()).await {
            Ok(session) => {
                session.shutdown().await;
                "nothing"
            }
            Err(SessionError::Settings(_)) => "settings",
            Err(SessionError::Profile(_)) => "profiles",
            Err(other) => panic!("start failed on something else: {other}"),
        };
        outcomes.push((
            failed,
            desktop.snapshot().await.unwrap(),
            paths.sysproxy_restore_file().exists(),
        ));
    }
    assert_eq!(
        outcomes,
        ["settings", "profiles"].map(|failed| (failed, users_own.clone(), false))
    );
}
