//! The connections table's rows: a snapshot turned into what the table shows, with each
//! connection's speed worked out from the snapshot before it, narrowed by the toolbar's filters.

use std::collections::HashMap;

use gpui_kit::SharedString;
use mihomo_client::{Connection, Connections};
use zone_core::Closed;

use super::time;

/// One connection as the table shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub id: String,
    pub host: SharedString,
    pub network: SharedString,
    pub kind: SharedString,
    /// From the outermost group to the node the connection leaves by.
    pub chains: SharedString,
    pub rule: SharedString,
    pub upload: u64,
    pub download: u64,
    /// Bytes moved since the snapshot before, which mihomo sends a second apart.
    pub upload_speed: u64,
    pub download_speed: u64,
    /// Seconds since the connection started.
    pub age: i64,
}

/// Which transport the toolbar keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Transport {
    #[default]
    Any,
    Tcp,
    Udp,
}

/// What the toolbar keeps: connections whose host, process, chain or rule contains `text`
/// (lowercase; case does not matter), on this transport.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Filter {
    pub text: String,
    pub transport: Transport,
}

/// The bytes each connection had moved, by id, at one snapshot: (upload, download).
pub type Totals = HashMap<String, (u64, u64)>;

pub fn totals(snapshot: &Connections) -> Totals {
    snapshot
        .connections
        .iter()
        .map(|connection| {
            (
                connection.id.clone(),
                (connection.upload, connection.download),
            )
        })
        .collect()
}

/// The rows of `snapshot` that pass `filter`. `before` is the previous snapshot's totals, `None`
/// for the first, whose connections have no known speed; a connection not in `before` began since,
/// so all it has moved is its speed. `now` is the time in seconds since the epoch.
pub fn build(
    snapshot: &Connections,
    before: Option<&Totals>,
    now: i64,
    filter: &Filter,
) -> Vec<Row> {
    snapshot
        .connections
        .iter()
        .filter(|connection| {
            let network = connection.metadata.network.as_str();
            match filter.transport {
                Transport::Any => true,
                Transport::Tcp => network.eq_ignore_ascii_case("tcp"),
                Transport::Udp => network.eq_ignore_ascii_case("udp"),
            }
        })
        .filter_map(|connection| {
            let metadata = &connection.metadata;
            let host = match metadata.host.is_empty() {
                false => metadata.host.clone(),
                true => match metadata.destination_ip.contains(':') {
                    true => format!(
                        "[{}]:{}",
                        metadata.destination_ip, metadata.destination_port
                    ),
                    false => format!("{}:{}", metadata.destination_ip, metadata.destination_port),
                },
            };
            let chains = connection
                .chains
                .iter()
                .rev()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(" → ");
            let rule = connection.rule_label();
            let wanted = [&host, &metadata.process, &chains, &rule]
                .into_iter()
                .any(|field| field.to_lowercase().contains(&filter.text));
            wanted.then(|| {
                let (upload_speed, download_speed) = match before {
                    None => (0, 0),
                    Some(before) => {
                        let (upload, download) =
                            before.get(&connection.id).copied().unwrap_or_default();
                        (
                            connection.upload.saturating_sub(upload),
                            connection.download.saturating_sub(download),
                        )
                    }
                };
                Row {
                    id: connection.id.clone(),
                    host: host.into(),
                    network: metadata.network.to_uppercase().into(),
                    kind: metadata.kind.clone().into(),
                    chains: chains.into(),
                    rule: rule.into(),
                    upload: connection.upload,
                    download: connection.download,
                    upload_speed,
                    download_speed,
                    age: time::epoch_seconds(&connection.start)
                        .map_or(0, |start| (now - start).max(0)),
                }
            })
        })
        .collect()
}

/// The rows of the closed connections that pass `filter`, with no speed. Their age is how long ago
/// they closed, so with no sort chosen the latest come first.
pub fn closed(closed: &[Closed], now: i64, filter: &Filter) -> Vec<Row> {
    let snapshot = Connections {
        download_total: 0,
        upload_total: 0,
        connections: closed
            .iter()
            .map(|closed| closed.connection.clone())
            .collect(),
        memory: 0,
    };
    build(&snapshot, None, now, filter)
        .into_iter()
        .map(|row| Row {
            age: closed
                .iter()
                .find(|closed| closed.connection.id == row.id)
                .map_or(row.age, |closed| (now - closed.closed_at).max(0)),
            ..row
        })
        .collect()
}

/// The connection with this id, for the detail sheet.
pub fn find<'a>(snapshot: &'a Connections, id: &str) -> Option<&'a Connection> {
    snapshot
        .connections
        .iter()
        .find(|connection| connection.id == id)
}

#[cfg(test)]
mod tests {
    use mihomo_client::Metadata;

