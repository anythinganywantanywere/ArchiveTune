// SPDX-License-Identifier: GPL-3.0-only
//! LAN/remote guest client — port of `TogetherClient.kt`.
//!
//! The client connects to a LAN server (via [`crate::link::TogetherJoinInfo`])
//! or to a remote relay URL (online join), sends a `ClientHello`,
//! then dispatches incoming messages as [`TogetherClientEvent`]s.
//! The shell owns the player and the clock: it feeds
//! [`TogetherClientEvent::HeartbeatPong`] into
//! [`crate::clock::TogetherClock`] and applies
//! [`TogetherClientEvent::RoomState`] through
//! [`crate::sync`] (like `MusicService.applyRemoteRoomState`).
//!
//! Deliberate deviations (documented, not silent):
//! - Events are delivered on a bounded `tokio::sync::mpsc` channel
//!   (capacity 64, mirroring Kotlin's `extraBufferCapacity = 64`);
//!   `try_send` drops an event when the buffer is full, exactly like
//!   Kotlin's `tryEmit`.
//! - Connection-failure messages are derived from the error
//!   kind/message instead of the exception type (see
//!   [`crate::ws::connection_failure_message`]).
//! - Ping frames are sent every 25 s from the loop task (Ktor's
//!   `pingIntervalMillis`); pong replies are automatic in
//!   tungstenite on both ends.

use std::sync::Arc;

use futures_util::{SinkExt, StreamExt};
use tokio::sync::{mpsc, Mutex};
use tokio::task::JoinHandle;
use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::protocol::{CloseFrame, Message};
use uuid::Uuid;

use crate::error::{Result, TogetherError};
use crate::json::decode_message;
use crate::link::TogetherJoinInfo;
use crate::messages::{
    AddTrackMode, AddTrackRequest, ClientHello, ControlAction, ControlRequest, HeartbeatPing,
    HeartbeatPong, HostTransfer, RoomStateMessage, TogetherMessage, TOGETHER_PROTOCOL_VERSION,
};
use crate::models::{TogetherRoomState, TogetherTrack};
use crate::time::monotonic_ms;
use crate::ws::{
    alternate_scheme, connect_ws, connection_failure_message, text_frame, WsStream, PING_INTERVAL,
};

/// Client-side events (`TogetherClientEvent`).
#[derive(Clone, Debug, PartialEq)]
pub enum TogetherClientEvent {
    /// Server accepted the hello.
    Welcome {
        /// The welcome message.
        welcome: crate::messages::ServerWelcome,
    },
    /// Host broadcast a room state.
    RoomState {
        /// The room state.
        state: TogetherRoomState,
    },
    /// Host answered a pending join.
    JoinDecision {
        /// The decision.
        decision: crate::messages::JoinDecision,
    },
    /// Host role moved.
    HostTransferred {
        /// The transfer.
        transfer: crate::messages::HostTransferred,
    },
    /// The authority asks this client to apply a control action
    /// (only when this client is the authority).
    ControlRequested {
        /// The request.
        request: ControlRequest,
    },
    /// The authority asks this client to add a track (only when
    /// this client is the authority).
    AddTrackRequested {
        /// The request.
        request: AddTrackRequest,
    },
    /// The server reported an issue (e.g. invalid session).
    ServerIssue {
        /// Message.
        message: String,
        /// Machine-readable code, when present.
        code: Option<String>,
    },
    /// Something failed (decode error, connection loop failure,
    /// kick/ban with the reason as the message).
    Error {
        /// Message.
        message: String,
    },
    /// Clock-sync pong, with the local receipt time.
    HeartbeatPong {
        /// The pong.
        pong: HeartbeatPong,
        /// Local `elapsedRealtime` when the pong arrived.
        received_at_elapsed_realtime_ms: i64,
    },
    /// The connection ended.
    Disconnected,
}

