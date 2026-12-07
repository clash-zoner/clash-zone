//! GNOME's system proxy, driven through `gsettings`.
//!
//! The settings live in the schema `org.gnome.system.proxy`: `mode` (`'none'`, `'manual'` or
//! `'auto'`), `ignore-hosts`, and one child schema each for `http`, `https` and `socks` holding
//! `host` and `port`. GVariant text is what `gsettings get` prints and `gsettings set` reads, so a
//! snapshot keeps each value as that text and writes it back unchanged; nothing here parses it.
//!
//! Restoring writes every key explicitly, so a key the user never touched ends up holding its
//! default value instead of being unset.

use serde::{Deserialize, Serialize};

use super::{Command, CommandRunner, ManualProxy, SnapshotSaved, SysProxyError, SystemProxy};

const PROXY: &str = "org.gnome.system.proxy";
const HTTP: &str = "org.gnome.system.proxy.http";
const HTTPS: &str = "org.gnome.system.proxy.https";
const SOCKS: &str = "org.gnome.system.proxy.socks";

/// Every key the backend owns, in the order a snapshot is read and written back: `mode` is last so
/// the proxy only switches on once everything it needs is in place.
const KEYS: [(&str, &str); 8] = [
    (HTTP, "host"),
    (HTTP, "port"),
    (HTTPS, "host"),
    (HTTPS, "port"),
    (SOCKS, "host"),
    (SOCKS, "port"),
    (PROXY, "ignore-hosts"),
    (PROXY, "mode"),
];

/// One `gsettings` key and its value as GVariant text, such as `'manual'` or `['localhost']`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GnomeSetting {
    pub schema: String,
    pub key: String,
    pub value: String,
}

/// GNOME's proxy settings as they were before the app changed them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GnomeSnapshot {
    pub settings: Vec<GnomeSetting>,
}

/// The GNOME backend; also serves desktops that read the same schema.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GnomeProxy<R> {
    runner: R,
}

impl<R: CommandRunner> GnomeProxy<R> {
    pub fn new(runner: R) -> Self {
        Self { runner }
    }

    async fn set(&self, schema: &str, key: &str, value: &str) -> Result<(), SysProxyError> {
        self.runner
            .run(&Command::new("gsettings", ["set", schema, key, value]))
            .await
            .map(drop)
    }
}

/// `value` as a GVariant string literal.
fn quote(value: &str) -> String {
    let escaped: String = value
        .chars()
        .map(|c| match c {
            '\\' => "\\\\".to_owned(),
            '\'' => "\\'".to_owned(),
            '\n' => "\\n".to_owned(),
            '\t' => "\\t".to_owned(),
            '\r' => "\\r".to_owned(),
            control if control.is_control() => format!("\\u{:04x}", u32::from(control)),
            plain => plain.to_string(),
        })
        .collect();
    format!("'{escaped}'")
}

impl<R: CommandRunner> SystemProxy for GnomeProxy<R> {
    type Snapshot = GnomeSnapshot;

    #[tracing::instrument(skip_all)]
    async fn snapshot(&self) -> Result<GnomeSnapshot, SysProxyError> {
        let mut settings = Vec::with_capacity(KEYS.len());
        for (schema, key) in KEYS {
            let value = self
                .runner
                .run(&Command::new("gsettings", ["get", schema, key]))
                .await?;
            settings.push(GnomeSetting {
                schema: schema.to_owned(),
                key: key.to_owned(),
                value: value.trim().to_owned(),
            });
        }
        Ok(GnomeSnapshot { settings })
    }

    /// `apply` writes the same keys the snapshot reads, so a saved snapshot covers it already.
    async fn widen(&self, saved: &GnomeSnapshot) -> Result<GnomeSnapshot, SysProxyError> {
        Ok(saved.clone())
    }

