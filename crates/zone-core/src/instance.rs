//! Single-instance guard and the socket a second launch uses to reach the running app.
//!
//! The first process takes an exclusive, non-blocking lock on the app's lock file and becomes the
//! primary: it binds the instance socket and receives [`InstanceMessage`]s on it. Any later
//! process fails to get the lock, is a secondary, and uses [`Instance::send`] to hand its request
//! (show the window, open a URL) to the primary before exiting.
//!
//! Messages are newline-delimited JSON, one message per line, so `socat` can drive the socket by
//! hand. The socket is private to the user (mode 0600), but any process of that user can write
//! to it, so a primary must treat an [`InstanceMessage::OpenUrl`] as untrusted input.

use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io,
    os::unix::fs::PermissionsExt as _,
    path::{Path, PathBuf},
    time::Duration,
};

use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader},
    net::{UnixListener, UnixStream},
    sync::mpsc,
    task::JoinHandle,
    time,
};

use crate::paths::AppPaths;

/// Messages a connection may carry before it is cut off.
const MAX_CONNECTION_BYTES: u64 = 64 * 1024;
/// How long a connection may sit silent before it is dropped, so a stuck client cannot hold a task.
const READ_TIMEOUT: Duration = Duration::from_secs(5);
/// Pause after a failed `accept`, such as running out of file descriptors.
const ACCEPT_BACKOFF: Duration = Duration::from_millis(100);
/// A secondary that loses the lock race to a primary still starting up waits this long between
/// connection attempts, for this many attempts, for the socket to appear.
const CONNECT_RETRY: Duration = Duration::from_millis(100);
const CONNECT_ATTEMPTS: u32 = 20;
/// Messages buffered for the primary before connections wait for it.
const QUEUE_DEPTH: usize = 16;

/// A request one launch passes to the running instance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "kebab-case")]
pub enum InstanceMessage {
    /// Bring the main window to the front, creating it if the app only has its tray icon.
    Show,
    /// Show the window if it is hidden and hide it if it is shown.
    ToggleWindow,
    /// Handle a URL the app was launched with, such as a subscription link.
    OpenUrl(String),
}

/// What can go wrong claiming the lock or talking to the running instance.
#[derive(Debug, thiserror::Error)]
pub enum InstanceError {
    #[error("cannot {action} {path}: {source}")]
    Io {
        action: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("cannot encode the message: {0}")]
    Encode(#[from] serde_json::Error),
}

/// Maps an I/O error to [`InstanceError::Io`] for `action` on `path`.
fn io_error<'a>(
    action: &'static str,
    path: &'a Path,
) -> impl FnOnce(io::Error) -> InstanceError + 'a {
    move |source| InstanceError::Io {
        action,
        path: path.to_owned(),
        source,
    }
}

/// The outcome of starting up: the one running app, or a launch that must defer to it.
#[derive(Debug)]
pub enum Instance {
    Primary(PrimaryInstance),
    /// Another process holds the lock; send it a message with [`Instance::send`] and exit.
    Secondary,
}

/// The running app's hold on the lock and its instance socket.
///
/// Dropping it releases the lock and removes the socket.
#[derive(Debug)]
pub struct PrimaryInstance {
    messages: mpsc::Receiver<InstanceMessage>,
    accept_loop: JoinHandle<()>,
    socket: PathBuf,
    /// Held, never touched: the lock lasts as long as this file is open.
    _lock: File,
}

impl Instance {
    /// Claims the lock without waiting. The winner removes any socket a crashed run left
    /// behind, which is safe because it holds the lock, and starts listening.
    ///
    /// Must be called from within a Tokio runtime: the primary's listener lives on it.
    #[tracing::instrument(skip_all)]
    pub async fn acquire(paths: &AppPaths) -> Result<Self, InstanceError> {
        let lock_path = paths.lock_file();
        let socket = paths.instance_socket();
        let dir = lock_path.parent().unwrap_or(paths.home());
        fs::create_dir_all(dir).map_err(io_error("create", dir))?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&lock_path)
            .map_err(io_error("open", &lock_path))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Ok(Self::Secondary),
            Err(TryLockError::Error(source)) => return Err(io_error("lock", &lock_path)(source)),
        }
        match fs::remove_file(&socket) {
            Ok(()) => {
                tracing::debug!(socket = %socket.display(), "removed a stale instance socket")
            }
            Err(source) if source.kind() == io::ErrorKind::NotFound => {}
            Err(source) => return Err(io_error("remove", &socket)(source)),
        }
        let listener = UnixListener::bind(&socket).map_err(io_error("bind", &socket))?;
        fs::set_permissions(&socket, fs::Permissions::from_mode(0o600))
            .map_err(io_error("restrict", &socket))?;
        let (sender, messages) = mpsc::channel(QUEUE_DEPTH);
        Ok(Self::Primary(PrimaryInstance {
            messages,
            accept_loop: tokio::spawn(accept_loop(listener, sender)),
            socket,
            _lock: lock,
        }))
    }

    /// Delivers `message` to the running instance and returns once it is written.
    ///
    /// A primary that holds the lock but has not bound its socket yet is waited for, briefly.
    #[tracing::instrument(skip_all)]
    pub async fn send(paths: &AppPaths, message: InstanceMessage) -> Result<(), InstanceError> {
        let socket = paths.instance_socket();
        let mut line = serde_json::to_vec(&message)?;
        line.push(b'\n');
        let mut attempts_left = CONNECT_ATTEMPTS;
        let mut stream = loop {
            attempts_left -= 1;
            match (UnixStream::connect(&socket).await, attempts_left) {
                (Ok(stream), _) => break stream,
                (Err(source), 0) => return Err(io_error("connect to", &socket)(source)),
                (Err(source), _) => match source.kind() {
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => {
                        time::sleep(CONNECT_RETRY).await
                    }
                    _other => return Err(io_error("connect to", &socket)(source)),
                },
            }
        };
        stream
            .write_all(&line)
            .await
            .map_err(io_error("write to", &socket))?;
        stream.shutdown().await.map_err(io_error("close", &socket))
    }
}

