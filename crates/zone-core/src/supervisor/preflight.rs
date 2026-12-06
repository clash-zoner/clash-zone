//! Binding every port the core is about to listen on, so that a taken one is named before the core
//! starts or reloads. mihomo itself only logs a listener it could not open and runs on without
//! it; a mixed port whose UDP half is taken stays closed altogether, and the start then fails much
//! later for a reason that does not name the port.

use std::{
    io::{self, ErrorKind},
    net::{Ipv6Addr, SocketAddr, TcpListener, UdpSocket},
};

use crate::runtime::{Listener, Transport};

mod overlap;

/// Find two of `listeners` that clash with each other, then bind each on each of its transports
/// and let go again; `Err` names the first clash or the first port that is taken.
///
/// `held` are the listeners of the config a running core has loaded, empty before a start. A
/// reload closes and opens those ports itself, so a port and transport one of them holds on an
/// overlapping address is not bound here, where it would only find the core. Where the new
/// binding takes in more addresses than the held one, as every interface does `127.0.0.1`, the
/// rest cannot be checked before the reload, and [`widened_open`] checks it after. The clash between two listeners of the new
/// config is looked for first, held or not: no bind finds it, and the core only logs it.
pub(crate) fn check(listeners: &[Listener], held: &[Listener]) -> Result<(), String> {
    overlap::conflict(listeners)?;
    listeners.iter().try_for_each(|listener| {
        // mihomo binds every interface as `[::]`, which also needs the port free on IPv6: one
        // taken only there, as on `[::1]`, is free on `0.0.0.0`. A host without IPv6 cannot bind
        // `[::]` at all, and mihomo falls back to `0.0.0.0` there, so only a taken port counts.
        let every_ipv6 = match listener.address {
            SocketAddr::V4(address) if address.ip().is_unspecified() => Some(SocketAddr::new(
                Ipv6Addr::UNSPECIFIED.into(),
                address.port(),
            )),
            SocketAddr::V4(_) | SocketAddr::V6(_) => None,
        };
        // Only a binding the running core holds is skipped: the same port and transport on an
        // overlapping address. The same port on a disjoint address is a new binding.
        let free = |transport: &&Transport| {
            !held.iter().any(|holder| {
                overlap::overlap(holder.address, listener.address)
                    && holder.transports.contains(transport)
            })
        };
        listener
            .transports
            .iter()
            .filter(free)
            .try_for_each(|transport| {
                let bind = |address: SocketAddr| match transport {
                    Transport::Tcp => TcpListener::bind(address).map(drop),
                    Transport::Udp => UdpSocket::bind(address).map(drop),
                };
                let taken = |address: SocketAddr, error: io::Error| {
                    let protocol = match transport {
                        Transport::Tcp => "",
                        Transport::Udp => "UDP ",
                    };
                    format!(
                        "{protocol}port {} is not available ({} on {}): {error}",
                        address.port(),
                        listener.key,
                        address.ip()
                    )
                };
                match bind(listener.address) {
                    Ok(()) => Ok(()),
                    // A low port this process may not bind can still be fine for the core:
                    // the NixOS TUN wrapper runs it with CAP_NET_BIND_SERVICE.
                    Err(error) if error.kind() == ErrorKind::PermissionDenied => Ok(()),
                    Err(error) => Err(taken(listener.address, error)),
                }?;
                match every_ipv6.map(|address| (address, bind(address))) {
                    Some((address, Err(error))) if error.kind() == ErrorKind::AddrInUse => {
                        Err(taken(address, error))
                    }
                    Some((_, Ok(()) | Err(_))) | None => Ok(()),
                }
            })
    })
}

/// After a reload: each binding of `listeners` that widens one in `held`, the listeners of the
/// config the core ran before, from its one address to every interface, is open.
///
/// [`check`] cannot bind such a binding beforehand, since the core holds part of it, and so not
/// find another program on an address the held one did not take in, which mihomo only logs as it
/// fails to open the listener. The core let the held address go as it reloaded: binding it now
/// fails only while the core listens there again, on the wider binding. `Err` names the
/// listeners that are not open, as `listening::opened` does.
pub(crate) fn widened_open(listeners: &[Listener], held: &[Listener]) -> Result<(), String> {
    let closed: Vec<String> = listeners
        .iter()
        .filter(|listener| {
            held.iter().any(|holder| {
                overlap::overlap(holder.address, listener.address)
                    && !overlap::covers(holder.address, listener.address)
                    && listener.transports.iter().any(|transport| {
                        holder.transports.contains(transport)
                            && match transport {
                                Transport::Tcp => TcpListener::bind(holder.address).map(drop),
                                Transport::Udp => UdpSocket::bind(holder.address).map(drop),
                            }
                            .is_ok()
                    })
            })
        })
        .map(|listener| format!("{} {}", listener.key, listener.address.port()))
        .collect();
    match closed.as_slice() {
        [] => Ok(()),
        [_, ..] => Err(closed.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use std::net::{TcpListener, UdpSocket};

    use super::check;
    use crate::runtime::listeners;

    /// A QUIC listener needs its UDP port and nothing on TCP, as mihomo 1.19.34 binds it: an
    /// unrelated TCP service on the same port is no conflict, a UDP one is.
    #[test]
    fn a_quic_listener_conflicts_with_udp_and_not_with_tcp() {
        let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
        let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port_of = |address: std::io::Result<std::net::SocketAddr>| address.unwrap().port();
        let verdict = |port: u16| {
            check(
                &listeners(&format!(
                    "listeners:\n  - {{ name: q, type: hysteria2, port: {port}, listen: 127.0.0.1 }}\n"
                ))
                .unwrap(),
                &[],
            )
        };
        let udp_port = port_of(udp.local_addr());
        // The system's own words for a taken port: its errno differs between Linux and macOS.
        let taken = UdpSocket::bind(("127.0.0.1", udp_port)).unwrap_err();
        assert_eq!(
            [verdict(port_of(tcp.local_addr())), verdict(udp_port)],
            [
                Ok(()),
                Err(format!(
                    "UDP port {udp_port} is not available (listener q on 127.0.0.1): {taken}"
                )),
            ]
        );
    }

    /// The running core holds its listener on `127.0.0.1:port`, which a reload that keeps it there
    /// may not bind. Moved to `127.0.0.2` on the same port, it is a new binding the core does not
    /// hold, so it is checked, and another program there is named.
    #[test]
    fn a_held_port_exempts_only_the_addresses_the_core_holds() {
        // Stands in for the running core on 127.0.0.1, and for another program on 127.0.0.2.
        let core = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = core.local_addr().unwrap().port();
        let _other = TcpListener::bind(("127.0.0.2", port)).unwrap();
        let config = |listen: &str| {
            listeners(&format!(
                "listeners:\n  - {{ name: own, type: http, port: {port}, listen: {listen} }}\n"
            ))
            .unwrap()
        };
        let held = config("127.0.0.1");
        let taken = TcpListener::bind(("127.0.0.2", port)).unwrap_err();
        assert_eq!(
            [
                check(&config("127.0.0.1"), &held),
                check(&config("127.0.0.2"), &held),
            ],
            [
                Ok(()),
                Err(format!(
                    "port {port} is not available (listener own on 127.0.0.2): {taken}"
                )),
            ]
        );
    }
}
