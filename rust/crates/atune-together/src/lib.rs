// SPDX-License-Identifier: GPL-3.0-only
//! atune-together — listen-together (last of the Q4-B ports: recap,
//! then together; `ai` and `podcast` are dropped, canvas stays in the
//! Kotlin shell, bit-perfect stays C++).
//!
//! Kotlin: `app/.../together/` (14 files, 2,772 lines) —
//! `TogetherMessages.kt`, `TogetherJson.kt`, `TogetherModels.kt`,
//! `TogetherClock.kt`, `TogetherGuestPlaybackPlanner.kt`,
//! `TogetherPlaybackSync.kt`, `TogetherLink.kt`,
//! `TogetherServer.kt`, `TogetherClient.kt`,
//! `TogetherOnlineApi.kt`, `TogetherOnlineEndpoint.kt`,
//! `TogetherOnlineHost.kt`, `MusicTogetherRepository.kt`,
//! `MusicTogetherUseCases.kt`.
//!
//! Ported here:
//! - `messages` + `json` — the WebSocket protocol, byte-compatible
//!   with Kotlin (same `type` discriminator, field names and order,
//!   defaults encoded, nulls omitted, unknown keys ignored).
//! - `models` — track / participant / settings / room state /
//!   session state, plus the portable preference defaults
//!   (default LAN port `42117`).
//! - `clock` — `TogetherClock` clock sync (EWMA over heartbeat
//!   round trips), exact port.
//! - `planner` — `TogetherGuestPlaybackPlanner`, exact port.
//! - `sync` — `TogetherPlaybackSync` (staleness, target position,
//!   queue rebuild, seek thresholds), exact port.
//! - `link` — `TogetherLink` (deep link, WebSocket URL, compact
//!   `host|port|sid|key` form), exact port.
//! - `server` — `TogetherServer`: tokio-tungstenite LAN server on
//!   `0.0.0.0` + `/together`, same handshake, validation,
//!   pending-approval, authority-forwarding and broadcast rules.
//! - `client` — `TogetherClient`: guest client with the `ws`→`wss`
//!   fallback, heartbeat pings and the same event mapping.
//! - `online` — `TogetherOnlineApi` (relay REST: create/resolve/end
//!   session), `TogetherOnlineEndpoint` (base-URL discovery + WS
//!   URL derivation), `TogetherOnlineHost` (relay WebSocket client
//!   that behaves like a host towards the shell).
//! - `time` — monotonic millisecond clock (the Rust stand-in for
//!   `SystemClock.elapsedRealtime()`).
//!
//! NOT ported (boundary, stays in the Kotlin shell):
//! - `MusicTogetherRepository` / `MusicTogetherUseCases`: DataStore
//!   persistence, Hilt injection and the `MusicService` attachment
//!   are Android-only. Only the portable shapes are here
//!   (`models::MusicTogetherPreferences`,
//!   `models::MusicTogetherConnectionMode`).
//! - Playback: the shell owns the player. It drives the host by
//!   broadcasting a room state every 500 ms (built from the player,
//!   like `MusicService.buildTogetherRoomState`) and applies guest
//!   control/add-track requests and remote room states through
//!   `sync` (like `MusicService.applyRemoteRoomState`).
//! - Notifications, deep-link intent handling and the 2 s
//!   heartbeat *loop* (the shell calls `client.send_heartbeat` on
//!   a timer, like `MusicService.startTogetherHeartbeat`).
//! - The online endpoint's 6 h DataStore cache; only the fetch +
//!   pure URL derivation are ported.
//!
//! Deliberate deviations (documented, not silent):
//! - The LAN server binds `0.0.0.0`, exactly like Kotlin
//!   (`embeddedServer(CIO, port = port, host = "0.0.0.0")` in
//!   `TogetherServer.kt`). Binding localhost would break LAN joins,
//!   because the join link carries the device's LAN IP.
//! - Events travel on `tokio::sync::mpsc` channels instead of
//!   Kotlin's direct callbacks. Server/online-host events are
//!   unbounded (nothing dropped, like a callback); client events
//!   are bounded to 64 and drop when full, like Kotlin's `tryEmit`
//!   on a `SharedFlow(extraBufferCapacity = 64)`.
//! - The server requires the first frame (`ClientHello`) within
//!   15 s; Kotlin's Ktor server has no explicit handshake timeout.
//! - `TogetherServer::approve_participant` /
//!   `transfer_host_ownership` return `bool` (handled or not)
//!   instead of Kotlin's silent `Unit`.
//! - The rejected-guest double `ParticipantLeft` (`"Not approved"`
//!   then `"Disconnected"`) is replicated, not fixed.
//! - `TogetherOnlineHost::approve_participant` replicates Kotlin's
//!   quirk: a rejected guest is only marked not-pending, not
//!   removed from the guest list.
//! - Connection-failure messages are derived from the error
//!   kind/message instead of the exception type (see
//!   `ws::connection_failure_message`); the DNS case is a
//!   best-effort substring match.
//! - `TogetherLink` decoding is lenient about malformed `%`
//!   sequences (kept as-is) where Kotlin would throw out of
//!   `decode`.
//! - Participant sorting by name uses Rust's Unicode lowercase;
//!   Kotlin's `String.lowercase()` uses the default locale. ASCII
//!   names sort identically.
#![forbid(unsafe_code)]

pub mod client;
pub mod clock;
pub mod error;
pub mod json;
pub mod link;
pub mod messages;
pub mod models;
pub mod online;
pub mod planner;
pub mod server;
pub mod sync;
pub mod time;
pub mod ws;

pub use client::{TogetherClient, TogetherClientEvent, TogetherClientState};
pub use clock::{TogetherClock, TogetherClockSnapshot};
pub use error::{Result, TogetherError};
pub use link::{TogetherJoinInfo, TogetherLink};
pub use messages::{
    AddTrackMode, ClientHello, ControlAction, ServerRole, TogetherMessage,
    TOGETHER_PROTOCOL_VERSION,
};
pub use models::{
    MusicTogetherConnectionMode, MusicTogetherPreferences, TogetherParticipant, TogetherRole,
    TogetherRoomSettings, TogetherRoomState, TogetherSessionState, TogetherTrack,
    DEFAULT_TOGETHER_PORT,
};
pub use online::{
    fetch_endpoint_from_source, is_ipv4_address, online_websocket_url_or_null,
    parse_endpoint_source_text, TogetherOnlineApi, TogetherOnlineCreateSessionRequest,
    TogetherOnlineCreateSessionResponse, TogetherOnlineHost, TogetherOnlineResolveRequest,
    TogetherOnlineResolveResponse, ENDPOINT_CACHE_TTL_MS, ENDPOINT_SOURCE_URL,
};
pub use planner::{plan_play_track_now, TogetherGuestOp};
pub use server::{TogetherServer, TogetherServerEvent, HOST_PARTICIPANT_ID};
pub use sync::{
    echo_suppression_until, is_stale_room_state, needs_queue_rebuild, should_seek_for_drift,
    target_position_ms, BROADCAST_INTERVAL_MS,
};
pub use time::{monotonic_ms, HEARTBEAT_INTERVAL};