/// Client state (`TogetherClientState`).
#[derive(Clone, Debug, PartialEq)]
pub enum TogetherClientState {
    /// Not connected.
    Idle,
    /// Connecting to a LAN server.
    Connecting {
        /// Join info being used.
        join_info: TogetherJoinInfo,
    },
    /// Connected to a LAN server.
    Connected {
        /// Join info in use.
        session: TogetherJoinInfo,
    },
    /// Connecting to a remote relay.
    ConnectingRemote {
        /// WebSocket URL.
        ws_url: String,
        /// Session id.
        session_id: String,
    },
    /// Connected to a remote relay.
    ConnectedRemote {
        /// WebSocket URL in use.
        ws_url: String,
        /// Session id.
        session_id: String,
    },
}

struct Connection {
    task: JoinHandle<()>,
    tx: mpsc::UnboundedSender<Message>,
}

struct ClientInner {
    client_id: String,
    bearer_token: Option<String>,
    state: Mutex<TogetherClientState>,
    events: mpsc::Sender<TogetherClientEvent>,
    connection: Mutex<Option<Connection>>,
    self_participant_id: Mutex<Option<String>>,
}

/// The together guest client (`TogetherClient`).
///
/// Cheap to clone (all state is behind an `Arc`).
#[derive(Clone)]
pub struct TogetherClient {
    inner: Arc<ClientInner>,
}

impl TogetherClient {
    /// Create a client (not yet connected).
    ///
    /// `client_id` defaults to a fresh UUID when `None` or blank
    /// (Kotlin: `UUID.randomUUID()`, trimmed, max 64 chars).
    /// `bearer_token` is sent as `Authorization: Bearer <token>` and
    /// comes from the runtime config — never hardcoded.
    ///
    /// Returns the client plus the receiver for
    /// [`TogetherClientEvent`]s.
    #[must_use]
    pub fn new(
        client_id: Option<&str>,
        bearer_token: Option<&str>,
    ) -> (Self, mpsc::Receiver<TogetherClientEvent>) {
        let (events, rx) = mpsc::channel(64);
        let client_id = client_id
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map_or_else(
                || Uuid::new_v4().to_string(),
                |id| id.chars().take(64).collect(),
            );
        let client = Self {
            inner: Arc::new(ClientInner {
                client_id,
                bearer_token: bearer_token
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .map(str::to_owned),
                state: Mutex::new(TogetherClientState::Idle),
                events,
                connection: Mutex::new(None),
                self_participant_id: Mutex::new(None),
            }),
        };
        (client, rx)
    }

    /// Current state.
    pub async fn state(&self) -> TogetherClientState {
        self.inner.state.lock().await.clone()
    }

    /// Own participant id, once the server welcomed this client.
    pub async fn self_participant_id(&self) -> Option<String> {
        self.inner.self_participant_id.lock().await.clone()
    }

    /// Connect to a LAN server (`TogetherClient.connect(joinInfo)`).
    ///
    /// Tries `ws://host:port/together` first, then the alternate
    /// `wss://` scheme, like Kotlin. The hello is sent immediately
    /// after the handshake; the state becomes `Connected` before
    /// the loop starts. On total failure an
    /// [`TogetherClientEvent::Error`] is emitted and the state
    /// returns to `Idle`.
    pub async fn connect(&self, join_info: TogetherJoinInfo, display_name: &str) {
        self.disconnect().await;
        *self.inner.state.lock().await = TogetherClientState::Connecting {
            join_info: join_info.clone(),
        };

        let ws_url = join_info.to_websocket_url();
        let mut urls = vec![ws_url.clone()];
        if let Some(alt) = alternate_scheme(&ws_url) {
            urls.push(alt);
        }

        let mut last_error: Option<TogetherError> = None;
        for candidate in urls {
            match connect_ws(&candidate, self.inner.bearer_token.as_deref()).await {
                Ok(stream) => {
                    let hello = ClientHello {
                        protocol_version: TOGETHER_PROTOCOL_VERSION,
                        session_id: join_info.session_id.clone(),
                        session_key: join_info.session_key.clone(),
                        client_id: self.inner.client_id.clone(),
                        display_name: display_name.trim().to_owned(),
                    };
                    let this = self.clone();
                    let session_id = join_info.session_id.clone();
                    let join_info_for_state = join_info.clone();
                    let (conn, joined) =
                        spawn_loop(this, stream, hello, session_id, move |state| {
                            *state = TogetherClientState::Connected {
                                session: join_info_for_state.clone(),
                            };
                        })
                        .await;
                    match joined {
                        Ok(()) => {
                            *self.inner.connection.lock().await = Some(conn);
                            return;
                        }
                        Err(err) => {
                            last_error = Some(err);
                        }
                    }
                }
                Err(err) => last_error = Some(err),
            }
        }

        let err = last_error.unwrap_or(TogetherError::Cancelled);
        self.emit(TogetherClientEvent::Error {
            message: connection_failure_message(&err),
        })
        .await;
        *self.inner.state.lock().await = TogetherClientState::Idle;
    }

