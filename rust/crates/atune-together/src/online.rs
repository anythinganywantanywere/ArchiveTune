// SPDX-License-Identifier: GPL-3.0-only
//! Online (relay) together — port of `TogetherOnlineApi.kt`,
//! `TogetherOnlineEndpoint.kt` and `TogetherOnlineHost.kt`.
//!
//! The LAN server (`crate::server`) covers same-network sessions.
//! Online sessions go through a remote relay: the shell first
//! resolves the relay base URL (fetched from a public text file),
//! creates a session with a bearer token, then the
//! [`TogetherOnlineHost`] connects to the relay's WebSocket with
//! the same [`crate::messages::TogetherMessage`] protocol.
//!
//! Boundaries (stay in the Kotlin shell):
//! - The bearer token (`BuildConfig.TOGETHER_BEARER_TOKEN`) comes
//!   from the runtime config — it is never hardcoded here; the API
//!   and host take it as a constructor argument and fail with
//!   `"Together token is missing"` when it is absent, exactly like
//!   Kotlin.
//! - The endpoint cache (6 h TTL in DataStore) stays in the shell;
//!   [`fetch_endpoint_from_source`] does one fetch, and the pure
//!   [`parse_endpoint_source_text`] is testable on its own.
//! - Playback hooks (the shell applies `ControlRequest` /
//!   `AddTrackRequest` to the player) stay in the shell; the host
//!   only emits [`crate::server::TogetherServerEvent`]s.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, Mutex};
use tokio::task::JoinHandle;
use tungstenite::protocol::Message;
use url::Url;
use uuid::Uuid;

use crate::error::{Result, TogetherError};
use crate::json::decode_message;
use crate::messages::{
    BanParticipant, ClientHello, HostTransfer, JoinDecision, KickParticipant, RoomStateMessage,
    TogetherMessage, TOGETHER_PROTOCOL_VERSION,
};
use crate::models::{TogetherParticipant, TogetherRoomSettings, TogetherRoomState};
use crate::server::TogetherServerEvent;
use crate::ws::{
    alternate_scheme, connect_ws, connection_failure_message, text_frame, WsStream, PING_INTERVAL,
};

// ---------------------------------------------------------------------------
// Online API
// ---------------------------------------------------------------------------

/// `POST /v1/together/sessions` body.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TogetherOnlineCreateSessionRequest {
    /// Host display name.
    pub host_display_name: String,
    /// Room settings.
    pub settings: TogetherRoomSettings,
}

/// `POST /v1/together/sessions` response.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TogetherOnlineCreateSessionResponse {
    /// Session id.
    pub session_id: String,
    /// Short code guests use to join.
    pub code: String,
    /// Key the host uses for the WebSocket hello and `endSession`.
    pub host_key: String,
    /// Key guests use for the WebSocket hello.
    pub guest_key: String,
    /// Relay WebSocket URL.
    pub ws_url: String,
    /// Room settings (echoed).
    pub settings: TogetherRoomSettings,
}

/// `POST /v1/together/sessions/resolve` body.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TogetherOnlineResolveRequest {
    /// Short code to resolve.
    pub code: String,
}

/// `POST /v1/together/sessions/resolve` response.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TogetherOnlineResolveResponse {
    /// Session id.
    pub session_id: String,
    /// Key guests use for the WebSocket hello.
    pub guest_key: String,
    /// Relay WebSocket URL.
    pub ws_url: String,
    /// Room settings.
    pub settings: TogetherRoomSettings,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TogetherOnlineErrorResponse {
    #[serde(default)]
    ok: Option<bool>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    code: Option<String>,
}

/// Relay REST client (`TogetherOnlineApi`).
pub struct TogetherOnlineApi {
    v1_base_url: String,
    bearer_token: Option<String>,
    client: reqwest::Client,
}

