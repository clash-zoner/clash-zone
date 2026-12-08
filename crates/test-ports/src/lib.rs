//! Ports the workspace's tests give the cores and listeners they start.
//!
//! A test cannot hold the port it hands a core: the core binds it itself, a moment later. A port
//! the system picked for a socket bound to port 0, then closed, may be taken by then: by another
//! test of the same process that binds port 0 and keeps it, or by any socket on the machine, since
//! the system picks ports for those, and for outgoing connections, from the same range (32768 to
//! 60999 on Linux, 49152 and up on macOS). The core then cannot listen on it and does not start,
//! which on a busy CI runner happened now and then.
//!
//! [`free_port`] picks below that range instead, where the system never picks a port on its own,
//! and never gives one process the same port twice.

use std::{
    net::{TcpListener, UdpSocket},
    sync::atomic::{AtomicU32, Ordering},
};

/// The first port [`free_port`] gives out.
const FIRST: u32 = 20_000;
/// How many ports it gives out from: up to 32767, below the ranges the system picks from.
const SPAN: u32 = 12_768;

/// How many ports this process has been given, or passed over as taken.
static GIVEN: AtomicU32 = AtomicU32::new(0);

/// A port on `127.0.0.1` that was free on TCP and UDP when picked, as a core's mixed port has to
/// be, and that no other call in this process returned. Each process starts at a place of its own,
/// its process id, so test binaries that run at the same time rarely pick the same ports.
pub fn free_port() -> u16 {
    let start = std::process::id() % SPAN;
    (0..SPAN)
        .map(|_| GIVEN.fetch_add(1, Ordering::Relaxed))
        .filter_map(|given| u16::try_from(FIRST + (start + given) % SPAN).ok())
        .find(|port| {
            TcpListener::bind(("127.0.0.1", *port)).is_ok()
                && UdpSocket::bind(("127.0.0.1", *port)).is_ok()
        })
        .unwrap_or_else(|| panic!("no port from {FIRST} to {} is free", FIRST + SPAN - 1))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{FIRST, SPAN, free_port};

    #[test]
    fn a_process_never_gets_a_port_twice_nor_one_the_system_picks_for_port_0() {
        let ports: Vec<u32> = (0..500).map(|_| u32::from(free_port())).collect();
        let distinct: BTreeSet<u32> = ports.iter().copied().collect();
        assert_eq!(
            (
                distinct.len(),
                ports
                    .iter()
                    .all(|port| (FIRST..FIRST + SPAN).contains(port)),
            ),
            (500, true)
        );
    }
}