    /// Connect to a remote relay URL (`TogetherClient.connect(wsUrl,
    /// ...)`).
    ///
    /// Same fallback and error handling as [`Self::connect`]; the
    /// display name falls back to `"Guest"` when blank.
    pub async fn connect_remote(
        &self,
        ws_url: &str,
        session_id: &str,
        session_key: &str,
        display_name: &str,
    ) {
        self.disconnect().await;
        let ws_url = ws_url.trim().to_owned();
        *self.inner.state.lock().await = TogetherClientState::ConnectingRemote {
            ws_url: ws_url.clone(),
            session_id: session_id.to_owned(),
        };

        let urls = {
            let mut urls = vec![ws_url.clone()];
            if let Some(alt) = alternate_scheme(&ws_url) {
                urls.push(alt);
            }
            urls
        };

        let mut last_error: Option<TogetherError> = None;
        for candidate in urls {
            match connect_ws(&candidate, self.inner.bearer_token.as_deref()).await {
                Ok(stream) => {
                    let display_name = display_name.trim();
                    let hello = ClientHello {
                        protocol_version: TOGETHER_PROTOCOL_VERSION,
                        session_id: session_id.to_owned(),
                        session_key: session_key.to_owned(),
                        client_id: self.inner.client_id.clone(),
                        display_name: if display_name.is_empty() {
                            "Guest".to_owned()
                        } else {
                            display_name.to_owned()
                        },
                    };
                    let this = self.clone();
                    let session_id = session_id.to_owned();
                    let candidate_url = candidate.clone();
                    let session_id_for_state = session_id.clone();
                    let (conn, joined) =
                        spawn_loop(this, stream, hello, session_id, move |state| {
                            *state = TogetherClientState::ConnectedRemote {
                                ws_url: candidate_url.clone(),
                                session_id: session_id_for_state.clone(),
                            };
                        })
                        .await;
                    match joined {
                        Ok(()) => {
                            *self.inner.connection.lock().await = Some(conn);
                            return;
                        }
                        Err(err) => {
                            last_error = Some(err);
                        }
                    }
                }
                Err(err) => last_error = Some(err),
            }
        }

        let err = last_error.unwrap_or(TogetherError::Cancelled);
        self.emit(TogetherClientEvent::Error {
            message: connection_failure_message(&err),
        })
        .await;
        *self.inner.state.lock().await = TogetherClientState::Idle;
    }

    /// Disconnect (`TogetherClient.disconnect`): stop the loop, close
    /// the socket, forget the participant id, back to `Idle`.
    ///
    /// Like Kotlin, a disconnect emits `Disconnected` (the loop's
    /// `finally` block runs on cancellation too); the shell ignores
    /// it while idle.
    pub async fn disconnect(&self) {
        let conn = self.inner.connection.lock().await.take();
        if let Some(conn) = conn {
            conn.task.abort();
            let _ = conn.tx.send(Message::Close(Some(CloseFrame {
                code: CloseCode::Normal,
                reason: "Disconnect".into(),
            })));
            let _ = conn.task.await;
            self.emit(TogetherClientEvent::Disconnected).await;
        }
        *self.inner.self_participant_id.lock().await = None;
        *self.inner.state.lock().await = TogetherClientState::Idle;
    }