impl TogetherOnlineApi {
    /// Create an API client. `base_url` is normalized like Kotlin:
    /// trailing `/` removed, `/v1` appended unless already present.
    /// The bearer token comes from the runtime config.
    ///
    /// # Errors
    ///
    /// Returns [`TogetherError::WebSocket`] when the HTTP client
    /// cannot be built.
    pub fn new(base_url: &str, bearer_token: Option<&str>) -> Result<Self> {
        let v1_base_url = {
            let trimmed = base_url.trim_end_matches('/');
            if trimmed.ends_with("/v1") {
                trimmed.to_owned()
            } else {
                format!("{trimmed}/v1")
            }
        };
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(15))
            .build()
            .map_err(|err| TogetherError::WebSocket(err.to_string()))?;
        Ok(Self {
            v1_base_url,
            bearer_token: bearer_token
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_owned),
            client,
        })
    }

    /// Create an online session (`TogetherOnlineApi.createSession`).
    ///
    /// # Errors
    ///
    /// Returns [`TogetherError::OnlineApi`] for HTTP failures (with
    /// the Kotlin status message) or a missing token, and
    /// [`TogetherError::Json`] for an undecodable success body.
    pub async fn create_session(
        &self,
        host_display_name: &str,
        settings: TogetherRoomSettings,
    ) -> Result<TogetherOnlineCreateSessionResponse> {
        let token = self
            .bearer_token
            .clone()
            .ok_or_else(|| TogetherError::OnlineApi {
                message: "Together token is missing".to_owned(),
                status_code: None,
            })?;
        let payload = serde_json::to_string(&TogetherOnlineCreateSessionRequest {
            host_display_name: host_display_name.to_owned(),
            settings,
        })?;
        let url = format!("{}/together/sessions", self.v1_base_url);
        self.with_retry(|| {
            let client = self.client.clone();
            let token = token.clone();
            let payload = payload.clone();
            let url = url.clone();
            async move {
                let resp = client
                    .post(&url)
                    .header("Authorization", format!("Bearer {token}"))
                    .header("Content-Type", "application/json")
                    .body(payload)
                    .send()
                    .await?;
                let status = resp.status();
                let raw = resp.text().await?;
                if !status.is_success() {
                    return Err(TogetherError::OnlineApi {
                        message: error_message_from_response(status.as_u16(), &raw),
                        status_code: Some(status.as_u16()),
                    });
                }
                Ok(serde_json::from_str::<TogetherOnlineCreateSessionResponse>(
                    &raw,
                )?)
            }
        })
        .await
    }

    /// Resolve a join code (`TogetherOnlineApi.resolveCode`).
    ///
    /// # Errors
    ///
    /// See [`Self::create_session`].
    pub async fn resolve_code(&self, code: &str) -> Result<TogetherOnlineResolveResponse> {
        let token = self
            .bearer_token
            .clone()
            .ok_or_else(|| TogetherError::OnlineApi {
                message: "Together token is missing".to_owned(),
                status_code: None,
            })?;
        let payload = serde_json::to_string(&TogetherOnlineResolveRequest {
            code: code.trim().to_owned(),
        })?;
        let url = format!("{}/together/sessions/resolve", self.v1_base_url);
        self.with_retry(|| {
            let client = self.client.clone();
            let token = token.clone();
            let payload = payload.clone();
            let url = url.clone();
            async move {
                let resp = client
                    .post(&url)
                    .header("Authorization", format!("Bearer {token}"))
                    .header("Content-Type", "application/json")
                    .body(payload)
                    .send()
                    .await?;
                let status = resp.status();
                let raw = resp.text().await?;
                if !status.is_success() {
                    return Err(TogetherError::OnlineApi {
                        message: error_message_from_response(status.as_u16(), &raw),
                        status_code: Some(status.as_u16()),
                    });
                }
                Ok(serde_json::from_str::<TogetherOnlineResolveResponse>(&raw)?)
            }
        })
        .await
    }

    /// End an online session (`TogetherOnlineApi.endSession`).
    ///
    /// A 404 is tolerated (the session is already gone), like Kotlin.
    ///
    /// # Errors
    ///
    /// See [`Self::create_session`]; blank ids fail fast with
    /// [`TogetherError::InvalidArgument`].
    pub async fn end_session(&self, session_id: &str, host_key: &str) -> Result<()> {
        let session_id = session_id.trim().to_owned();
        let host_key = host_key.trim().to_owned();
        if session_id.is_empty() {
            return Err(TogetherError::InvalidArgument(
                "Session ID is required".to_owned(),
            ));
        }
        if host_key.is_empty() {
            return Err(TogetherError::InvalidArgument(
                "Host key is required".to_owned(),
            ));
        }
        let url = format!("{}/together/sessions/{}/end", self.v1_base_url, session_id);
        self.with_retry(|| {
            let client = self.client.clone();
            let host_key = host_key.clone();
            let url = url.clone();
            async move {
                let resp = client
                    .post(&url)
                    .header("Authorization", format!("Bearer {host_key}"))
                    .send()
                    .await?;
                let status = resp.status();
                if !status.is_success() && status != StatusCode::NOT_FOUND {
                    let raw = resp.text().await?;
                    return Err(TogetherError::OnlineApi {
                        message: error_message_from_response(status.as_u16(), &raw),
                        status_code: Some(status.as_u16()),
                    });
                }
                Ok(())
            }
        })
        .await
    }

    /// Retry helper (`TogetherOnlineApi.withRetry`): up to 2
    /// attempts, 800 ms × attempt between them, only for retryable
    /// (timeout / connect / I/O) failures.
    async fn with_retry<T, F, Fut>(&self, mut block: F) -> Result<T>
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = Result<T>>,
    {
        let mut last_error: Option<TogetherError> = None;
        for attempt in 1..=2 {
            match block().await {
                Ok(value) => return Ok(value),
                Err(err) => {
                    let retryable = is_retryable(&err);
                    last_error = Some(err);
                    if attempt < 2 && retryable {
                        tokio::time::sleep(Duration::from_millis(800 * attempt)).await;
                    } else {
                        break;
                    }
                }
            }
        }
        Err(last_error.unwrap_or(TogetherError::Cancelled))
    }
}

