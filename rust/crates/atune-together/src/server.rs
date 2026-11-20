// SPDX-License-Identifier: GPL-3.0-only
//! LAN server — port of `TogetherServer.kt`.
//!
//! The Kotlin server is a Ktor CIO embedded server on `0.0.0.0`
//! (LAN guests connect via the device's LAN IP from the join link);
//! the Rust port is a tokio-tungstenite server on the same address
//! and path (`/together`), with the same handshake, validation,
//! pending-approval, authority-forwarding and broadcast rules.
//!
//! The server is deliberately dumb about playback: it owns the room
//! (participants, settings, authority) and forwards messages, but
//! the shell owns the player. The shell drives it by calling
//! [`TogetherServer::broadcast_room_state`] every
//! [`crate::sync::BROADCAST_INTERVAL_MS`] with the state it builds
//! from the player (like `MusicService`'s broadcast loop) and by
//! reacting to [`TogetherServerEvent`]s.
//!
//! Deliberate deviations (documented, not silent):
//! - Events are delivered on an unbounded `tokio::sync::mpsc`
//!   channel instead of Kotlin's direct `onEvent` callback, so the
//!   shell cannot block the connection tasks. Nothing is dropped.
//! - The first frame must arrive within 15 s (same as the client's
//!   connect timeout). Kotlin's Ktor server has no explicit
//!   handshake timeout; a half-open connection would otherwise hold
//!   a slot forever.
//! - `approve_participant` / `transfer_host_ownership` return
//!   `bool` (handled or not) instead of Kotlin's silent `Unit`.
//! - Sorting participants by name uses Rust's Unicode lowercase;
//!   Kotlin's `String.lowercase()` uses the default locale. For
//!   ASCII names the order is identical.
//! - The rejected-guest double `ParticipantLeft`: Kotlin emits
//!   `ParticipantLeft("Not approved")` from `approveParticipant`
//!   *and* `ParticipantLeft("Disconnected")` from the connection's
//!   `finally` block. This port replicates both, in the same order.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, Mutex, Notify};
use tokio::task::JoinHandle;
use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::protocol::{CloseFrame, Message};
use uuid::Uuid;

use crate::error::Result;
use crate::json::decode_message;
use crate::messages::{
    AddTrackRequest, ControlRequest, HeartbeatPong, JoinDecision, RoomStateMessage, ServerError,
    ServerRole, ServerWelcome, TogetherMessage, TOGETHER_PROTOCOL_VERSION,
};
use crate::models::{TogetherParticipant, TogetherRoomSettings, TogetherRoomState};
use crate::time::monotonic_ms;
use crate::ws::text_frame;

/// First frame (the `ClientHello`) must arrive within this long.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);

/// Participant id of the local host (`TogetherServer` default and
/// `MusicService.togetherHostId`).
pub const HOST_PARTICIPANT_ID: &str = "host";

/// Server-side events (`TogetherServerEvent`).
///
/// Kotlin's `Error` also carries the `Throwable`; only the message
/// is kept here.
#[derive(Clone, Debug, PartialEq)]
pub enum TogetherServerEvent {
    /// A guest connected and waits for host approval.
    JoinRequested {
        /// The waiting participant.
        participant: TogetherParticipant,
    },
    /// A participant joined (approved or no approval required).
    ParticipantJoined {
        /// The participant that joined.
        participant: TogetherParticipant,
    },
    /// A participant left or was rejected.
    ParticipantLeft {
        /// Participant id.
        participant_id: String,
        /// Reason (`"Disconnected"`, `"Not approved"`, ...).
        reason: Option<String>,
    },
    /// A guest asked for a playback control action and there is no
    /// authority to forward it to (the shell applies it).
    ControlRequested {
        /// The request.
        request: ControlRequest,
    },
    /// A guest asked to add a track and there is no authority to
    /// forward it to (the shell applies it).
    AddTrackRequested {
        /// The request.
        request: AddTrackRequest,
    },
    /// The authority sent a room state (the shell applies it when
    /// the authority is not the local host).
    RoomStateReceived {
        /// The received state (with `host_id` set to the sender).
        state: TogetherRoomState,
    },
    /// The host role moved to another participant.
    HostTransferred {
        /// Participant id that is now the authority.
        participant_id: String,
    },
    /// Something failed (decode error, client loop failure, ...).
    Error {
        /// Message.
        message: String,
    },
}

