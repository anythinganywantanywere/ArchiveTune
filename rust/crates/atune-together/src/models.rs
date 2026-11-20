// SPDX-License-Identifier: GPL-3.0-only
//! Room/session models — port of `TogetherModels.kt` (plus the portable
//! preference defaults from `MusicTogetherRepository.kt`).
//!
//! Field order matches the Kotlin declarations, because the wire JSON
//! (kotlinx.serialization) emits fields in declaration order and the
//! round-trip tests assert byte-identical JSON.

use serde::{Deserialize, Serialize};

/// One track in a together room queue (`TogetherModels.kt`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TogetherTrack {
    /// Track id (song id / video id).
    pub id: String,
    /// Track title.
    pub title: String,
    /// Artist names, in order.
    #[serde(default)]
    pub artists: Vec<String>,
    /// Duration in seconds, `-1` when unknown.
    #[serde(default = "default_duration_sec")]
    pub duration_sec: i32,
    /// Thumbnail URL, omitted from the wire when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail_url: Option<String>,
}

fn default_duration_sec() -> i32 {
    -1
}

/// One room member (`TogetherModels.kt`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TogetherParticipant {
    /// Participant id (UUID; `"host"` for the local host).
    pub id: String,
    /// Display name.
    pub name: String,
    /// Whether this participant currently holds the host role.
    #[serde(default)]
    pub is_host: bool,
    /// Whether the host still has to approve this participant.
    #[serde(default)]
    pub is_pending: bool,
    /// Whether the participant is currently connected.
    #[serde(default = "default_true")]
    pub is_connected: bool,
}

fn default_true() -> bool {
    true
}

/// Room settings (`TogetherModels.kt`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TogetherRoomSettings {
    /// Guests may add tracks to the queue.
    #[serde(default = "default_true")]
    pub allow_guests_to_add_tracks: bool,
    /// Guests may control playback (play/pause/seek/skip/...).
    #[serde(default)]
    pub allow_guests_to_control_playback: bool,
    /// New guests wait for host approval before seeing the queue.
    #[serde(default)]
    pub require_host_approval_to_join: bool,
}

impl Default for TogetherRoomSettings {
    fn default() -> Self {
        Self {
            allow_guests_to_add_tracks: true,
            allow_guests_to_control_playback: false,
            require_host_approval_to_join: false,
        }
    }
}

/// The full room state broadcast by the host
/// (`TogetherModels.kt`; built by `MusicService.buildTogetherRoomState`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TogetherRoomState {
    /// Session id.
    pub session_id: String,
    /// Participant id of the current authority (host).
    pub host_id: String,
    /// Participants, host first, then guests sorted by name.
    #[serde(default)]
    pub participants: Vec<TogetherParticipant>,
    /// Room settings in effect.
    #[serde(default)]
    pub settings: TogetherRoomSettings,
    /// Queue, in play order.
    #[serde(default)]
    pub queue: Vec<TogetherTrack>,
    /// MD5 of the `|`-joined queue track ids (see `queue_hash` in
    /// [`crate::sync`] docs); empty when the queue is empty.
    #[serde(default)]
    pub queue_hash: String,
    /// Index of the current track in `queue`.
    #[serde(default)]
    pub current_index: i32,
    /// Whether playback is currently playing.
    #[serde(default)]
    pub is_playing: bool,
    /// Playback position in milliseconds.
    #[serde(default)]
    pub position_ms: i64,
    /// Repeat mode (Media3 `Player.repeatMode`).
    #[serde(default)]
    pub repeat_mode: i32,
    /// Whether shuffle is enabled.
    #[serde(default)]
    pub shuffle_enabled: bool,
    /// `SystemClock.elapsedRealtime()` of the sender when this state was
    /// built; the guest uses it (plus its clock offset) to age the state.
    #[serde(default)]
    pub sent_at_elapsed_realtime_ms: i64,
}

/// The local role inside a joined session (`TogetherModels.kt`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TogetherRole {
    /// This device is the authority (its player is the source of truth).
    Host,
    /// This device follows the authority's room state.
    Guest,
}

