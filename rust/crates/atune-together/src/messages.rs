// SPDX-License-Identifier: GPL-3.0-only
//! WebSocket protocol messages — port of `TogetherMessages.kt`.
//!
//! Wire format is kotlinx.serialization with
//! `classDiscriminator = "type"`, `ignoreUnknownKeys = true`,
//! `explicitNulls = false`, `encodeDefaults = true`
//! (`TogetherJson.kt`). That maps to serde as:
//! - `#[serde(tag = "type")]` on the message enum (and on
//!   [`ControlAction`]),
//! - unknown fields ignored (serde's default),
//! - `Option` fields skipped when `None`,
//! - fields with Kotlin defaults always encoded and defaulted back on
//!   decode (`#[serde(default)]`).
//!
//! Field order follows the Kotlin declarations, so encoded JSON is
//! byte-identical to Kotlin's (asserted in `tests/together_parity.rs`).

use serde::{Deserialize, Serialize};

use crate::models::{TogetherParticipant, TogetherRoomSettings, TogetherRoomState, TogetherTrack};

/// Protocol version (`TogetherMessages.kt`).
pub const TOGETHER_PROTOCOL_VERSION: i32 = 1;

/// Every message on the wire (`TogetherMessages.kt`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TogetherMessage {
    /// First message a client must send after connecting.
    ClientHello(ClientHello),
    /// Server's answer to a valid hello.
    ServerWelcome(ServerWelcome),
    /// Server-side failure (bad version, bad session, ...).
    ServerError(ServerError),
    /// Host broadcast of the full room state.
    RoomState(RoomStateMessage),
    /// Guest (or authority) asks for a playback control action.
    ControlRequest(ControlRequest),
    /// Guest (or authority) asks to add a track.
    AddTrackRequest(AddTrackRequest),
    /// Host's answer to a pending join.
    JoinDecision(JoinDecision),
    /// Relay-only: a guest asks to join (online host path).
    JoinRequest(JoinRequest),
    /// Relay-only: a participant joined (online host path).
    ParticipantJoined(ParticipantJoined),
    /// A participant left (relay broadcast, online host path).
    ParticipantLeft(ParticipantLeft),
    /// Authority asks to move the host role to another participant.
    HostTransfer(HostTransfer),
    /// Host role moved (broadcast).
    HostTransferred(HostTransferred),
    /// Clock-sync ping (client elapsed realtime).
    HeartbeatPing(HeartbeatPing),
    /// Clock-sync pong (client + server elapsed realtime).
    HeartbeatPong(HeartbeatPong),
    /// Client leaves voluntarily.
    ClientLeave(ClientLeave),
    /// Host kicks a participant.
    Kick(KickParticipant),
    /// Host bans a participant.
    Ban(BanParticipant),
}

/// First message a client must send after connecting.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientHello {
    /// Must equal [`TOGETHER_PROTOCOL_VERSION`].
    pub protocol_version: i32,
    /// Session id from the join link / code.
    pub session_id: String,
    /// Session key from the join link / code.
    pub session_key: String,
    /// Client id (UUID, trimmed, max 64 chars).
    pub client_id: String,
    /// Display name.
    pub display_name: String,
}

/// Server's answer to a valid hello.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerWelcome {
    /// Must equal [`TOGETHER_PROTOCOL_VERSION`].
    pub protocol_version: i32,
    /// Session id.
    pub session_id: String,
    /// Participant id assigned to this connection.
    pub participant_id: String,
    /// Role assigned by the server (always `GUEST` on the LAN server).
    pub role: ServerRole,
    /// Whether the host still has to approve this participant.
    pub is_pending: bool,
    /// Room settings in effect.
    pub settings: TogetherRoomSettings,
}

/// Server-side failure.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerError {
    /// Session id from the hello, when one was readable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// Message shown to the user.
    pub message: String,
    /// Machine-readable code, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

/// Host broadcast of the full room state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoomStateMessage {
    /// The room state.
    pub state: TogetherRoomState,
}

/// Guest (or authority) asks for a playback control action.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlRequest {
    /// Session id.
    pub session_id: String,
    /// Sender's participant id.
    pub participant_id: String,
    /// The requested action.
    pub action: ControlAction,
}