/// Whether an error is worth retrying (`TogetherOnlineApi.isRetryable`).
fn is_retryable(err: &TogetherError) -> bool {
    match err {
        TogetherError::Timeout(_) => true,
        TogetherError::WebSocket(msg) | TogetherError::Io(msg) => {
            let lower = msg.to_lowercase();
            lower.contains("connection failed")
                || lower.contains("connection reset")
                || lower.contains("broken pipe")
                || lower.contains("timed out")
        }
        _ => false,
    }
}

/// Status/body → user message (`TogetherOnlineApi.errorMessageFromResponse`).
#[must_use]
pub fn error_message_from_response(status: u16, raw_body: &str) -> String {
    let parsed: Option<TogetherOnlineErrorResponse> = serde_json::from_str(raw_body).ok();
    if let Some(specific) = parsed
        .and_then(|p| p.error)
        .map(|e| e.trim().to_owned())
        .filter(|e| !e.is_empty())
    {
        return specific;
    }
    match status {
        400 => "Bad request".to_owned(),
        401 => "Unauthorized".to_owned(),
        403 => "Forbidden".to_owned(),
        404 => "Session not found".to_owned(),
        429 => "Too many requests, please try again later".to_owned(),
        500..=599 => format!("Server error ({status})"),
        _ => format!("Unexpected response ({status})"),
    }
}

// ---------------------------------------------------------------------------
// Online endpoint discovery
// ---------------------------------------------------------------------------

/// Source of the relay base URL (`TogetherOnlineEndpoint.EndpointSourceUrl`).
pub const ENDPOINT_SOURCE_URL: &str = "https://raw.githubusercontent.com/rukamori/ArchiveTune/refs/heads/dev/ArchiveTuneKoiverseServer.txt";

/// Endpoint cache TTL in milliseconds (`TogetherOnlineEndpoint.CacheTtlMs`).
pub const ENDPOINT_CACHE_TTL_MS: i64 = 6 * 60 * 60 * 1000;

/// Parse the endpoint source text: the first non-blank line must be
/// an `http(s)` URL with a host (`TogetherOnlineEndpoint.fetchEndpointFromSourceOrNull`).
#[must_use]
pub fn parse_endpoint_source_text(text: &str) -> Option<String> {
    let candidate = text.lines().map(str::trim).find(|l| !l.is_empty())?;
    let uri = Url::parse(candidate).ok()?;
    let scheme = uri.scheme().to_lowercase();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    if uri.host_str().map(str::trim).unwrap_or("").is_empty() {
        return None;
    }
    Some(candidate.trim_end_matches('/').to_owned())
}

/// Fetch the relay base URL from the source file (one attempt, 12 s
/// timeouts). The 6 h DataStore cache around this stays in the shell.
///
/// # Errors
///
/// Returns [`TogetherError::WebSocket`] when the HTTP client cannot
/// be built; transport failures yield `Ok(None)` (like Kotlin's
/// `runCatching { ... }.getOrNull()`).
pub async fn fetch_endpoint_from_source() -> Result<Option<String>> {
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(12))
        .timeout(Duration::from_secs(12))
        .build()
        .map_err(|err| TogetherError::WebSocket(err.to_string()))?;
    let text = match client.get(ENDPOINT_SOURCE_URL).send().await {
        Ok(resp) => resp.text().await.ok(),
        Err(_) => None,
    };
    match text {
        Some(text) => Ok(parse_endpoint_source_text(text.trim())),
        None => Ok(None),
    }
}