/// Session state as driven by the shell (`TogetherModels.kt`).
///
/// The repository/service glue that produces these states (DataStore,
/// `MusicService`) stays in the Kotlin shell; this enum is the portable
/// state shape plus the `is_connected_to_session` predicate.
#[derive(Clone, Debug, PartialEq)]
pub enum TogetherSessionState {
    /// No session.
    Idle,
    /// Hosting a LAN session (server running on this device).
    Hosting {
        /// Session id.
        session_id: String,
        /// Deep link guests use to join.
        join_link: String,
        /// LAN IPv4 hint for the join link, if known.
        local_address_hint: Option<String>,
        /// Port the LAN server listens on.
        port: u16,
        /// Room settings.
        settings: TogetherRoomSettings,
        /// Latest room state, if any has been built yet.
        room_state: Option<TogetherRoomState>,
    },
    /// Hosting an online session (remote relay).
    HostingOnline {
        /// Session id.
        session_id: String,
        /// Short code guests use to join.
        code: String,
        /// Room settings.
        settings: TogetherRoomSettings,
        /// Latest room state, if any has been built yet.
        room_state: Option<TogetherRoomState>,
    },
    /// Joining a LAN session.
    Joining {
        /// Deep link being joined.
        join_link: String,
    },
    /// Joining an online session.
    JoiningOnline {
        /// Code being joined.
        code: String,
    },
    /// Joined a session (host or guest).
    Joined {
        /// Local role.
        role: TogetherRole,
        /// Session id.
        session_id: String,
        /// Own participant id.
        self_participant_id: String,
        /// Latest room state.
        room_state: TogetherRoomState,
    },
    /// A session error (recoverable unless stated otherwise).
    Error {
        /// Message shown to the user.
        message: String,
        /// Whether re-trying makes sense.
        recoverable: bool,
    },
}

impl TogetherSessionState {
    /// Mirrors `TogetherSessionState.isConnectedToSession`
    /// (`TogetherModels.kt`).
    #[must_use]
    pub fn is_connected_to_session(&self) -> bool {
        match self {
            Self::Hosting { room_state, .. } => room_state.is_some(),
            Self::HostingOnline { room_state, .. } => room_state.is_some(),
            Self::Joined { .. } => true,
            Self::Idle | Self::Joining { .. } | Self::JoiningOnline { .. } | Self::Error { .. } => {
                false
            }
        }
    }
}

/// LAN vs online transport (`MusicTogetherRepository.kt`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MusicTogetherConnectionMode {
    /// On-device server, guests join over the LAN.
    Lan,
    /// Remote relay server, guests join with a short code.
    Online,
}

/// Together preferences with the Kotlin defaults
/// (`MusicTogetherRepository.kt`).
///
/// Persistence (DataStore) stays in the Kotlin shell; this struct is the
/// portable shape. The default display name is a shell concern (Kotlin
/// falls back to `Build.MODEL`, then the app name), so it defaults to an
/// empty string here and the shell fills it in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MusicTogetherPreferences {
    /// Display name shown to other participants.
    pub display_name: String,
    /// Port the LAN server listens on.
    pub port: u16,
    /// Guests may add tracks.
    pub allow_guests_to_add_tracks: bool,
    /// Guests may control playback.
    pub allow_guests_to_control_playback: bool,
    /// New guests wait for host approval.
    pub require_host_approval_to_join: bool,
    /// Last join link used (for re-join UI).
    pub last_join_link: String,
    /// Whether the together welcome screen was shown.
    pub welcome_shown: bool,
}

/// Default LAN port (`MusicTogetherRepository.kt`: `42117`).
pub const DEFAULT_TOGETHER_PORT: u16 = 42117;

impl Default for MusicTogetherPreferences {
    fn default() -> Self {
        Self {
            display_name: String::new(),
            port: DEFAULT_TOGETHER_PORT,
            allow_guests_to_add_tracks: true,
            allow_guests_to_control_playback: false,
            require_host_approval_to_join: false,
            last_join_link: String::new(),
            welcome_shown: false,
        }
    }
}
