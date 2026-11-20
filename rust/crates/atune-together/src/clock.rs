// SPDX-License-Identifier: GPL-3.0-only
//! Clock sync — exact port of `TogetherClock.kt`.
//!
//! The guest pings the server with its own elapsed-realtime clock;
//! the pong carries the server's elapsed-realtime clock. The offset
//! estimate is an exponential moving average over the round trips.

/// Snapshot of the clock estimate (`TogetherClockSnapshot`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TogetherClockSnapshot {
    /// Estimated `server_clock - client_clock` in milliseconds.
    pub estimated_offset_ms: i64,
    /// Estimated round-trip time in milliseconds.
    pub estimated_rtt_ms: i64,
}

/// Clock synchronizer (`TogetherClock`).
///
/// The first sample is taken as-is; later samples blend with
/// `rtt_alpha = 0.15` and `offset_alpha = 0.2` (`0.6` when the new
/// offset jumps by more than 1500 ms).
#[derive(Clone, Debug, Default)]
pub struct TogetherClock {
    offset_ms: f64,
    rtt_ms: f64,
}

impl TogetherClock {
    /// Create a fresh clock (offset 0, rtt 0).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed a pong and return the updated snapshot
    /// (`TogetherClock.onPong`).
    ///
    /// `sent_at_elapsed_ms` is the client clock when the ping was sent,
    /// `received_at_elapsed_ms` the client clock when the pong arrived,
    /// `server_elapsed_ms` the server clock from the pong.
    ///
    /// Kotlin `Long` arithmetic wraps on overflow; the wrapping
    /// operations below mirror that (a negative RTT is clamped to 0
    /// first, exactly like `coerceAtLeast(0L)`).
    #[must_use]
    pub fn on_pong(
        &mut self,
        sent_at_elapsed_ms: i64,
        received_at_elapsed_ms: i64,
        server_elapsed_ms: i64,
    ) -> TogetherClockSnapshot {
        let rtt = received_at_elapsed_ms
            .wrapping_sub(sent_at_elapsed_ms)
            .max(0);
        let mid = sent_at_elapsed_ms.wrapping_add(rtt / 2);
        let new_offset = server_elapsed_ms.wrapping_sub(mid) as f64;

        let rtt_alpha = 0.15;
        let offset_alpha = if new_offset.abs() > 1500.0 { 0.6 } else { 0.2 };

        self.rtt_ms = if self.rtt_ms == 0.0 {
            rtt as f64
        } else {
            self.rtt_ms + (rtt as f64 - self.rtt_ms) * rtt_alpha
        };
        self.offset_ms = if self.offset_ms == 0.0 {
            new_offset
        } else {
            self.offset_ms + (new_offset - self.offset_ms) * offset_alpha
        };

        self.snapshot()
    }

    /// Current snapshot without feeding a sample.
    #[must_use]
    pub fn snapshot(&self) -> TogetherClockSnapshot {
        TogetherClockSnapshot {
            estimated_offset_ms: self.offset_ms as i64,
            estimated_rtt_ms: self.rtt_ms as i64,
        }
    }
}