/// Resolve the WebSocket URL for an online session
/// (`TogetherOnlineEndpoint.onlineWebSocketUrlOrNull`).
///
/// Prefers the relay-provided URL, but falls back to the URL derived
/// from the base URL when the provided one points at localhost or
/// when the base host is an IP while the provided host is a name.
#[must_use]
pub fn online_websocket_url_or_null(raw_ws_url: &str, base_url: &str) -> Option<String> {
    let derived = derive_websocket_url_from_base_url(base_url)?;
    let normalized =
        normalize_websocket_url(raw_ws_url, base_url).unwrap_or_else(|| derived.clone());
    let host = Url::parse(&normalized)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.trim().to_lowercase()));
    let Some(host) = host else {
        return Some(derived);
    };
    if host == "localhost" || host == "127.0.0.1" || host == "0.0.0.0" {
        return Some(derived);
    }
    let base_host = Url::parse(base_url.trim())
        .ok()
        .and_then(|u| u.host_str().map(|h| h.trim().to_lowercase()));
    if let Some(base_host) = base_host {
        if is_ipv4_address(&base_host) && !is_ipv4_address(&host) {
            return Some(derived);
        }
    }
    Some(normalized)
}

/// Whether a host is a plain IPv4 address
/// (`TogetherOnlineEndpoint.isIpv4Address`).
///
/// `"01"` is not an address: each part must round-trip through
/// `toString()`, exactly like Kotlin.
#[must_use]
pub fn is_ipv4_address(host: &str) -> bool {
    let parts: Vec<&str> = host.split('.').collect();
    if parts.len() != 4 {
        return false;
    }
    parts.iter().all(|part| {
        part.parse::<u32>()
            .is_ok_and(|n| n <= 255 && part == &n.to_string())
    })
}

fn derive_websocket_url_from_base_url(base_url: &str) -> Option<String> {
    let uri = Url::parse(base_url.trim()).ok()?;
    let host = uri.host_str().map(str::trim).filter(|h| !h.is_empty())?;
    let scheme = uri.scheme().to_lowercase();
    let ws_scheme = if scheme == "https" { "wss" } else { "ws" };
    let port_part = match uri.port() {
        Some(port) if port != 80 && port != 443 => format!(":{port}"),
        _ => String::new(),
    };
    let path = uri.path().trim().trim_end_matches('/');
    let normalized_path = if path.ends_with("/v1") {
        path.to_owned()
    } else {
        format!("{path}/v1")
    };
    Some(format!(
        "{ws_scheme}://{host}{port_part}{normalized_path}/together/ws"
    ))
}

fn normalize_websocket_url(raw: &str, base_url: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with("ws://") || trimmed.starts_with("wss://") {
        return Some(trimmed.to_owned());
    }
    if let Some(rest) = trimmed.strip_prefix("http://") {
        return Some(format!("ws://{rest}"));
    }
    if let Some(rest) = trimmed.strip_prefix("https://") {
        return Some(format!("wss://{rest}"));
    }
    if let Some(rest) = trimmed.strip_prefix('/') {
        let base_uri = Url::parse(base_url.trim()).ok()?;
        let host = base_uri
            .host_str()
            .map(str::trim)
            .filter(|h| !h.is_empty())?;
        let scheme = base_uri.scheme().to_lowercase();
        let ws_scheme = if scheme == "https" { "wss" } else { "ws" };
        let port_part = match base_uri.port() {
            Some(port) if port != 80 && port != 443 => format!(":{port}"),
            _ => String::new(),
        };
        let base_path = base_uri.path().trim().trim_end_matches('/');
        // Kotlin concatenates the base path with the *full* trimmed
        // value (leading `/` included): `$basePath$trimmed`.
        return Some(format!("{ws_scheme}://{host}{port_part}{base_path}/{rest}"));
    }
    let base_scheme = Url::parse(base_url.trim())
        .ok()
        .map(|u| u.scheme().to_lowercase());
    let ws_scheme = if base_scheme.as_deref() == Some("https") {
        "wss"
    } else {
        "ws"
    };
    Some(format!("{ws_scheme}://{trimmed}"))
}

