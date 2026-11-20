// SPDX-License-Identifier: GPL-3.0-only
//! Together error type.

use thiserror::Error;

/// Errors from the together (listen-together) feature.
#[derive(Debug, Error)]
pub enum TogetherError {
    /// A message could not be encoded or decoded as the wire protocol.
    #[error("protocol error: {0}")]
    Protocol(String),
    /// JSON encoding/decoding failed.
    #[error("json error: {0}")]
    Json(String),
    /// The WebSocket transport failed.
    #[error("websocket error: {0}")]
    WebSocket(String),
    /// An HTTP call of the online API failed (message + optional status).
    #[error("online api error: {message}")]
    OnlineApi {
        /// Human-readable message (Kotlin's `errorMessageFromResponse`).
        message: String,
        /// HTTP status code, when the call reached the server.
        status_code: Option<u16>,
    },
    /// An operation hit its timeout.
    #[error("timeout after {0:?}")]
    Timeout(std::time::Duration),
    /// The operation was cancelled (server/client stopped).
    #[error("cancelled")]
    Cancelled,
    /// An argument was invalid (bad link, bad port, blank id, ...).
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
    /// An I/O error (bind, connect, read, ...).
    #[error("io error: {0}")]
    Io(String),
}

/// Crate result type.
pub type Result<T> = std::result::Result<T, TogetherError>;

impl From<serde_json::Error> for TogetherError {
    fn from(err: serde_json::Error) -> Self {
        Self::Json(err.to_string())
    }
}

impl From<std::io::Error> for TogetherError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err.to_string())
    }
}

impl From<reqwest::Error> for TogetherError {
    fn from(err: reqwest::Error) -> Self {
        if err.is_timeout() {
            Self::Timeout(std::time::Duration::from_secs(15))
        } else if err.is_connect() {
            Self::WebSocket(format!("connection failed: {err}"))
        } else {
            Self::WebSocket(err.to_string())
        }
    }
}

impl From<tungstenite::Error> for TogetherError {
    fn from(err: tungstenite::Error) -> Self {
        Self::WebSocket(err.to_string())
    }
}