    /// Writes the fixed keys every snapshot reads, so whichever snapshot `saved` carries holds
    /// them and it is not consulted.
    #[tracing::instrument(skip_all)]
    async fn apply(
        &self,
        proxy: &ManualProxy,
        _saved: SnapshotSaved<'_, GnomeSnapshot>,
    ) -> Result<(), SysProxyError> {
        let host = quote(proxy.address.host());
        let port = proxy.address.port().to_string();
        let bypass = format!(
            "[{}]",
            proxy
                .bypass
                .iter()
                .map(|entry| quote(entry))
                .collect::<Vec<_>>()
                .join(", ")
        );
        let manual = quote("manual");
        let writes = [
            (HTTP, "host", &host),
            (HTTP, "port", &port),
            (HTTPS, "host", &host),
            (HTTPS, "port", &port),
            (SOCKS, "host", &host),
            (SOCKS, "port", &port),
            (PROXY, "ignore-hosts", &bypass),
            (PROXY, "mode", &manual),
        ];
        for (schema, key, value) in writes {
            self.set(schema, key, value).await?;
        }
        Ok(())
    }

    #[tracing::instrument(skip_all)]
    async fn restore(&self, snapshot: &GnomeSnapshot) -> Result<(), SysProxyError> {
        for GnomeSetting { schema, key, value } in &snapshot.settings {
            self.set(schema, key, value).await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::{disable_system_proxy, enable_system_proxy, runner::fake::FakeRunner};
    use crate::{ProxyAddress, paths::AppPaths};

    use super::*;

    fn get(schema: &str, key: &str) -> Command {
        Command::new("gsettings", ["get", schema, key])
    }

    fn set(schema: &str, key: &str, value: &str) -> Command {
        Command::new("gsettings", ["set", schema, key, value])
    }

    fn manual() -> ManualProxy {
        ManualProxy {
            address: ProxyAddress::loopback(7890),
            bypass: vec!["localhost".to_owned(), "it's".to_owned()],
        }
    }

    #[test]
    fn quotes_gvariant_strings() {
        assert_eq!(quote("it's a\\b\n"), r"'it\'s a\\b\n'");
    }

    #[tokio::test]
    async fn enable_snapshots_then_writes_mode_last_and_disable_writes_the_snapshot_back() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::at(dir.path());
        let runner = FakeRunner::new([
            (get(HTTP, "host"), "''\n"),
            (get(HTTP, "port"), "8080\n"),
            (get(HTTPS, "host"), "'old.example'\n"),
            (get(HTTPS, "port"), "3128\n"),
            (get(SOCKS, "host"), "''\n"),
            (get(SOCKS, "port"), "0\n"),
            (get(PROXY, "ignore-hosts"), "@as []\n"),
            (get(PROXY, "mode"), "'none'\n"),
        ]);
        let backend = GnomeProxy::new(runner.clone());

        enable_system_proxy(&paths, &backend, &manual())
            .await
            .unwrap();
        let enabling = runner.take_calls();
        disable_system_proxy(&paths, &backend).await.unwrap();
        let disabling = runner.take_calls();

        assert_eq!(
            (enabling, disabling),
            (
                vec![
                    get(HTTP, "host"),
                    get(HTTP, "port"),
                    get(HTTPS, "host"),
                    get(HTTPS, "port"),
                    get(SOCKS, "host"),
                    get(SOCKS, "port"),
                    get(PROXY, "ignore-hosts"),
                    get(PROXY, "mode"),
                    set(HTTP, "host", "'127.0.0.1'"),
                    set(HTTP, "port", "7890"),
                    set(HTTPS, "host", "'127.0.0.1'"),
                    set(HTTPS, "port", "7890"),
                    set(SOCKS, "host", "'127.0.0.1'"),
                    set(SOCKS, "port", "7890"),
                    set(PROXY, "ignore-hosts", r"['localhost', 'it\'s']"),
                    set(PROXY, "mode", "'manual'"),
                ],
                vec![
                    set(HTTP, "host", "''"),
                    set(HTTP, "port", "8080"),
                    set(HTTPS, "host", "'old.example'"),
                    set(HTTPS, "port", "3128"),
                    set(SOCKS, "host", "''"),
                    set(SOCKS, "port", "0"),
                    set(PROXY, "ignore-hosts", "@as []"),
                    set(PROXY, "mode", "'none'"),
                ],
            )
        );
    }

    /// `gsettings` against a throwaway keyfile backend under `config_home`, never the user's
    /// dconf database. The schema directory comes from the environment (the flake's
    /// `GSETTINGS_SCHEMA_DIR`).
    #[cfg(target_os = "linux")]
    fn isolated_gsettings(config_home: &std::path::Path) -> super::super::ProcessRunner {
        super::super::ProcessRunner::with_env([
            ("GSETTINGS_BACKEND", "keyfile".to_owned()),
            ("XDG_CONFIG_HOME", config_home.display().to_string()),
        ])
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn real_gsettings_round_trips_on_an_isolated_keyfile_backend() {
        let config_home = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let paths = AppPaths::at(state.path());
        let runner = isolated_gsettings(config_home.path());
        let schemas = runner
            .run(&Command::new("gsettings", ["list-schemas"]))
            .await
            .expect("gsettings must be on PATH: run the tests inside `nix develop`");
        assert!(
            schemas.lines().any(|schema| schema == PROXY),
            "schema {PROXY} not found: run the tests inside `nix develop`, which sets GSETTINGS_SCHEMA_DIR"
        );
        let backend = GnomeProxy::new(runner);
        let original = backend.snapshot().await.unwrap();

        enable_system_proxy(&paths, &backend, &manual())
            .await
            .unwrap();
        let applied = backend.snapshot().await.unwrap();
        let keyfile =
            std::fs::read_to_string(config_home.path().join("glib-2.0/settings/keyfile")).unwrap();
        disable_system_proxy(&paths, &backend).await.unwrap();
        let restored = backend.snapshot().await.unwrap();

        let setting = |schema: &str, key: &str, value: &str| GnomeSetting {
            schema: schema.to_owned(),
            key: key.to_owned(),
            value: value.to_owned(),
        };
        assert_eq!(
            (applied, keyfile.contains("mode='manual'"), restored),
            (
                GnomeSnapshot {
                    settings: vec![
                        setting(HTTP, "host", "'127.0.0.1'"),
                        setting(HTTP, "port", "7890"),
                        setting(HTTPS, "host", "'127.0.0.1'"),
                        setting(HTTPS, "port", "7890"),
                        setting(SOCKS, "host", "'127.0.0.1'"),
                        setting(SOCKS, "port", "7890"),
                        setting(PROXY, "ignore-hosts", r#"['localhost', "it's"]"#),
                        setting(PROXY, "mode", "'manual'"),
                    ]
                },
                true,
                original,
            )
        );
    }

    /// The `host` keys are machine names, so an IPv6 address goes in as it is, without brackets.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn an_ipv6_host_is_stored_without_brackets_on_a_keyfile() {
        let config_home = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let paths = AppPaths::at(state.path());
        let backend = GnomeProxy::new(isolated_gsettings(config_home.path()));
        let proxy = ManualProxy {
            address: ProxyAddress::new("fd00::1", 7890),
            bypass: vec![],
        };

        enable_system_proxy(&paths, &backend, &proxy).await.unwrap();
        let applied = backend.snapshot().await.unwrap();

        let setting = |schema: &str, key: &str, value: &str| GnomeSetting {
            schema: schema.to_owned(),
            key: key.to_owned(),
            value: value.to_owned(),
        };
        assert_eq!(
            applied,
            GnomeSnapshot {
                settings: vec![
                    setting(HTTP, "host", "'fd00::1'"),
                    setting(HTTP, "port", "7890"),
                    setting(HTTPS, "host", "'fd00::1'"),
                    setting(HTTPS, "port", "7890"),
                    setting(SOCKS, "host", "'fd00::1'"),
                    setting(SOCKS, "port", "7890"),
                    setting(PROXY, "ignore-hosts", "@as []"),
                    setting(PROXY, "mode", "'manual'"),
                ]
            }
        );
    }
}