// ---------------------------------------------------------------------------
// Online host
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct Guest {
    participant_id: String,
    name: String,
    pending: bool,
}

struct OnlineHostInner {
    session_id: String,
    session_key: String,
    host_id: String,
    host_display_name: String,
    settings: Mutex<TogetherRoomSettings>,
    client_id: String,
    bearer_token: Option<String>,
    guests: Mutex<HashMap<String, Guest>>,
    last_participants: Mutex<Vec<TogetherParticipant>>,
    host_participant_id: Mutex<Option<String>>,
    authority: Mutex<Option<String>>,
    events: mpsc::UnboundedSender<TogetherServerEvent>,
    connection: Mutex<Option<JoinHandle<()>>>,
    /// Outbound channel owned by the loop task; `None` while
    /// disconnected. Sends through it are best-effort, like Kotlin's
    /// `session?.send(...)` inside `runCatching`.
    out_tx: Mutex<Option<mpsc::UnboundedSender<Message>>>,
}

/// The online host (`TogetherOnlineHost`): a WebSocket *client* of
/// the remote relay that behaves like a host towards the shell.
///
/// The relay, not this device, owns the room: guests join through
/// the relay, which forwards `JoinRequest` / `ParticipantJoined` /
/// `ParticipantLeft` / `RoomStateMessage` here. The shell drives it
/// the same way as the LAN server (broadcast every 500 ms, react to
/// [`TogetherServerEvent`]s).
#[derive(Clone)]
pub struct TogetherOnlineHost {
    inner: Arc<OnlineHostInner>,
}

impl TogetherOnlineHost {
    /// Create an online host (not yet connected).
    ///
    /// `host_id` is the local `"host"` id; `bearer_token` comes from
    /// the runtime config (missing → `connect` emits
    /// `Error("Together token is missing")`, like Kotlin).
    ///
    /// Returns the host plus the receiver for
    /// [`TogetherServerEvent`]s.
    #[must_use]
    pub fn new(
        session_id: &str,
        session_key: &str,
        host_id: &str,
        host_display_name: &str,
        initial_settings: TogetherRoomSettings,
        client_id: Option<&str>,
        bearer_token: Option<&str>,
    ) -> (Self, mpsc::UnboundedReceiver<TogetherServerEvent>) {
        let (events, rx) = mpsc::unbounded_channel();
        let client_id = client_id
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map_or_else(
                || Uuid::new_v4().to_string(),
                |id| id.chars().take(64).collect(),
            );
        let host = Self {
            inner: Arc::new(OnlineHostInner {
                session_id: session_id.to_owned(),
                session_key: session_key.to_owned(),
                host_id: host_id.to_owned(),
                host_display_name: host_display_name.to_owned(),
                settings: Mutex::new(initial_settings),
                client_id,
                bearer_token: bearer_token
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .map(str::to_owned),
                guests: Mutex::new(HashMap::new()),
                last_participants: Mutex::new(Vec::new()),
                host_participant_id: Mutex::new(None),
                authority: Mutex::new(None),
                events,
                connection: Mutex::new(None),
                out_tx: Mutex::new(None),
            }),
        };
        (host, rx)
    }

    /// Connect to the relay (`TogetherOnlineHost.connect`).
    ///
    /// Tries the URL then the alternate `ws`↔`wss` scheme. Requires
    /// a bearer token; without one an `Error("Together token is
    /// missing")` is emitted and nothing connects.
    pub async fn connect(&self, ws_url: &str) {
        self.disconnect().await;
        *self.inner.host_participant_id.lock().await = None;
        *self.inner.authority.lock().await = None;
        self.inner.guests.lock().await.clear();
        *self.inner.last_participants.lock().await = Vec::new();

        let token = self.inner.bearer_token.clone();
        if token.is_none() {
            self.emit(TogetherServerEvent::Error {
                message: "Together token is missing".to_owned(),
            });
            return;
        }

        let trimmed = ws_url.trim().to_owned();
        let mut urls = vec![trimmed.clone()];
        if let Some(alt) = alternate_scheme(&trimmed) {
            urls.push(alt);
        }

        let mut last_error: Option<TogetherError> = None;
        for candidate in urls {
            match connect_ws(&candidate, token.as_deref()).await {
                Ok(stream) => {
                    let hello = ClientHello {
                        protocol_version: TOGETHER_PROTOCOL_VERSION,
                        session_id: self.inner.session_id.clone(),
                        session_key: self.inner.session_key.clone(),
                        client_id: self.inner.client_id.clone(),
                        display_name: self.inner.host_display_name.trim().to_owned(),
                    };
                    let this = self.clone();
                    let task = tokio::spawn(async move {
                        run_online_loop(this, stream, hello).await;
                    });
                    *self.inner.connection.lock().await = Some(task);
                    return;
                }
                Err(err) => last_error = Some(err),
            }
        }

        let err = last_error.unwrap_or(TogetherError::Cancelled);
        self.emit(TogetherServerEvent::Error {
            message: connection_failure_message(&err),
        });
    }