struct ClientState {
    participant_id: String,
    name: String,
    pending: Mutex<bool>,
    tx: mpsc::UnboundedSender<Message>,
}

struct ServerInner {
    session_id: String,
    session_key: String,
    host_display_name: String,
    settings: Mutex<TogetherRoomSettings>,
    authority: Mutex<Option<String>>,
    clients: Mutex<HashMap<String, Arc<ClientState>>>,
    last_participants: Mutex<Vec<TogetherParticipant>>,
    events: mpsc::UnboundedSender<TogetherServerEvent>,
    accept_task: Mutex<Option<JoinHandle<()>>>,
    shutdown: Notify,
    local_addr: Mutex<Option<SocketAddr>>,
}

/// The LAN together server (`TogetherServer`).
///
/// Cheap to clone (all state is behind an `Arc`); the shell keeps
/// one instance per hosted session.
#[derive(Clone)]
pub struct TogetherServer {
    inner: Arc<ServerInner>,
}

impl TogetherServer {
    /// Create a server (not yet listening).
    ///
    /// Returns the server plus the receiver for
    /// [`TogetherServerEvent`]s.
    #[must_use]
    pub fn new(
        session_id: &str,
        session_key: &str,
        host_display_name: &str,
        initial_settings: TogetherRoomSettings,
    ) -> (Self, mpsc::UnboundedReceiver<TogetherServerEvent>) {
        let (events, rx) = mpsc::unbounded_channel();
        let server = Self {
            inner: Arc::new(ServerInner {
                session_id: session_id.to_owned(),
                session_key: session_key.to_owned(),
                host_display_name: host_display_name.to_owned(),
                settings: Mutex::new(initial_settings),
                authority: Mutex::new(None),
                clients: Mutex::new(HashMap::new()),
                last_participants: Mutex::new(Vec::new()),
                events,
                accept_task: Mutex::new(None),
                shutdown: Notify::new(),
                local_addr: Mutex::new(None),
            }),
        };
        (server, rx)
    }

    /// Start listening (`TogetherServer.start`).
    ///
    /// Kotlin binds `0.0.0.0` (`embeddedServer(CIO, port = port, host
    /// = "0.0.0.0")` in `TogetherServer.kt`) — the shell passes
    /// `0.0.0.0:port`. Binding localhost would break LAN joins,
    /// because the join link carries the device's LAN IP. The bound
    /// address is returned (useful with port `0` in tests). Calling
    /// `start` twice is a no-op returning the current address.
    ///
    /// # Errors
    ///
    /// Returns [`TogetherError::Io`] when the socket cannot be bound.
    pub async fn start(&self, addr: SocketAddr) -> Result<SocketAddr> {
        let mut task = self.inner.accept_task.lock().await;
        if task.is_some() {
            return Ok(self.inner.local_addr.lock().await.unwrap_or(addr));
        }
        let listener = TcpListener::bind(addr).await?;
        let local = listener.local_addr()?;
        *self.inner.local_addr.lock().await = Some(local);
        let inner = Arc::clone(&self.inner);
        *task = Some(tokio::spawn(async move {
            accept_loop(inner, listener).await;
        }));
        Ok(local)
    }

    /// Stop the server (`TogetherServer.stop`): close every client
    /// with `"Session ended"`, stop accepting, forget the clients.
    pub async fn stop(&self) {
        let task = self.inner.accept_task.lock().await.take();
        let clients: Vec<Arc<ClientState>> =
            self.inner.clients.lock().await.values().cloned().collect();
        for client in clients {
            let _ = client.tx.send(Message::Close(Some(CloseFrame {
                code: CloseCode::Normal,
                reason: "Session ended".into(),
            })));
        }
        self.inner.shutdown.notify_waiters();
        if let Some(task) = task {
            task.abort();
            let _ = task.await;
        }
        self.inner.clients.lock().await.clear();
        *self.inner.local_addr.lock().await = None;
    }