/// Guest (or authority) asks to add a track.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddTrackRequest {
    /// Session id.
    pub session_id: String,
    /// Sender's participant id.
    pub participant_id: String,
    /// The track to add.
    pub track: TogetherTrack,
    /// Where to add it.
    pub mode: AddTrackMode,
}

/// Host's answer to a pending join.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JoinDecision {
    /// Session id.
    pub session_id: String,
    /// Participant id the decision is about.
    pub participant_id: String,
    /// Whether the join was approved.
    pub approved: bool,
}

/// Relay-only: a guest asks to join (online host path).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JoinRequest {
    /// Session id.
    pub session_id: String,
    /// The joining participant.
    pub participant: TogetherParticipant,
}

/// Relay-only: a participant joined (online host path).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParticipantJoined {
    /// Session id.
    pub session_id: String,
    /// The participant that joined.
    pub participant: TogetherParticipant,
}

/// A participant left (relay broadcast, online host path).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParticipantLeft {
    /// Session id.
    pub session_id: String,
    /// Participant id that left.
    pub participant_id: String,
    /// Reason, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Authority asks to move the host role to another participant.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostTransfer {
    /// Session id.
    pub session_id: String,
    /// Participant id that should become the authority.
    pub participant_id: String,
}

/// Host role moved (broadcast).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostTransferred {
    /// Session id.
    pub session_id: String,
    /// Participant id that is now the authority.
    pub participant_id: String,
}

/// Clock-sync ping (client elapsed realtime).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeartbeatPing {
    /// Session id.
    pub session_id: String,
    /// Ping id (monotonic per client, starts at 0).
    pub ping_id: i64,
    /// Client `elapsedRealtime` when the ping was sent.
    pub client_elapsed_realtime_ms: i64,
}

/// Clock-sync pong (client + server elapsed realtime).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeartbeatPong {
    /// Session id.
    pub session_id: String,
    /// Ping id being answered.
    pub ping_id: i64,
    /// Client `elapsedRealtime` echoed back from the ping.
    pub client_elapsed_realtime_ms: i64,
    /// Server `elapsedRealtime` when the pong was sent.
    pub server_elapsed_realtime_ms: i64,
}

/// Client leaves voluntarily.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientLeave {
    /// Session id.
    pub session_id: String,
    /// Sender's participant id.
    pub participant_id: String,
}

/// Host kicks a participant.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KickParticipant {
    /// Session id.
    pub session_id: String,
    /// Participant id to kick.
    pub participant_id: String,
    /// Reason, when given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Host bans a participant.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BanParticipant {
    /// Session id.
    pub session_id: String,
    /// Participant id to ban.
    pub participant_id: String,
    /// Reason, when given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Role assigned by the server in [`ServerWelcome`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ServerRole {
    /// The connection holds the host role.
    Host,
    /// The connection is a guest.
    Guest,
}

/// Where an added track goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AddTrackMode {
    /// Insert right after the current track.
    PlayNext,
    /// Append to the end of the queue.
    AddToQueue,
}

/// Playback control actions (`TogetherMessages.kt`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ControlAction {
    /// Start/resume playback.
    Play,
    /// Pause playback.
    Pause,
    /// Seek to an absolute position.
    #[serde(rename_all = "camelCase")]
    SeekTo {
        /// Position in milliseconds.
        position_ms: i64,
    },
    /// Skip to the next track.
    SkipNext,
    /// Skip to the previous track.
    SkipPrevious,
    /// Seek to a queue index (and optional position).
    #[serde(rename_all = "camelCase")]
    SeekToIndex {
        /// Queue index.
        index: i32,
        /// Position in milliseconds.
        #[serde(default)]
        position_ms: i64,
    },
    /// Seek to a track id (and optional position).
    #[serde(rename_all = "camelCase")]
    SeekToTrack {
        /// Track id.
        track_id: String,
        /// Position in milliseconds.
        #[serde(default)]
        position_ms: i64,
    },
    /// Set the repeat mode (Media3 `Player.repeatMode`).
    #[serde(rename_all = "camelCase")]
    SetRepeatMode {
        /// Repeat mode.
        repeat_mode: i32,
    },
    /// Enable/disable shuffle.
    #[serde(rename_all = "camelCase")]
    SetShuffleEnabled {
        /// Whether shuffle is enabled.
        shuffle_enabled: bool,
    },
}
