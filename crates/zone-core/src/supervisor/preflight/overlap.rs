//! Listeners of one config that cannot both bind. mihomo logs the one it opens second as failed
//! and runs on without it, so the clash is named before the config starts or reloads. Binding
//! each port on its own cannot find it: every socket is let go again before the next is tried.

use std::net::SocketAddr;

use crate::runtime::{Listener, Transport};

/// Whether sockets bound on `first` and `second` take the same connections: the same port, and
/// either the same address or one of them every interface, which covers any address of its port.
/// Whether a binding on `holder` takes in all of one on `listener`: the same port, on the same
/// address or with `holder` on every interface.
pub(super) fn covers(holder: SocketAddr, listener: SocketAddr) -> bool {
    holder.port() == listener.port()
        && (holder.ip() == listener.ip() || holder.ip().is_unspecified())
}

pub(super) fn overlap(first: SocketAddr, second: SocketAddr) -> bool {
    first.port() == second.port()
        && (first.ip() == second.ip()
            || first.ip().is_unspecified()
            || second.ip().is_unspecified())
}

/// `Err` names the first two of `listeners` that overlap on a transport both bind. TCP and UDP
/// on one port do not clash.
pub(super) fn conflict(listeners: &[Listener]) -> Result<(), String> {
    listeners.iter().enumerate().try_for_each(|(index, first)| {
        listeners[index + 1..].iter().try_for_each(|second| {
            let shared = first
                .transports
                .iter()
                .find(|transport| second.transports.contains(transport));
            match (overlap(first.address, second.address), shared) {
                (true, Some(transport)) => {
                    let protocol = match transport {
                        Transport::Tcp => "",
                        Transport::Udp => "UDP ",
                    };
                    Err(format!(
                        "{} ({}) and {} ({}) both listen on {protocol}port {}",
                        first.key,
                        first.address.ip(),
                        second.key,
                        second.address.ip(),
                        first.address.port()
                    ))
                }
                (true, None) | (false, _) => Ok(()),
            }
        })
    })
}

#[cfg(test)]
mod tests {
    use super::conflict;
    use crate::runtime::{Listener, ListenerKey, Transport};

    const TCP: &[Transport] = &[Transport::Tcp];
    const UDP: &[Transport] = &[Transport::Udp];
    const BOTH: &[Transport] = &[Transport::Tcp, Transport::Udp];

    fn pair(
        (first, first_transports): (&str, &'static [Transport]),
        (second, second_transports): (&str, &'static [Transport]),
    ) -> Result<(), String> {
        conflict(&[
            Listener {
                key: ListenerKey::MixedPort,
                address: first.parse().unwrap(),
                transports: first_transports,
            },
            Listener {
                key: ListenerKey::Listener("clash-zone-unlock".into()),
                address: second.parse().unwrap(),
                transports: second_transports,
            },
        ])
    }

    #[test]
    fn listeners_overlap_on_a_port_a_transport_and_an_address() {
        let clash = |protocol: &str, first: &str, second: &str| {
            Err(format!(
                "mixed-port ({first}) and listener clash-zone-unlock ({second}) both listen on \
                 {protocol}port 7890"
            ))
        };
        assert_eq!(
            [
                // The same port on the same transport, as the unlock port set to the mixed port.
                pair(("127.0.0.1:7890", BOTH), ("127.0.0.1:7890", BOTH)),
                // TCP and UDP of one port are two sockets.
                pair(("127.0.0.1:7890", TCP), ("127.0.0.1:7890", UDP)),
                pair(("127.0.0.1:7890", UDP), ("127.0.0.1:7890", BOTH)),
                // Every interface covers each address, of either family.
                pair(("0.0.0.0:7890", TCP), ("127.0.0.1:7890", BOTH)),
                pair(("127.0.0.1:7890", BOTH), ("[::]:7890", TCP)),
                pair(("[::1]:7890", BOTH), ("0.0.0.0:7890", UDP)),
                // Two specific addresses are two sockets, and so are two ports.
                pair(("127.0.0.1:7890", BOTH), ("127.0.0.2:7890", BOTH)),
                pair(("127.0.0.2:7890", BOTH), ("[::1]:7890", BOTH)),
                pair(("0.0.0.0:7890", BOTH), ("0.0.0.0:7891", BOTH)),
            ],
            [
                clash("", "127.0.0.1", "127.0.0.1"),
                Ok(()),
                clash("UDP ", "127.0.0.1", "127.0.0.1"),
                clash("", "0.0.0.0", "127.0.0.1"),
                clash("", "127.0.0.1", "::"),
                clash("UDP ", "::1", "0.0.0.0"),
                Ok(()),
                Ok(()),
                Ok(()),
            ]
        );
    }
}
