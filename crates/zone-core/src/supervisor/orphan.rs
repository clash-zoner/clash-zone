//! A managed core an earlier run of the app left behind.
//!
//! The core is spawned `kill_on_drop`, but an app killed outright (SIGKILL, a crash that runs no
//! destructors) leaves it running, holding its ports, TUN routes and the controller socket. The
//! next start would find those ports taken and fail until the user killed it by hand.
//!
//! Only the process listening on the app's own controller socket is stopped: the socket lives in
//! a directory private to this user and this app's home, and only the instance that holds the
//! home's lock starts a core, so whatever listens there is a core of an earlier run. Its pid comes
//! from the socket's peer credentials, never from a process name or a pid file, which could name
//! another program's mihomo (a clash-verge core, say) or a pid reused since.

use std::{os::unix::net::UnixStream, path::Path, time::Duration};

use nix::{
    sys::{signal, socket::getsockopt},
    unistd::{Pid, Uid},
};

use super::managed::STOP_GRACE;

/// How often a stopping core is looked at.
const POLL: Duration = Duration::from_millis(50);

/// Stop the core still listening on `socket`, if there is one: SIGTERM, which lets it remove its
/// TUN routes, then SIGKILL after [`STOP_GRACE`]. Returns once it is gone or the wait ran out;
/// a core that outlives it shows as the ports it holds when the new one starts.
#[tracing::instrument(level = "debug", skip_all, fields(socket = %socket.display()))]
pub(super) async fn stop_left_behind(socket: &Path) {
    // Nothing answers on a stale socket file, or on none.
    let Some(pid) = UnixStream::connect(socket)
        .ok()
        .and_then(|stream| listener(&stream))
    else {
        return;
    };
    tracing::warn!(%pid, "a core an earlier run left behind holds the controller socket; stopping it");
    for (sent, then) in [signal::Signal::SIGTERM, signal::Signal::SIGKILL]
        .map(|sent| (sent, signal::kill(pid, sent)))
    {
        match then {
            Ok(()) => {}
            // Gone already, or no longer ours to stop.
            Err(_) => return,
        }
        let gone = tokio::time::timeout(STOP_GRACE, async {
            while signal::kill(pid, None).is_ok() {
                tokio::time::sleep(POLL).await;
            }
        })
        .await;
        match gone {
            Ok(()) => return,
            Err(_) => tracing::warn!(%pid, ?sent, "the core left behind did not exit"),
        }
    }
}

/// The process listening at the other end of `stream`, when it runs as this user and is not this
/// process.
fn listener(stream: &UnixStream) -> Option<Pid> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let (pid, uid) = getsockopt(stream, nix::sys::socket::sockopt::PeerCredentials)
        .map(|credentials| (credentials.pid(), credentials.uid()))
        .ok()?;
    #[cfg(target_vendor = "apple")]
    let (pid, uid) = (
        getsockopt(stream, nix::sys::socket::sockopt::LocalPeerPid).ok()?,
        getsockopt(stream, nix::sys::socket::sockopt::LocalPeerCred)
            .ok()?
            .uid(),
    );
    let pid = Pid::from_raw(pid);
    match (
        Uid::from_raw(uid) == Uid::effective(),
        pid == Pid::this(),
        pid.as_raw() > 0,
    ) {
        (true, false, true) => Some(pid),
        (false, _, _) | (_, true, _) | (_, _, false) => None,
    }
}
