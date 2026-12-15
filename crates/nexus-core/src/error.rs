//! Error type shared by the REST client, the gateway and the voice signalling client.

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("not a snowflake: {0}")]
    Id(String),

    #[error("http error: {0}")]
    Http(#[from] reqwest::Error),

    #[error("websocket error: {0}")]
    Ws(String),

    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("discord api error {status}: {body}")]
    Api { status: u16, body: String },

    #[error("rate limited for {retry_after_ms}ms")]
    RateLimited { retry_after_ms: u64 },

    #[error("timed out waiting for {0}")]
    Timeout(&'static str),

    #[error("gateway closed: {0}")]
    GatewayClosed(String),

    #[error("voice error: {0}")]
    Voice(String),

    #[error("unauthorised: token was rejected")]
    Unauthorized,

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("{0}")]
    Other(String),
}

impl From<tokio_tungstenite::tungstenite::Error> for Error {
    fn from(e: tokio_tungstenite::tungstenite::Error) -> Self {
        Error::Ws(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;
