//! KDE Plasma's system proxy, driven through `kreadconfig6` and `kwriteconfig6`.
//!
//! KIO reads the proxy from the group `Proxy Settings` of `~/.config/kioslaverc`:
//!
//! - `ProxyType`: `0` none, `1` manual, `2` PAC script, `3` auto-detect, `4` environment variables.
//! - `httpProxy`, `httpsProxy`, `socksProxy`: `scheme://host port`, with a space before the port,
//!   which is the form KDE's own settings module writes (KIO also accepts `host:port`). KIO reads
//!   it as a URL, so an IPv6 host is written in brackets (`http://[fd00::1] 7890`).
//! - `NoProxyFor`: the bypass list, comma-separated.
//! - `ReversedException`: `true` turns `NoProxyFor` into the only hosts that use the proxy.
//!
//! Running applications only reread the file when told to, so after every change the backend emits
//! the `reparseSlaveConfiguration` signal KDE's settings module sends, on the session bus at
//! `/KIO/Scheduler` (interface `org.kde.KIO.Scheduler`). A failed notification is logged, not an
//! error: the settings are saved and applications pick them up when they next start.
//!
//! These formats are written from KDE's documented behaviour and checked against fakes only;
//! neither KDE tool is available in the development shell.

use serde::{Deserialize, Serialize};

use super::{Command, CommandRunner, ManualProxy, SnapshotSaved, SysProxyError, SystemProxy};

/// Every key the backend owns, in the order a snapshot is read and written back: `ProxyType` is
/// last so the proxy only switches on once everything it needs is in place.
const KEYS: [&str; 6] = [
    "httpProxy",
    "httpsProxy",
    "socksProxy",
    "NoProxyFor",
    "ReversedException",
    "ProxyType",
];

/// One `Proxy Settings` key; `None` when it was unset or empty, which restore deletes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KdeEntry {
    pub key: String,
    pub value: Option<String>,
}

/// KDE's proxy settings as they were before the app changed them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KdeSnapshot {
    pub entries: Vec<KdeEntry>,
}

/// The KDE backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KdeProxy<R> {
    runner: R,
}

/// The `kreadconfig6` or `kwriteconfig6` invocation for one key, followed by `tail`.
fn config(tool: &str, key: &str, tail: &[&str]) -> Command {
    Command::new(
        tool,
        [
            "--file",
            "kioslaverc",
            "--group",
            "Proxy Settings",
            "--key",
            key,
        ]
        .into_iter()
        .chain(tail.iter().copied()),
    )
}

impl<R: CommandRunner> KdeProxy<R> {
    pub fn new(runner: R) -> Self {
        Self { runner }
    }

    /// Tells running KIO applications to reread `kioslaverc`.
    async fn notify(&self) {
        let signal = Command::new(
            "dbus-send",
            [
                "--type=signal",
                "/KIO/Scheduler",
                "org.kde.KIO.Scheduler.reparseSlaveConfiguration",
                "string:",
            ],
        );
        match self.runner.run(&signal).await {
            Ok(_) => {}
            Err(error) => {
                tracing::warn!(%error, "cannot tell running applications about the proxy change")
            }
        }
    }
}

impl<R: CommandRunner> SystemProxy for KdeProxy<R> {
    type Snapshot = KdeSnapshot;

    #[tracing::instrument(skip_all)]
    async fn snapshot(&self) -> Result<KdeSnapshot, SysProxyError> {
        let mut entries = Vec::with_capacity(KEYS.len());
        for key in KEYS {
            let output = self.runner.run(&config("kreadconfig6", key, &[])).await?;
            entries.push(KdeEntry {
                key: key.to_owned(),
                value: Some(output.trim().to_owned()).filter(|value| !value.is_empty()),
            });
        }
        Ok(KdeSnapshot { entries })
    }

    /// `apply` writes the same keys the snapshot reads, so a saved snapshot covers it already.
    async fn widen(&self, saved: &KdeSnapshot) -> Result<KdeSnapshot, SysProxyError> {
        Ok(saved.clone())
    }

    /// Writes the fixed keys every snapshot reads, so whichever snapshot `saved` carries holds
    /// them and it is not consulted.
    #[tracing::instrument(skip_all)]
    async fn apply(
        &self,
        proxy: &ManualProxy,
        _saved: SnapshotSaved<'_, KdeSnapshot>,
    ) -> Result<(), SysProxyError> {
        // KIO reads `host port` as a URL, whose host an IPv6 address has to bracket.
        let (host, port) = (proxy.address.url_host(), proxy.address.port());
        let writes = [
            ("httpProxy", format!("http://{host} {port}")),
            ("httpsProxy", format!("http://{host} {port}")),
            ("socksProxy", format!("socks://{host} {port}")),
            ("NoProxyFor", proxy.bypass.join(",")),
            ("ReversedException", "false".to_owned()),
            ("ProxyType", "1".to_owned()),
        ];
        for (key, value) in &writes {
            self.runner
                .run(&config("kwriteconfig6", key, &[value.as_str()]))
                .await?;
        }
        self.notify().await;
        Ok(())
    }