    /// Disconnect (`TogetherOnlineHost.disconnect`): stop the loop,
    /// forget guests/participants/authority.
    ///
    /// Like Kotlin, a disconnect also emits `Error("Disconnected")`
    /// (the loop's `finally` block); the shell ignores it while
    /// idle.
    pub async fn disconnect(&self) {
        let task = self.inner.connection.lock().await.take();
        if let Some(task) = task {
            task.abort();
            let _ = task.await;
            self.emit(TogetherServerEvent::Error {
                message: "Disconnected".to_owned(),
            });
        }
        *self.inner.host_participant_id.lock().await = None;
        *self.inner.authority.lock().await = None;
        self.inner.guests.lock().await.clear();
        *self.inner.last_participants.lock().await = Vec::new();
    }

    /// Last participant snapshot (`TogetherOnlineHost.currentParticipants`).
    pub async fn current_participants(&self) -> Vec<TogetherParticipant> {
        self.inner.last_participants.lock().await.clone()
    }

    /// Current settings (`TogetherOnlineHost.currentSettings`).
    pub async fn current_settings(&self) -> TogetherRoomSettings {
        *self.inner.settings.lock().await
    }

    /// Replace the room settings (`TogetherOnlineHost.updateSettings`).
    pub async fn update_settings(&self, new_settings: TogetherRoomSettings) {
        *self.inner.settings.lock().await = new_settings;
    }

    /// Answer a pending join (`TogetherOnlineHost.approveParticipant`).
    ///
    /// Replicates Kotlin exactly, including its quirk: when the join
    /// is *rejected*, the guest only gets `JoinDecision(approved =
    /// false)` and is marked not-pending — it is **not** removed
    /// from the guest list and no event is emitted.
    pub async fn approve_participant(&self, participant_id: &str, approved: bool) {
        let mut guests = self.inner.guests.lock().await;
        let Some(guest) = guests.get_mut(participant_id) else {
            return;
        };
        if !guest.pending {
            return;
        }
        let name = guest.name.clone();
        let session_id = self.inner.session_id.clone();
        if !approved {
            self.send(TogetherMessage::JoinDecision(JoinDecision {
                session_id,
                participant_id: participant_id.to_owned(),
                approved: false,
            }))
            .await;
            guest.pending = false;
            return;
        }
        guest.pending = false;
        drop(guests);
        self.send(TogetherMessage::JoinDecision(JoinDecision {
            session_id,
            participant_id: participant_id.to_owned(),
            approved: true,
        }))
        .await;
        self.emit(TogetherServerEvent::ParticipantJoined {
            participant: TogetherParticipant {
                id: participant_id.to_owned(),
                name,
                is_host: false,
                is_pending: false,
                is_connected: true,
            },
        });
        self.rebuild_participants_snapshot().await;
    }

    /// Kick a guest (`TogetherOnlineHost.kickParticipant`).
    /// No-op when the participant is unknown.
    pub async fn kick_participant(&self, participant_id: &str, reason: Option<&str>) {
        if !self.inner.guests.lock().await.contains_key(participant_id) {
            return;
        }
        self.send(TogetherMessage::Kick(KickParticipant {
            session_id: self.inner.session_id.clone(),
            participant_id: participant_id.to_owned(),
            reason: reason.map(str::to_owned),
        }))
        .await;
    }

    /// Ban a guest (`TogetherOnlineHost.banParticipant`).
    /// No-op when the participant is unknown.
    pub async fn ban_participant(&self, participant_id: &str, reason: Option<&str>) {
        if !self.inner.guests.lock().await.contains_key(participant_id) {
            return;
        }
        self.send(TogetherMessage::Ban(BanParticipant {
            session_id: self.inner.session_id.clone(),
            participant_id: participant_id.to_owned(),
            reason: reason.map(str::to_owned),
        }))
        .await;
    }