    /// Ask the authority for a playback control action
    /// (`TogetherClient.requestControl`). No-op when not connected.
    pub async fn request_control(&self, session_id: &str, action: ControlAction) {
        let Some(pid) = self.inner.self_participant_id.lock().await.clone() else {
            return;
        };
        self.send(TogetherMessage::ControlRequest(ControlRequest {
            session_id: session_id.to_owned(),
            participant_id: pid,
            action,
        }))
        .await;
    }

    /// Ask the authority to add a track (`TogetherClient.requestAddTrack`).
    /// No-op when not connected.
    pub async fn request_add_track(
        &self,
        session_id: &str,
        track: TogetherTrack,
        mode: AddTrackMode,
    ) {
        let Some(pid) = self.inner.self_participant_id.lock().await.clone() else {
            return;
        };
        self.send(TogetherMessage::AddTrackRequest(AddTrackRequest {
            session_id: session_id.to_owned(),
            participant_id: pid,
            track,
            mode,
        }))
        .await;
    }

    /// Send a room state to the server (`TogetherClient.sendRoomState`).
    /// Used by the authority when it is connected as a guest of its
    /// own session (host transfer).
    pub async fn send_room_state(&self, state: TogetherRoomState) {
        self.send(TogetherMessage::RoomState(RoomStateMessage { state }))
            .await;
    }

    /// Ask the server to move the host role
    /// (`TogetherClient.transferHostOwnership`).
    pub async fn transfer_host_ownership(&self, session_id: &str, participant_id: &str) {
        self.send(TogetherMessage::HostTransfer(HostTransfer {
            session_id: session_id.to_owned(),
            participant_id: participant_id.to_owned(),
        }))
        .await;
    }

    /// Send a clock-sync ping (`TogetherClient.sendHeartbeat`).
    pub async fn send_heartbeat(
        &self,
        session_id: &str,
        ping_id: i64,
        client_elapsed_realtime_ms: i64,
    ) {
        self.send(TogetherMessage::HeartbeatPing(HeartbeatPing {
            session_id: session_id.to_owned(),
            ping_id,
            client_elapsed_realtime_ms,
        }))
        .await;
    }

    /// Send a message on the current connection, if any.
    async fn send(&self, message: TogetherMessage) {
        let conn = self.inner.connection.lock().await;
        let Some(conn) = conn.as_ref() else {
            return;
        };
        if let Ok(frame) = text_frame(&message) {
            let _ = conn.tx.send(frame);
        }
    }

    async fn emit(&self, event: TogetherClientEvent) {
        // Bounded channel: drops when full, like Kotlin's `tryEmit`.
        let _ = self.inner.events.try_send(event);
    }
}

/// Split a connected stream into a writer half (driven by the
/// outbound channel) and a reader loop task. Sends the hello, sets
/// the state via `on_connected`, and returns the connection handle
/// plus the hello-send result.
#[allow(clippy::too_many_arguments)]
async fn spawn_loop(
    client: TogetherClient,
    stream: WsStream,
    hello: ClientHello,
    session_id: String,
    on_connected: impl FnOnce(&mut TogetherClientState) + Send + 'static,
) -> (Connection, Result<()>) {
    let (mut sink, mut incoming) = stream.split();
    if let Ok(frame) = text_frame(&TogetherMessage::ClientHello(hello)) {
        if sink.send(frame).await.is_err() {
            return (
                Connection {
                    task: tokio::spawn(async {}),
                    tx: mpsc::unbounded_channel().0,
                },
                Err(TogetherError::WebSocket("failed to send hello".to_owned())),
            );
        }
    }
    {
        let mut state = client.inner.state.lock().await;
        on_connected(&mut state);
    }
    let (tx, mut rx) = mpsc::unbounded_channel::<Message>();
    let task_client = client.clone();
    let task = tokio::spawn(async move {
        let mut ping_ticker = tokio::time::interval(PING_INTERVAL);
        // Skip the immediate first tick (Ktor pings after the interval).
        ping_ticker.tick().await;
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
                            if run_loop_step(&task_client, &session_id, &text).await {
                                break;
                            }
                        }
                        Some(Ok(Message::Close(_))) => break,
                        Some(Ok(_)) => continue,
                        Some(Err(_)) => break,
                        None => break,
                    }
                }
            }
        }
        task_client.emit(TogetherClientEvent::Disconnected).await;
        *task_client.inner.state.lock().await = TogetherClientState::Idle;
        let _ = sink.close().await;
    });
    (Connection { task, tx }, Ok(()))
}