    #[tracing::instrument(skip_all)]
    async fn restore(&self, snapshot: &KdeSnapshot) -> Result<(), SysProxyError> {
        for KdeEntry { key, value } in &snapshot.entries {
            let command = match value {
                Some(value) => config("kwriteconfig6", key, &[value.as_str()]),
                None => config("kwriteconfig6", key, &["--delete"]),
            };
            self.runner.run(&command).await?;
        }
        self.notify().await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::{disable_system_proxy, enable_system_proxy, runner::fake::FakeRunner};
    use crate::{ProxyAddress, paths::AppPaths};

    use super::*;

    fn read(key: &str) -> Command {
        config("kreadconfig6", key, &[])
    }

    fn write(key: &str, value: &str) -> Command {
        config("kwriteconfig6", key, &[value])
    }

    fn delete(key: &str) -> Command {
        config("kwriteconfig6", key, &["--delete"])
    }

    fn notify() -> Command {
        Command::new(
            "dbus-send",
            [
                "--type=signal",
                "/KIO/Scheduler",
                "org.kde.KIO.Scheduler.reparseSlaveConfiguration",
                "string:",
            ],
        )
    }

    #[tokio::test]
    async fn enable_snapshots_then_writes_proxy_type_last_and_disable_restores_or_deletes() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::at(dir.path());
        let runner = FakeRunner::new([
            (read("httpProxy"), "http://old.example 3128\n"),
            (read("NoProxyFor"), "localhost,.corp\n"),
            (read("ProxyType"), "2\n"),
        ]);
        let backend = KdeProxy::new(runner.clone());
        let proxy = ManualProxy {
            address: ProxyAddress::loopback(7890),
            bypass: vec!["localhost".to_owned(), "10.0.0.0/8".to_owned()],
        };

        enable_system_proxy(&paths, &backend, &proxy).await.unwrap();
        let enabling = runner.take_calls();
        disable_system_proxy(&paths, &backend).await.unwrap();
        let disabling = runner.take_calls();

        assert_eq!(
            (enabling, disabling),
            (
                vec![
                    read("httpProxy"),
                    read("httpsProxy"),
                    read("socksProxy"),
                    read("NoProxyFor"),
                    read("ReversedException"),
                    read("ProxyType"),
                    write("httpProxy", "http://127.0.0.1 7890"),
                    write("httpsProxy", "http://127.0.0.1 7890"),
                    write("socksProxy", "socks://127.0.0.1 7890"),
                    write("NoProxyFor", "localhost,10.0.0.0/8"),
                    write("ReversedException", "false"),
                    write("ProxyType", "1"),
                    notify(),
                ],
                vec![
                    write("httpProxy", "http://old.example 3128"),
                    delete("httpsProxy"),
                    delete("socksProxy"),
                    write("NoProxyFor", "localhost,.corp"),
                    delete("ReversedException"),
                    write("ProxyType", "2"),
                    notify(),
                ],
            )
        );
    }

    /// KIO reads `host port` as a URL, whose host an IPv6 address has to bracket.
    #[tokio::test]
    async fn an_ipv6_host_is_written_in_brackets() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::at(dir.path());
        let runner = FakeRunner::new([]);
        let backend = KdeProxy::new(runner.clone());
        let proxy = ManualProxy {
            address: ProxyAddress::new("fd00::1", 7890),
            bypass: vec!["localhost".to_owned()],
        };

        enable_system_proxy(&paths, &backend, &proxy).await.unwrap();

        assert_eq!(
            runner.take_calls(),
            vec![
                read("httpProxy"),
                read("httpsProxy"),
                read("socksProxy"),
                read("NoProxyFor"),
                read("ReversedException"),
                read("ProxyType"),
                write("httpProxy", "http://[fd00::1] 7890"),
                write("httpsProxy", "http://[fd00::1] 7890"),
                write("socksProxy", "socks://[fd00::1] 7890"),
                write("NoProxyFor", "localhost"),
                write("ReversedException", "false"),
                write("ProxyType", "1"),
                notify(),
            ]
        );
    }
}