    /// Ask the relay to move the host role
    /// (`TogetherOnlineHost.transferHostOwnership`).
    /// No-op when the participant is unknown or still pending.
    pub async fn transfer_host_ownership(&self, participant_id: &str) {
        let known = self
            .inner
            .guests
            .lock()
            .await
            .get(participant_id)
            .is_some_and(|g| !g.pending);
        if !known {
            return;
        }
        self.send(TogetherMessage::HostTransfer(HostTransfer {
            session_id: self.inner.session_id.clone(),
            participant_id: participant_id.to_owned(),
        }))
        .await;
    }

    /// Broadcast a room state to the relay
    /// (`TogetherOnlineHost.broadcastRoomState`).
    pub async fn broadcast_room_state(&self, state: &TogetherRoomState) {
        let settings = *self.inner.settings.lock().await;
        let authority = self.inner.authority.lock().await.clone();
        let active_host_id = authority
            .clone()
            .unwrap_or_else(|| self.inner.host_id.clone());
        self.rebuild_participants_snapshot().await;
        let participants = self.inner.last_participants.lock().await.clone();
        let room_state = TogetherRoomState {
            host_id: active_host_id,
            settings,
            participants,
            ..state.clone()
        };
        self.send(TogetherMessage::RoomState(RoomStateMessage {
            state: room_state,
        }))
        .await;
    }

    async fn rebuild_participants_snapshot(&self) {
        let authority = self.inner.authority.lock().await.clone();
        let active_host_id = authority
            .clone()
            .unwrap_or_else(|| self.inner.host_id.clone());
        let host = TogetherParticipant {
            id: self.inner.host_id.clone(),
            name: self.inner.host_display_name.clone(),
            is_host: active_host_id == self.inner.host_id,
            is_pending: false,
            is_connected: true,
        };
        let guests = self.inner.guests.lock().await;
        let mut guest_list: Vec<Guest> = guests.values().cloned().collect();
        guest_list.sort_by_key(|a| a.name.to_lowercase());
        let mut list = vec![host];
        for guest in guest_list {
            list.push(TogetherParticipant {
                id: guest.participant_id.clone(),
                name: guest.name.clone(),
                is_host: guest.participant_id == active_host_id,
                is_pending: guest.pending,
                is_connected: true,
            });
        }
        *self.inner.last_participants.lock().await = list;
    }

    fn emit(&self, event: TogetherServerEvent) {
        let _ = self.inner.events.send(event);
    }

    /// Send a message on the current connection, if any.
    /// Best-effort, like Kotlin's `session?.send(...)` inside
    /// `runCatching`: a missing or closed connection is a silent
    /// no-op, not an error.
    async fn send(&self, message: TogetherMessage) {
        let tx = self.inner.out_tx.lock().await.clone();
        if let Some(tx) = tx {
            if let Ok(frame) = text_frame(&message) {
                let _ = tx.send(frame);
            }
        }
    }
}

/// Run loop of the online host (`TogetherOnlineHost.runLoop`).
///
/// Sends the hello, then dispatches relay messages. On exit the
/// guest list is forgotten and `Error("Disconnected")` is emitted —
/// including after a manual `disconnect()` (Kotlin's `finally`
/// block runs on cancellation too; the shell ignores it while
/// idle).
async fn run_online_loop(host: TogetherOnlineHost, stream: WsStream, hello: ClientHello) {
    let (mut sink, mut incoming) = stream.split();
    if let Ok(frame) = text_frame(&TogetherMessage::ClientHello(hello)) {
        if sink.send(frame).await.is_err() {
            finish_online_loop(&host).await;
            return;
        }
    }
    let (tx, mut rx) = mpsc::unbounded_channel::<Message>();
    *host.inner.out_tx.lock().await = Some(tx);

    let mut ping_ticker = tokio::time::interval(PING_INTERVAL);
    ping_ticker.tick().await; // skip the immediate first tick
    loop {
        tokio::select! {
            Some(msg) = rx.recv() => {
                let is_close = matches!(msg, Message::Close(_));
                if sink.send(msg).await.is_err() {
                    break;
                }
                if is_close {
                    break;
                }
            }
            _ = ping_ticker.tick() => {
                if sink.send(Message::Ping(Vec::new().into())).await.is_err() {
                    break;
                }
            }
            frame = incoming.next() => {
                match frame {
                    Some(Ok(Message::Text(text))) => {
                        handle_online_text(&host, &text).await;
                    }
                    Some(Ok(Message::Close(_))) => break,
                    Some(Ok(_)) => continue,
                    Some(Err(_)) => break,
                    None => break,
                }
            }
        }
    }
    let _ = sink.close().await;
    finish_online_loop(&host).await;
}

