// SPDX-License-Identifier: GPL-3.0-only
//! Shared WebSocket plumbing for [`crate::client::TogetherClient`]
//! and [`crate::online::TogetherOnlineHost`].
//!
//! Kotlin uses Ktor/OkHttp (connect 15 s, read 30 s, write 15 s,
//! ping every 25 s, `ws`→`wss` fallback on failure). The Rust side
//! uses tokio-tungstenite; the timeouts are applied with
//! `tokio::time::timeout` around the connect and around each send.

use std::time::Duration;

use tokio_tungstenite::tungstenite::Message;
use url::Url;

use crate::error::{Result, TogetherError};

/// Connect timeout (Ktor `connectTimeout(15, SECONDS)`).
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// WebSocket ping interval (Ktor `pingIntervalMillis = 25_000`).
pub const PING_INTERVAL: Duration = Duration::from_secs(25);

/// The concrete stream type produced by `connect_ws`.
pub type WsStream =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// The alternate `ws`↔`wss` scheme for a URL
/// (`TogetherClient.alternateWebSocketSchemeOrNull`).
#[must_use]
pub fn alternate_scheme(url: &str) -> Option<String> {
    let trimmed = url.trim();
    trimmed
        .strip_prefix("ws://")
        .map(|rest| format!("wss://{rest}"))
        .or_else(|| {
            trimmed
                .strip_prefix("wss://")
                .map(|rest| format!("ws://{rest}"))
        })
}

/// Human-readable connection failure
/// (`TogetherClient.connectionFailureMessage`).
///
/// The Kotlin version matches on the root exception type; the Rust
/// port matches on the error kind/message instead, which is
/// best-effort for the DNS case (the resolver error surfaces as an
/// I/O error whose message names the lookup failure).
#[must_use]
pub fn connection_failure_message(err: &TogetherError) -> String {
    let (reason, raw) = match err {
        TogetherError::Timeout(_) => (Some("Connection timed out"), String::new()),
        TogetherError::WebSocket(msg) | TogetherError::Io(msg) => {
            let lower = msg.to_lowercase();
            let reason = if lower.contains("connection refused") {
                Some("Connection refused")
            } else if lower.contains("timed out") || lower.contains("deadline has elapsed") {
                Some("Connection timed out")
            } else if lower.contains("lookup address")
                || lower.contains("name or service not known")
                || lower.contains("temporary failure in name resolution")
                || lower.contains("dns")
            {
                Some("Server not found")
            } else if lower.contains("tls") || lower.contains("certificate") {
                Some("Secure connection failed")
            } else if lower.contains("ws") && lower.contains("scheme") {
                Some("Invalid server websocket URL")
            } else {
                None
            };
            (reason, msg.clone())
        }
        TogetherError::InvalidArgument(msg) => {
            let lower = msg.to_lowercase();
            let reason = if lower.contains("ws") && lower.contains("scheme") {
                Some("Invalid server websocket URL")
            } else {
                None
            };
            (reason, msg.clone())
        }
        other => (None, other.to_string()),
    };
    let detail = reason
        .map(str::to_owned)
        .or_else(|| raw.trim().to_owned().into());
    match detail {
        Some(detail) if !detail.is_empty() => format!("Connection failed: {detail}"),
        _ => "Connection failed".to_owned(),
    }
}

/// Connect to a WebSocket URL with an optional bearer token
/// (`Authorization: Bearer <token>`), applying the 15 s connect
/// timeout.
///
/// # Errors
///
/// Returns [`TogetherError::Timeout`] when the connect does not
/// finish in 15 s, [`TogetherError::InvalidArgument`] for a
/// malformed URL, and [`TogetherError::WebSocket`] for transport
/// failures.
pub async fn connect_ws(url: &str, bearer_token: Option<&str>) -> Result<WsStream> {
    // tungstenite does not fill in the handshake headers for a
    // pre-built http::Request (it validates them instead), so supply
    // the full set here, like `connect_async(url)` does internally.
    let parsed = Url::parse(url).map_err(|err| TogetherError::InvalidArgument(err.to_string()))?;
    let host = parsed.host_str().unwrap_or("");
    let host_header = match (host.contains(':'), parsed.port()) {
        (true, Some(port)) => format!("[{host}]:{port}"),
        (true, None) => format!("[{host}]"),
        (false, Some(port)) => format!("{host}:{port}"),
        (false, None) => host.to_owned(),
    };
    let mut builder = http::Request::builder()
        .uri(url)
        .header("Host", host_header)
        .header("Upgrade", "websocket")
        .header("Connection", "Upgrade")
        .header(
            "Sec-WebSocket-Key",
            tungstenite::handshake::client::generate_key(),
        )
        .header("Sec-WebSocket-Version", "13");
    if let Some(token) = bearer_token {
        builder = builder.header("Authorization", format!("Bearer {token}"));
    }
    let request = builder
        .body(())
        .map_err(|err| TogetherError::InvalidArgument(err.to_string()))?;
    match tokio::time::timeout(CONNECT_TIMEOUT, tokio_tungstenite::connect_async(request)).await {
        Err(_) => Err(TogetherError::Timeout(CONNECT_TIMEOUT)),
        Ok(Err(err)) => Err(TogetherError::from(err)),
        Ok(Ok((stream, _))) => Ok(stream),
    }
}

/// Encode a message as a WebSocket text frame.
///
/// # Errors
///
/// Returns [`TogetherError::Json`] when serialization fails (cannot
/// happen for the protocol types, which are all serializable).
pub fn text_frame(message: &crate::messages::TogetherMessage) -> Result<Message> {
    Ok(Message::text(crate::json::encode_message(message)?))
}
