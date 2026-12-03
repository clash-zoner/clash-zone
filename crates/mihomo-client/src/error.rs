use tokio_tungstenite::tungstenite;

/// Everything that can go wrong talking to a controller.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("controller request failed: {0}")]
    Http(#[from] reqwest::Error),
    #[error("controller websocket failed: {0}")]
    WebSocket(#[from] Box<tungstenite::Error>),
    #[error("controller unreachable: {0}")]
    Io(#[from] std::io::Error),
    #[error("unexpected controller response: {0}")]
    Decode(#[from] serde_json::Error),
    /// mihomo answered with a non-success status; `message` is its `{"message": ...}` text.
    #[error("controller answered {status}: {message}")]
    Api { status: u16, message: String },
    #[error("unsupported controller URL scheme: {0}")]
    Scheme(String),
}

impl From<tungstenite::Error> for Error {
    fn from(error: tungstenite::Error) -> Self {
        Self::WebSocket(Box::new(error))
    }
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