async fn finish_online_loop(host: &TogetherOnlineHost) {
    *host.inner.out_tx.lock().await = None;
    *host.inner.host_participant_id.lock().await = None;
    *host.inner.authority.lock().await = None;
    host.inner.guests.lock().await.clear();
    *host.inner.last_participants.lock().await = Vec::new();
    host.emit(TogetherServerEvent::Error {
        message: "Disconnected".to_owned(),
    });
}

async fn handle_online_text(host: &TogetherOnlineHost, text: &str) {
    let message = match decode_message(text) {
        Ok(message) => message,
        Err(err) => {
            host.emit(TogetherServerEvent::Error {
                message: format!("Failed to decode message: {err}"),
            });
            return;
        }
    };
    let session_id = &host.inner.session_id;
    match message {
        TogetherMessage::ServerWelcome(welcome) => {
            if welcome.session_id == *session_id {
                *host.inner.host_participant_id.lock().await = Some(welcome.participant_id.clone());
                *host.inner.settings.lock().await = welcome.settings;
                // The local host is the authority from here on
                // (`authorityParticipantId = hostId`).
                *host.inner.authority.lock().await = Some(host.inner.host_id.clone());
            }
        }
        TogetherMessage::JoinRequest(request) => {
            if request.session_id == *session_id {
                let participant = TogetherParticipant {
                    is_host: false,
                    is_connected: true,
                    is_pending: true,
                    ..request.participant.clone()
                };
                host.inner.guests.lock().await.insert(
                    participant.id.clone(),
                    Guest {
                        participant_id: participant.id.clone(),
                        name: participant.name.clone(),
                        pending: true,
                    },
                );
                host.rebuild_participants_snapshot().await;
                host.emit(TogetherServerEvent::JoinRequested { participant });
            }
        }
        TogetherMessage::ParticipantJoined(joined) => {
            if joined.session_id == *session_id {
                let participant = TogetherParticipant {
                    is_host: false,
                    is_connected: true,
                    is_pending: false,
                    ..joined.participant.clone()
                };
                host.inner.guests.lock().await.insert(
                    participant.id.clone(),
                    Guest {
                        participant_id: participant.id.clone(),
                        name: participant.name.clone(),
                        pending: false,
                    },
                );
                host.rebuild_participants_snapshot().await;
                host.emit(TogetherServerEvent::ParticipantJoined { participant });
            }
        }
        TogetherMessage::ParticipantLeft(left) => {
            if left.session_id == *session_id {
                host.inner.guests.lock().await.remove(&left.participant_id);
                if host.inner.authority.lock().await.as_deref()
                    == Some(left.participant_id.as_str())
                {
                    *host.inner.authority.lock().await = Some(host.inner.host_id.clone());
                }
                host.rebuild_participants_snapshot().await;
                host.emit(TogetherServerEvent::ParticipantLeft {
                    participant_id: left.participant_id,
                    reason: left.reason,
                });
            }
        }
        TogetherMessage::RoomState(msg) => {
            if msg.state.session_id == *session_id {
                host.emit(TogetherServerEvent::RoomStateReceived { state: msg.state });
            }
        }
        TogetherMessage::HostTransferred(transfer) => {
            if transfer.session_id == *session_id {
                *host.inner.authority.lock().await = Some(transfer.participant_id.clone());
                host.rebuild_participants_snapshot().await;
                host.emit(TogetherServerEvent::HostTransferred {
                    participant_id: transfer.participant_id,
                });
            }
        }
        TogetherMessage::ControlRequest(request) => {
            if request.session_id == *session_id {
                host.emit(TogetherServerEvent::ControlRequested { request });
            }
        }
        TogetherMessage::AddTrackRequest(request) => {
            if request.session_id == *session_id {
                host.emit(TogetherServerEvent::AddTrackRequested { request });
            }
        }
        TogetherMessage::ServerError(error) => {
            host.emit(TogetherServerEvent::Error {
                message: error.message,
            });
        }
        _ => {}
    }
}