    /// Address the server is listening on, if started.
    pub async fn local_addr(&self) -> Option<SocketAddr> {
        *self.inner.local_addr.lock().await
    }

    /// Last participant snapshot (`TogetherServer.currentParticipants`).
    pub async fn current_participants(&self) -> Vec<TogetherParticipant> {
        self.inner.last_participants.lock().await.clone()
    }

    /// Current settings (`TogetherServer.currentSettings`).
    pub async fn current_settings(&self) -> TogetherRoomSettings {
        *self.inner.settings.lock().await
    }

    /// Replace the room settings (`TogetherServer.updateSettings`).
    pub async fn update_settings(&self, new_settings: TogetherRoomSettings) {
        *self.inner.settings.lock().await = new_settings;
    }

    /// Move the host role to a participant
    /// (`TogetherServer.transferHostOwnership`).
    ///
    /// No-op (returns `false`) when the participant is unknown or
    /// still pending. On success the transfer is broadcast and a
    /// [`TogetherServerEvent::HostTransferred`] is emitted.
    pub async fn transfer_host_ownership(&self, participant_id: &str) -> bool {
        let target = self.inner.clients.lock().await.get(participant_id).cloned();
        let Some(target) = target else {
            return false;
        };
        if *target.pending.lock().await {
            return false;
        }
        *self.inner.authority.lock().await = Some(participant_id.to_owned());
        self.broadcast_host_transferred(participant_id).await;
        self.emit(TogetherServerEvent::HostTransferred {
            participant_id: participant_id.to_owned(),
        });
        true
    }

    /// Answer a pending join (`TogetherServer.approveParticipant`).
    ///
    /// No-op (returns `false`) when the participant is unknown or
    /// not pending. When rejected, the client gets a
    /// `JoinDecision(approved = false)`, is closed with
    /// `"Not approved"` and removed, and a `ParticipantLeft` with
    /// reason `"Not approved"` is emitted (the connection teardown
    /// then also emits `ParticipantLeft("Disconnected")`, exactly
    /// like Kotlin — see the module docs). When approved, the client
    /// gets `JoinDecision(approved = true)` and a
    /// `ParticipantJoined` is emitted.
    pub async fn approve_participant(&self, participant_id: &str, approved: bool) -> bool {
        let client = self.inner.clients.lock().await.get(participant_id).cloned();
        let Some(client) = client else {
            return false;
        };
        if !*client.pending.lock().await {
            return false;
        }

        if !approved {
            let _ = client.tx.send(
                text_frame(&TogetherMessage::JoinDecision(JoinDecision {
                    session_id: self.inner.session_id.clone(),
                    participant_id: participant_id.to_owned(),
                    approved: false,
                }))
                .unwrap_or_else(|_| Message::text("{}")),
            );
            let _ = client.tx.send(Message::Close(Some(CloseFrame {
                code: CloseCode::Normal,
                reason: "Not approved".into(),
            })));
            self.inner.clients.lock().await.remove(participant_id);
            self.emit(TogetherServerEvent::ParticipantLeft {
                participant_id: participant_id.to_owned(),
                reason: Some("Not approved".to_owned()),
            });
            return true;
        }

        *client.pending.lock().await = false;
        let _ = client.tx.send(
            text_frame(&TogetherMessage::JoinDecision(JoinDecision {
                session_id: self.inner.session_id.clone(),
                participant_id: participant_id.to_owned(),
                approved: true,
            }))
            .unwrap_or_else(|_| Message::text("{}")),
        );
        self.emit(TogetherServerEvent::ParticipantJoined {
            participant: TogetherParticipant {
                id: participant_id.to_owned(),
                name: client.name.clone(),
                is_host: false,
                is_pending: false,
                is_connected: true,
            },
        });
        true
    }