    use super::*;

    /// A connection with the fields the table reads; the rest empty.
    fn connection(
        id: &str,
        host: &str,
        network: &str,
        chains: &[&str],
        bytes: (u64, u64),
    ) -> Connection {
        Connection {
            id: id.into(),
            metadata: Metadata {
                network: network.into(),
                kind: "HTTPS".into(),
                source_ip: "192.168.1.2".into(),
                source_port: "50000".into(),
                destination_ip: "93.184.216.34".into(),
                destination_port: "443".into(),
                host: host.into(),
                sniff_host: String::new(),
                remote_destination: String::new(),
                inbound_name: String::new(),
                dns_mode: String::new(),
                process: "firefox".into(),
                process_path: String::new(),
            },
            upload: bytes.0,
            download: bytes.1,
            start: "2026-12-03T10:00:00+00:00".into(),
            chains: chains.iter().map(|chain| (*chain).into()).collect(),
            rule: "DomainSuffix".into(),
            rule_payload: "example.com".into(),
        }
    }

    fn snapshot(connections: Vec<Connection>) -> Connections {
        Connections {
            download_total: 0,
            upload_total: 0,
            connections,
            memory: 0,
        }
    }

    // 2026-12-03T10:00:00Z, and 90 seconds later.
    const START: i64 = 1_796_292_000;

    #[test]
    fn rows_show_the_chain_outermost_first_and_speeds_from_the_snapshot_before() {
        let first = snapshot(vec![
            connection(
                "a",
                "example.com",
                "tcp",
                &["node", "Auto", "Proxy"],
                (100, 1000),
            ),
            connection("b", "", "udp", &["DIRECT"], (0, 0)),
        ]);
        let second = snapshot(vec![
            connection(
                "a",
                "example.com",
                "tcp",
                &["node", "Auto", "Proxy"],
                (150, 4000),
            ),
            connection("b", "", "udp", &["DIRECT"], (0, 0)),
            connection("c", "", "tcp", &["DIRECT"], (7, 9)),
        ]);
        let totals = totals(&first);
        let rows = |before: Option<&Totals>, snapshot: &Connections| {
            build(snapshot, before, START + 90, &Filter::default())
        };
        let shown = |rows: Vec<Row>| {
            rows.into_iter()
                .map(|row| {
                    (
                        row.id,
                        row.host.to_string(),
                        row.chains.to_string(),
                        (row.upload_speed, row.download_speed),
                        row.age,
                    )
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            (
                shown(rows(None, &first)),
                shown(rows(Some(&totals), &second))
            ),
            (
                vec![
                    (
                        "a".into(),
                        "example.com".into(),
                        "Proxy → Auto → node".into(),
                        (0, 0),
                        90
                    ),
                    (
                        "b".into(),
                        "93.184.216.34:443".into(),
                        "DIRECT".into(),
                        (0, 0),
                        90
                    ),
                ],
                vec![
                    (
                        "a".into(),
                        "example.com".into(),
                        "Proxy → Auto → node".into(),
                        (50, 3000),
                        90
                    ),
                    (
                        "b".into(),
                        "93.184.216.34:443".into(),
                        "DIRECT".into(),
                        (0, 0),
                        90
                    ),
                    (
                        "c".into(),
                        "93.184.216.34:443".into(),
                        "DIRECT".into(),
                        (7, 9),
                        90
                    ),
                ],
            )
        );
    }

    #[test]
    fn filters_narrow_by_text_in_host_process_chain_or_rule_and_by_transport() {
        let snapshot = snapshot(vec![
            connection("a", "example.com", "tcp", &["node-hk", "Proxy"], (0, 0)),
            connection("b", "other.org", "udp", &["DIRECT"], (0, 0)),
        ]);
        let ids = |text: &str, transport: Transport| {
            build(
                &snapshot,
                None,
                START,
                &Filter {
                    text: text.into(),
                    transport,
                },
            )
            .into_iter()
            .map(|row| row.id)
            .collect::<Vec<_>>()
        };
        assert_eq!(
            [
                ids("", Transport::Any),
                ids("other", Transport::Any),
                ids("firefox", Transport::Any),
                ids("node-hk", Transport::Any),
                ids("domainsuffix(example", Transport::Any),
                ids("", Transport::Udp),
                ids("", Transport::Tcp),
                ids("nothing", Transport::Any),
            ],
            [
                vec!["a".to_owned(), "b".to_owned()],
                vec!["b".to_owned()],
                vec!["a".to_owned(), "b".to_owned()],
                vec!["a".to_owned()],
                vec!["a".to_owned(), "b".to_owned()],
                vec!["b".to_owned()],
                vec!["a".to_owned()],
                vec![],
            ]
        );
    }
}