impl PrimaryInstance {
    /// The next message from a later launch, in arrival order. It is cancel safe, so it can sit
    /// in a `select!`. `None` only if the socket's accept loop died.
    pub async fn recv(&mut self) -> Option<InstanceMessage> {
        self.messages.recv().await
    }
}

impl Drop for PrimaryInstance {
    /// Runs before the lock is released, so a successor never has its socket removed from
    /// under it.
    fn drop(&mut self) {
        self.accept_loop.abort();
        match fs::remove_file(&self.socket) {
            Ok(()) => {}
            Err(source) => tracing::debug!(%source, "cannot remove the instance socket"),
        }
    }
}

/// Accepts connections for the life of the primary, one reader task each.
async fn accept_loop(listener: UnixListener, sender: mpsc::Sender<InstanceMessage>) {
    loop {
        match listener.accept().await {
            Ok((stream, _addr)) => {
                tokio::spawn(read_messages(stream, sender.clone()));
            }
            Err(error) => {
                tracing::warn!(%error, "cannot accept an instance connection");
                time::sleep(ACCEPT_BACKOFF).await;
            }
        }
    }
}

/// Forwards each JSON line of one connection to the primary. A malformed line is skipped, and
/// a connection that sends too much or goes quiet is dropped.
async fn read_messages(stream: UnixStream, sender: mpsc::Sender<InstanceMessage>) {
    let mut lines = BufReader::new(stream.take(MAX_CONNECTION_BYTES)).lines();
    loop {
        match time::timeout(READ_TIMEOUT, lines.next_line()).await {
            Ok(Ok(Some(line))) => match serde_json::from_str(&line) {
                Ok(message) => match sender.send(message).await {
                    Ok(()) => {}
                    Err(_primary_gone) => return,
                },
                Err(error) => tracing::warn!(%error, "ignoring a malformed instance message"),
            },
            Ok(Ok(None)) | Ok(Err(_)) | Err(_) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn recv_within_a_second(primary: &mut PrimaryInstance) -> Option<InstanceMessage> {
        time::timeout(Duration::from_secs(1), primary.recv())
            .await
            .unwrap()
    }

    async fn primary(paths: &AppPaths) -> PrimaryInstance {
        match Instance::acquire(paths).await.unwrap() {
            Instance::Primary(primary) => primary,
            Instance::Secondary => panic!("expected to become the primary instance"),
        }
    }

    #[tokio::test]
    async fn the_second_acquire_is_a_secondary_and_its_messages_arrive_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::at(dir.path());
        let mut first = primary(&paths).await;
        let second = Instance::acquire(&paths).await.unwrap();
        assert!(matches!(second, Instance::Secondary));

        let sent = vec![
            InstanceMessage::Show,
            InstanceMessage::OpenUrl(
                "clash://install-config?url=https%3A%2F%2Fexample.org".to_owned(),
            ),
            InstanceMessage::ToggleWindow,
        ];
        for message in sent.clone() {
            Instance::send(&paths, message).await.unwrap();
        }
        let mut received = Vec::new();
        for _ in &sent {
            received.extend(recv_within_a_second(&mut first).await);
        }
        assert_eq!(received, sent);
    }

    #[tokio::test]
    async fn dropping_the_primary_frees_the_lock_and_removes_the_socket() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::at(dir.path());
        let first = primary(&paths).await;
        drop(first);
        let socket_left = paths.instance_socket().exists();
        let _again = primary(&paths).await;
        assert!(!socket_left);
    }

    #[tokio::test]
    async fn a_socket_left_by_a_crashed_run_is_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::at(dir.path());
        drop(UnixListener::bind(paths.instance_socket()).unwrap());
        assert!(paths.instance_socket().exists());
        let mut first = primary(&paths).await;
        Instance::send(&paths, InstanceMessage::Show).await.unwrap();
        assert_eq!(
            recv_within_a_second(&mut first).await,
            Some(InstanceMessage::Show)
        );
    }

    #[tokio::test]
    async fn malformed_lines_are_skipped_and_the_socket_stays_private() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::at(dir.path());
        let mut first = primary(&paths).await;
        let mut stream = UnixStream::connect(paths.instance_socket()).await.unwrap();
        stream
            .write_all(b"not json\n{\"type\":\"nope\"}\n{\"type\":\"toggle-window\"}\n")
            .await
            .unwrap();
        stream.shutdown().await.unwrap();
        let mode = fs::metadata(paths.instance_socket())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            (recv_within_a_second(&mut first).await, mode),
            (Some(InstanceMessage::ToggleWindow), 0o600)
        );
    }

    #[tokio::test]
    async fn sending_with_no_primary_fails_once_the_retries_run_out() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::at(dir.path());
        let started = time::Instant::now();
        let error = Instance::send(&paths, InstanceMessage::Show)
            .await
            .unwrap_err();
        assert_eq!(
            (
                matches!(
                    error,
                    InstanceError::Io {
                        action: "connect to",
                        ..
                    }
                ),
                started.elapsed() >= CONNECT_RETRY
            ),
            (true, true)
        );
    }
}