    /// Broadcast a room state to all connected clients
    /// (`TogetherServer.broadcastRoomState`).
    ///
    /// The participant list is rebuilt (host first, then guests
    /// sorted by lowercase name) and `host_id`/`settings` are
    /// forced to the server's current values. Pending clients get a
    /// scrubbed state (empty queue, not playing, position 0), so
    /// they cannot see the queue before approval.
    pub async fn broadcast_room_state(&self, state: &TogetherRoomState) {
        let settings = *self.inner.settings.lock().await;
        let authority = self.inner.authority.lock().await.clone();
        let active_host_id = authority
            .clone()
            .unwrap_or_else(|| HOST_PARTICIPANT_ID.to_owned());
        let host = TogetherParticipant {
            id: HOST_PARTICIPANT_ID.to_owned(),
            name: self.inner.host_display_name.clone(),
            is_host: active_host_id == HOST_PARTICIPANT_ID,
            is_pending: false,
            is_connected: true,
        };

        let clients = self.inner.clients.lock().await;
        let mut sorted: Vec<Arc<ClientState>> = clients.values().cloned().collect();
        sorted.sort_by_key(|a| a.name.to_lowercase());
        let mut participant_list = vec![host];
        for client in &sorted {
            participant_list.push(TogetherParticipant {
                id: client.participant_id.clone(),
                name: client.name.clone(),
                is_host: client.participant_id == active_host_id,
                is_pending: *client.pending.lock().await,
                is_connected: true,
            });
        }
        *self.inner.last_participants.lock().await = participant_list.clone();

        let base_state = TogetherRoomState {
            host_id: active_host_id,
            participants: participant_list,
            settings,
            ..state.clone()
        };
        for client in sorted {
            let pending = *client.pending.lock().await;
            let safe_state = if pending {
                TogetherRoomState {
                    queue: Vec::new(),
                    queue_hash: String::new(),
                    current_index: 0,
                    is_playing: false,
                    position_ms: 0,
                    ..base_state.clone()
                }
            } else {
                base_state.clone()
            };
            if let Ok(frame) = text_frame(&TogetherMessage::RoomState(RoomStateMessage {
                state: safe_state,
            })) {
                let _ = client.tx.send(frame);
            }
        }
    }

    fn emit(&self, event: TogetherServerEvent) {
        let _ = self.inner.events.send(event);
    }

    async fn broadcast_host_transferred(&self, participant_id: &str) {
        let frame = text_frame(&TogetherMessage::HostTransferred(
            crate::messages::HostTransferred {
                session_id: self.inner.session_id.clone(),
                participant_id: participant_id.to_owned(),
            },
        ));
        let Ok(frame) = frame else {
            return;
        };
        for client in self.inner.clients.lock().await.values() {
            let _ = client.tx.send(frame.clone());
        }
    }

    /// Forward a message to the authority, if there is one and it is
    /// not pending. Returns `false` when there is nobody to forward
    /// to (the caller then applies the request itself).
    async fn send_to_authority(&self, message: &TogetherMessage) -> bool {
        let authority = self.inner.authority.lock().await.clone();
        let Some(authority_id) = authority else {
            return false;
        };
        let Some(authority_client) = self.inner.clients.lock().await.get(&authority_id).cloned()
        else {
            return false;
        };
        if *authority_client.pending.lock().await {
            return false;
        }
        match text_frame(message) {
            Ok(frame) => authority_client.tx.send(frame).is_ok(),
            Err(_) => false,
        }
    }
}

async fn accept_loop(inner: Arc<ServerInner>, listener: TcpListener) {
    loop {
        tokio::select! {
            _ = inner.shutdown.notified() => break,
            accepted = listener.accept() => {
                match accepted {
                    Ok((stream, _)) => {
                        let inner = Arc::clone(&inner);
                        tokio::spawn(async move {
                            handle_connection(inner, stream).await;
                        });
                    }
                    Err(_) => continue,
                }
            }
        }
    }
}

