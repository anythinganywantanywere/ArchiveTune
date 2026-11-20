//! atune-queue — playback queue state machine (M8).
//! Kotlin: `playback/queues/` (8 files) + `QueueRepository.kt`.
//! Deterministic + device-tested scenarios in M8: shuffle, repeat,
//! radio, crossfade (`docs/PARITY.md`).
//!
//! Ported: the `Queue` state machine (advance/previous/play/play-next/
//! move/remove+undo/seeded shuffle) and `Queue.Status` loading +
//! filters. Not ported: radio queues (`YouTubeAlbumRadio`,
//! `LocalAlbumRadio`, `LocalMixQueue` — they fetch recommendations over
//! the network) and the Media3 adapter itself.
#![forbid(unsafe_code)]
pub mod queue;
pub mod status;
pub use queue::{Queue, QueueRemoval};
pub use status::{QueueItem, QueueStatus};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepeatMode {
    Off,
    All,
    One,
}
