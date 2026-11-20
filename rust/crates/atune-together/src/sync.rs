// SPDX-License-Identifier: GPL-3.0-only
//! Playback sync rules — port of `TogetherPlaybackSync.kt`.
//!
//! The guest applies a remote room state through these rules:
//! stale states are dropped, the target position ages the broadcast
//! position by the delivery delay, the queue is rebuilt only when the
//! hash/ids actually changed, and small drift is tolerated instead of
//! seeking on every broadcast.

/// Room-state broadcast interval, in milliseconds
/// (`TogetherPlaybackSync.BroadcastIntervalMs`).
pub const BROADCAST_INTERVAL_MS: u64 = 500;

/// Estimated delivery delay of an online (relay) room state, in ms.
const ONLINE_ESTIMATED_DELIVERY_MS: i64 = 350;
/// A LAN room state older than this is treated as fully aged.
const MAX_REMOTE_AGE_MS: i64 = 5_000;
/// Playing drift tolerated on LAN before seeking.
const LAN_PLAYING_SEEK_THRESHOLD_MS: i64 = 700;
/// Playing drift tolerated on an online session before seeking.
const ONLINE_PLAYING_SEEK_THRESHOLD_MS: i64 = 1_200;
/// Paused drift tolerated before seeking.
const PAUSED_SEEK_THRESHOLD_MS: i64 = 150;
/// Remote states are ignored for this long after the guest itself
/// applied one (echo suppression).
const ECHO_SUPPRESSION_MS: i64 = 700;

/// Whether a room state is stale and must be dropped
/// (`TogetherPlaybackSync.isStaleRoomState`).
#[must_use]
pub fn is_stale_room_state(
    sent_at_elapsed_realtime_ms: i64,
    last_applied_sent_at_elapsed_realtime_ms: i64,
    force: bool,
) -> bool {
    !force
        && sent_at_elapsed_realtime_ms > 0
        && last_applied_sent_at_elapsed_realtime_ms > 0
        && sent_at_elapsed_realtime_ms <= last_applied_sent_at_elapsed_realtime_ms
}

/// Until when remote states are suppressed after applying one
/// (`TogetherPlaybackSync.echoSuppressionUntil`).
#[must_use]
pub fn echo_suppression_until(now_elapsed_realtime_ms: i64) -> i64 {
    now_elapsed_realtime_ms + ECHO_SUPPRESSION_MS
}

/// Target playback position for a received room state
/// (`TogetherPlaybackSync.targetPositionMs`).
///
/// When paused, the broadcast position is used as-is. When playing,
/// the position is aged by the estimated delivery delay: a fixed
/// 350 ms for online sessions, the clock-corrected age (clamped to
/// 0..5000 ms) for LAN sessions.
#[must_use]
pub fn target_position_ms(
    position_ms: i64,
    is_playing: bool,
    sent_at_elapsed_realtime_ms: i64,
    is_online_session: bool,
    clock_offset_ms: Option<i64>,
    now_elapsed_realtime_ms: i64,
) -> i64 {
    let base_position = position_ms.max(0);
    if !is_playing {
        return base_position;
    }

    let delivery_age_ms = if is_online_session {
        ONLINE_ESTIMATED_DELIVERY_MS
    } else {
        let corrected_sent_at = sent_at_elapsed_realtime_ms + clock_offset_ms.unwrap_or(0);
        (now_elapsed_realtime_ms - corrected_sent_at).clamp(0, MAX_REMOTE_AGE_MS)
    };

    (base_position + delivery_age_ms).max(0)
}

/// Whether the local queue must be rebuilt for a desired queue
/// (`TogetherPlaybackSync.needsQueueRebuild`).
///
/// The queue hash is the MD5 of the `|`-joined track ids, computed
/// by the shell when it builds the room state
/// (`MusicService.buildTogetherRoomState`); an empty desired hash
/// falls back to comparing the id lists.
#[must_use]
pub fn needs_queue_rebuild(
    desired_hash: &str,
    desired_ids: &[String],
    local_hash: &str,
    local_ids: &[String],
) -> bool {
    !desired_ids.is_empty()
        && if !desired_hash.is_empty() {
            desired_hash != local_hash
        } else {
            desired_ids != local_ids
        }
}

/// Whether the drift between the local position and the target
/// position is large enough to seek
/// (`TogetherPlaybackSync.shouldSeekForDrift`).
#[must_use]
pub fn should_seek_for_drift(
    current_position_ms: i64,
    target_position_ms: i64,
    is_playing: bool,
    is_online_session: bool,
) -> bool {
    let threshold = if !is_playing {
        PAUSED_SEEK_THRESHOLD_MS
    } else if is_online_session {
        ONLINE_PLAYING_SEEK_THRESHOLD_MS
    } else {
        LAN_PLAYING_SEEK_THRESHOLD_MS
    };
    (current_position_ms - target_position_ms).abs() > threshold
}