// The 404 response type is dictated by tungstenite's
// `accept_hdr_async` callback signature; it cannot be shrunk.
#[allow(clippy::result_large_err)]
async fn handle_connection(inner: Arc<ServerInner>, stream: TcpStream) {
    let ws = match tokio_tungstenite::accept_hdr_async(
        stream,
        |req: &http::Request<()>, response: http::Response<()>| {
            if req.uri().path() == "/together" {
                Ok(response)
            } else {
                Err(http::Response::builder()
                    .status(404)
                    .body(Some(String::new()))
                    .unwrap_or_default())
            }
        },
    )
    .await
    {
        Ok(ws) => ws,
        Err(_) => return,
    };
    let (mut sink, mut incoming) = ws.split();

    // Handshake: the first frame must be a `ClientHello` text frame.
    let hello_text = match tokio::time::timeout(HANDSHAKE_TIMEOUT, incoming.next()).await {
        Ok(Some(Ok(Message::Text(text)))) => text.to_string(),
        _ => {
            close_sink(&mut sink, CloseCode::Policy, "Handshake required").await;
            return;
        }
    };
    let hello = match decode_message(&hello_text) {
        Ok(TogetherMessage::ClientHello(hello)) => hello,
        _ => {
            close_sink(&mut sink, CloseCode::Policy, "Handshake required").await;
            return;
        }
    };

    if hello.protocol_version != TOGETHER_PROTOCOL_VERSION {
        let _ = sink
            .send(
                text_frame(&TogetherMessage::ServerError(ServerError {
                    session_id: Some(hello.session_id.clone()),
                    message: "Unsupported protocol version".to_owned(),
                    code: None,
                }))
                .unwrap_or_else(|_| Message::text("{}")),
            )
            .await;
        close_sink(&mut sink, CloseCode::Policy, "Unsupported protocol").await;
        return;
    }

    if hello.session_id != inner.session_id || hello.session_key != inner.session_key {
        let _ = sink
            .send(
                text_frame(&TogetherMessage::ServerError(ServerError {
                    session_id: Some(hello.session_id.clone()),
                    message: "Invalid session".to_owned(),
                    code: None,
                }))
                .unwrap_or_else(|_| Message::text("{}")),
            )
            .await;
        close_sink(&mut sink, CloseCode::Policy, "Invalid session").await;
        return;
    }

    let participant_id = Uuid::new_v4().to_string();
    let is_pending = inner.settings.lock().await.require_host_approval_to_join;
    let display_name = hello.display_name.trim();
    let name = if display_name.is_empty() {
        "Guest".to_owned()
    } else {
        display_name.to_owned()
    };
    let (tx, mut rx) = mpsc::unbounded_channel::<Message>();
    let client = Arc::new(ClientState {
        participant_id: participant_id.clone(),
        name: name.clone(),
        pending: Mutex::new(is_pending),
        tx,
    });
    inner
        .clients
        .lock()
        .await
        .insert(participant_id.clone(), Arc::clone(&client));

    let welcome = ServerWelcome {
        protocol_version: TOGETHER_PROTOCOL_VERSION,
        session_id: inner.session_id.clone(),
        participant_id: participant_id.clone(),
        role: ServerRole::Guest,
        is_pending,
        settings: *inner.settings.lock().await,
    };
    if sink
        .send(
            text_frame(&TogetherMessage::ServerWelcome(welcome))
                .unwrap_or_else(|_| Message::text("{}")),
        )
        .await
        .is_err()
    {
        inner.clients.lock().await.remove(&participant_id);
        return;
    }

    let participant = TogetherParticipant {
        id: participant_id.clone(),
        name: name.clone(),
        is_host: false,
        is_pending,
        is_connected: true,
    };
    let _ = inner.events.send(if is_pending {
        TogetherServerEvent::JoinRequested {
            participant: participant.clone(),
        }
    } else {
        TogetherServerEvent::ParticipantJoined {
            participant: participant.clone(),
        }
    });

    let server = TogetherServer {
        inner: Arc::clone(&inner),
    };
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
            frame = incoming.next() => {
                match frame {
                    Some(Ok(Message::Text(text))) => {
                        if handle_text(&server, &client, &text, &mut sink).await {
                            break;
                        }
                    }
                    Some(Ok(Message::Close(_))) => break,
                    Some(Ok(_)) => continue,
                    Some(Err(_)) => break,
                    None => break,
                }
            }
            _ = inner.shutdown.notified() => break,
        }
    }

    // `finally` block of `TogetherServer.handleClient`: the client is
    // forgotten and a `ParticipantLeft("Disconnected")` is emitted
    // even when the client was already removed (e.g. rejected join).
    inner.clients.lock().await.remove(&participant_id);
    let _ = inner.events.send(TogetherServerEvent::ParticipantLeft {
        participant_id,
        reason: Some("Disconnected".to_owned()),
    });
    let _ = sink.close().await;
}