/// Handle one incoming text frame. Returns `true` when the loop must
/// stop (kicked / banned).
async fn run_loop_step(client: &TogetherClient, session_id: &str, text: &str) -> bool {
    let message = match decode_message(text) {
        Ok(message) => message,
        Err(err) => {
            client
                .emit(TogetherClientEvent::Error {
                    message: format!("Failed to decode message: {err}"),
                })
                .await;
            return false;
        }
    };
    match message {
        TogetherMessage::ServerWelcome(welcome) => {
            if welcome.session_id == session_id {
                *client.inner.self_participant_id.lock().await =
                    Some(welcome.participant_id.clone());
                client.emit(TogetherClientEvent::Welcome { welcome }).await;
            }
        }
        TogetherMessage::RoomState(msg) => {
            if msg.state.session_id == session_id {
                client
                    .emit(TogetherClientEvent::RoomState { state: msg.state })
                    .await;
            }
        }
        TogetherMessage::JoinDecision(decision) => {
            let self_id = client.inner.self_participant_id.lock().await.clone();
            if decision.session_id == session_id && Some(decision.participant_id.clone()) == self_id
            {
                client
                    .emit(TogetherClientEvent::JoinDecision { decision })
                    .await;
            }
        }
        TogetherMessage::HostTransferred(transfer) => {
            if transfer.session_id == session_id {
                client
                    .emit(TogetherClientEvent::HostTransferred { transfer })
                    .await;
            }
        }
        TogetherMessage::Kick(kick) => {
            let self_id = client.inner.self_participant_id.lock().await.clone();
            if kick.session_id == session_id && Some(kick.participant_id.clone()) == self_id {
                let detail = kick
                    .reason
                    .as_deref()
                    .map(str::trim)
                    .filter(|r| !r.is_empty())
                    .unwrap_or("Kicked");
                client
                    .emit(TogetherClientEvent::Error {
                        message: detail.to_owned(),
                    })
                    .await;
                return true;
            }
        }
        TogetherMessage::Ban(ban) => {
            let self_id = client.inner.self_participant_id.lock().await.clone();
            if ban.session_id == session_id && Some(ban.participant_id.clone()) == self_id {
                let detail = ban
                    .reason
                    .as_deref()
                    .map(str::trim)
                    .filter(|r| !r.is_empty())
                    .unwrap_or("Banned");
                client
                    .emit(TogetherClientEvent::Error {
                        message: detail.to_owned(),
                    })
                    .await;
                return true;
            }
        }
        TogetherMessage::HeartbeatPong(pong) => {
            if pong.session_id == session_id {
                client
                    .emit(TogetherClientEvent::HeartbeatPong {
                        pong,
                        received_at_elapsed_realtime_ms: monotonic_ms(),
                    })
                    .await;
            }
        }
        TogetherMessage::ControlRequest(request) => {
            if request.session_id == session_id {
                client
                    .emit(TogetherClientEvent::ControlRequested { request })
                    .await;
            }
        }
        TogetherMessage::AddTrackRequest(request) => {
            if request.session_id == session_id {
                client
                    .emit(TogetherClientEvent::AddTrackRequested { request })
                    .await;
            }
        }
        TogetherMessage::ServerError(error) => {
            client
                .emit(TogetherClientEvent::ServerIssue {
                    message: error.message,
                    code: error.code,
                })
                .await;
        }
        _ => {}
    }
    false
}
