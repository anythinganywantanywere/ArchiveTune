// SPDX-License-Identifier: GPL-3.0-only
//! Monotonic clock — the Rust stand-in for Android's
//! `SystemClock.elapsedRealtime()`.
//!
//! The protocol only ever compares elapsed-realtime readings taken on
//! the *same* device (round-trip time, room-state age, heartbeat
//! intervals), so what matters is a monotonic millisecond clock, not
//! the epoch. On Android the shell should pass real
//! `elapsedRealtime()` values into [`crate::clock::TogetherClock`]
//! and the room-state builders; inside this crate (server pong
//! timestamps, client heartbeat timestamps) the process-anchored
//! clock below is used.

use std::sync::OnceLock;
use std::time::Instant;

fn process_start() -> &'static Instant {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now)
}

/// Milliseconds since this process started, on a monotonic clock.
///
/// Equivalent to `SystemClock.elapsedRealtime()` for protocol
/// purposes (see the module docs); the absolute epoch is never
/// compared across devices.
#[must_use]
pub fn monotonic_ms() -> i64 {
    process_start().elapsed().as_millis() as i64
}

/// Heartbeat interval (`MusicService.startTogetherHeartbeat`): the
/// guest pings every 2 s, with `ping_id` starting at 0.
pub const HEARTBEAT_INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);