/// Handle one text frame from a client. Returns `true` when the
/// connection must close afterwards.
async fn handle_text(
    server: &TogetherServer,
    client: &Arc<ClientState>,
    text: &str,
    sink: &mut futures_util::stream::SplitSink<
        tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>,
        Message,
    >,
) -> bool {
    let message = match decode_message(text) {
        Ok(message) => message,
        Err(err) => {
            server.emit(TogetherServerEvent::Error {
                message: format!("Failed to decode message: {err}"),
            });
            return false;
        }
    };
    let session_id = &server.inner.session_id;
    let participant_id = &client.participant_id;

    match message {
        TogetherMessage::RoomState(msg) => {
            let is_authority =
                server.inner.authority.lock().await.as_deref() == Some(participant_id.as_str());
            if is_authority && msg.state.session_id == *session_id {
                let room_state = TogetherRoomState {
                    host_id: participant_id.clone(),
                    ..msg.state.clone()
                };
                server.broadcast_room_state(&room_state).await;
                server.emit(TogetherServerEvent::RoomStateReceived { state: room_state });
            }
        }
        TogetherMessage::HeartbeatPing(ping) => {
            let pong = HeartbeatPong {
                session_id: session_id.clone(),
                ping_id: ping.ping_id,
                client_elapsed_realtime_ms: ping.client_elapsed_realtime_ms,
                server_elapsed_realtime_ms: monotonic_ms(),
            };
            if sink
                .send(
                    text_frame(&TogetherMessage::HeartbeatPong(pong))
                        .unwrap_or_else(|_| Message::text("{}")),
                )
                .await
                .is_err()
            {
                return true;
            }
        }
        TogetherMessage::ControlRequest(request) => {
            if !*client.pending.lock().await
                && !server
                    .send_to_authority(&TogetherMessage::ControlRequest(request.clone()))
                    .await
            {
                server.emit(TogetherServerEvent::ControlRequested { request });
            }
        }
        TogetherMessage::AddTrackRequest(request) => {
            if !*client.pending.lock().await
                && !server
                    .send_to_authority(&TogetherMessage::AddTrackRequest(request.clone()))
                    .await
            {
                server.emit(TogetherServerEvent::AddTrackRequested { request });
            }
        }
        TogetherMessage::ClientLeave(leave) => {
            if leave.participant_id == *participant_id {
                close_sink(sink, CloseCode::Normal, "Left").await;
                return true;
            }
        }
        TogetherMessage::HostTransfer(transfer) => {
            let is_authority =
                server.inner.authority.lock().await.as_deref() == Some(participant_id.as_str());
            if is_authority && transfer.session_id == *session_id {
                server
                    .transfer_host_ownership(&transfer.participant_id)
                    .await;
            }
        }
        _ => {}
    }
    false
}

async fn close_sink(
    sink: &mut futures_util::stream::SplitSink<
        tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>,
        Message,
    >,
    code: CloseCode,
    reason: &str,
) {
    let _ = sink
        .send(Message::Close(Some(CloseFrame {
            code,
            reason: reason.into(),
        })))
        .await;
    let _ = sink.close().await;
}
