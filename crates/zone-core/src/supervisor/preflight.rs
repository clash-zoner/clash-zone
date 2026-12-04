//! Binding every port the core is about to listen on, so that a taken one is named before the core
//! starts or reloads. mihomo itself only logs a listener it could not open and runs on without
//! it; a mixed port whose UDP half is taken stays closed altogether, and the start then fails much
//! later for a reason that does not name the port.

use std::{
    io::{self, ErrorKind},
    net::{Ipv6Addr, SocketAddr, TcpListener, UdpSocket},
};

use crate::runtime::{Listener, Transport};

/// Bind each of `listeners` on each of its transports, and let go again; `Err` names the first
/// port that is taken.
///
/// `held` are the listeners of the config a running core has loaded, empty before a start. A
/// reload closes and opens those ports itself, so a port and transport one of them holds is not
/// bound here, where it would only find the core.
pub(crate) fn check(listeners: &[Listener], held: &[Listener]) -> Result<(), String> {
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
        let free = |transport: &&Transport| {
            !held.iter().any(|holder| {
                holder.address.port() == listener.address.port()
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
