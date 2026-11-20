//! Queue state machine. Kotlin: `app/.../playback/queues/` (8 files:
//! `Queue.kt`, `ListQueue.kt`, `EmptyQueue.kt`, `YouTubeQueue.kt`,
//! `YouTubePlaylistShuffleQueue.kt`, `YouTubeAlbumRadio.kt`,
//! `LocalAlbumRadio.kt`, `LocalMixQueue.kt`) + `QueueRepository.kt`,
//! `QueueEntryMetadata.kt`, `QueueRemoval.kt`. Media3 becomes a thin
//! adapter in M8; the state machine itself does no audio I/O.
//!
//! Playback order (shuffle/repeat) is Media3's job in Kotlin; here the
//! state machine owns it deterministically: shuffle is a seeded
//! Fisher-Yates over the items *after* the current one (the current
//! track keeps playing — Kotlin's `YouTubePlaylistShuffleQueue` shuffles
//! the whole playlist and starts at 0 instead, because it builds a new
//! queue; the distinction is documented in `status.rs`).
use crate::RepeatMode;
use atune_core::SongId;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Queue {
    items: Vec<SongId>,
    index: usize,
    pub repeat: RepeatMode,
    pub shuffle: bool,
}

/// A removed slice of the queue, restorable — port of `QueueRemoval.kt`:
/// the removed items and their original indices are kept so `undo`
/// reinserts them in place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueRemoval {
    pub removed: Vec<(usize, SongId)>,
    pub current_before: Option<SongId>,
}

impl Queue {
    pub fn new(items: Vec<SongId>) -> Self {
        Self {
            items,
            index: 0,
            repeat: RepeatMode::Off,
            shuffle: false,
        }
    }

    pub fn new_at(items: Vec<SongId>, index: usize) -> Self {
        let mut q = Self::new(items);
        q.index = if q.items.is_empty() {
            0
        } else {
            index.min(q.items.len() - 1)
        };
        q
    }

    pub fn current(&self) -> Option<&SongId> {
        self.items.get(self.index)
    }

    pub fn items(&self) -> &[SongId] {
        &self.items
    }

    pub fn index(&self) -> usize {
        self.index
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Advance; returns the new current item, or `None` at the end
    /// (Repeat::All wraps; Repeat::One stays).
    pub fn advance(&mut self) -> Option<&SongId> {
        if self.items.is_empty() {
            return None;
        }
        match self.repeat {
            RepeatMode::One => {}
            RepeatMode::All => {
                self.index = (self.index + 1) % self.items.len();
            }
            RepeatMode::Off => {
                if self.index + 1 >= self.items.len() {
                    return None;
                }
                self.index += 1;
            }
        }
        self.current()
    }

    /// Go back one item. Repeat::One stays; otherwise moves to the
    /// previous item, or `None` at the start (no wrap — Media3's
    /// `seekToPrevious` restarts the current track at the start instead,
    /// which is the player's job, not the queue's).
    pub fn previous(&mut self) -> Option<&SongId> {
        if self.items.is_empty() || self.repeat == RepeatMode::One {
            return self.current();
        }
        if self.index == 0 {
            return None;
        }
        self.index -= 1;
        self.current()
    }

    /// Jump to an item by id. Returns `false` when the id is not queued.
    pub fn play(&mut self, id: &SongId) -> bool {
        let Some(pos) = self.items.iter().position(|item| item == id) else {
            return false;
        };
        self.index = pos;
        true
    }

    /// Move `id` to play right after the current item (`QueueRepository.playNext`).
    pub fn play_next(&mut self, id: &SongId) -> bool {
        let Some(pos) = self.items.iter().position(|item| item == id) else {
            return false;
        };
        if pos == self.index {
            return true;
        }
        let item = self.items.remove(pos);
        let insert_at = if pos < self.index {
            self.index
        } else {
            self.index + 1
        };
        if pos < self.index {
            self.index -= 1;
        }
        self.items.insert(insert_at, item);
        true
    }

    /// Move `id` to directly after `after` (`QueueRepository.move`).
    /// `after == None` moves it to the front.
    pub fn move_after(&mut self, id: &SongId, after: Option<&SongId>) -> bool {
        let Some(pos) = self.items.iter().position(|item| item == id) else {
            return false;
        };
        let current = self.current().cloned();
        let item = self.items.remove(pos);
        let insert_at = match after {
            None => 0,
            Some(after_id) => self
                .items
                .iter()
                .position(|item| item == after_id)
                .map_or(self.items.len(), |p| p + 1),
        };
        self.items.insert(insert_at, item);
        self.index = current
            .and_then(|c| self.items.iter().position(|item| item == &c))
            .unwrap_or(0);
        true
    }

    /// Remove items by id, returning a restorable `QueueRemoval`
    /// (`QueueRepository.remove` / `QueueRemoval.remove`).
    pub fn remove(&mut self, ids: &[SongId]) -> Option<QueueRemoval> {
        if self.items.is_empty() || ids.is_empty() {
            return None;
        }
        let current_before = self.current().cloned();
        let mut removed: Vec<(usize, SongId)> = Vec::new();
        let mut kept: Vec<SongId> = Vec::with_capacity(self.items.len());
        for (i, item) in self.items.iter().enumerate() {
            if ids.contains(item) {
                removed.push((i, item.clone()));
            } else {
                kept.push(item.clone());
            }
        }
        if removed.is_empty() {
            return None;
        }
        self.items = kept;
        self.index = match &current_before {
            None => 0,
            Some(current) => self
                .items
                .iter()
                .position(|item| item == current)
                .unwrap_or_else(|| {
                    // The current track was removed: stay on the item
                    // that took its place, or the last one.
                    let removed_pos = removed
                        .iter()
                        .find(|(_, id)| id == current)
                        .map(|(i, _)| *i)
                        .unwrap_or(0);
                    removed_pos.min(self.items.len().saturating_sub(1))
                }),
        };
        Some(QueueRemoval {
            removed,
            current_before,
        })
    }

    /// Restore a removal (`QueueRepository.undo`).
    pub fn undo_removal(&mut self, removal: QueueRemoval) -> bool {
        if removal.removed.is_empty() {
            return false;
        }
        let current = self.current().cloned();
        for (index, item) in removal.removed {
            let at = index.min(self.items.len());
            self.items.insert(at, item);
        }
        self.index = match current {
            None => 0,
            Some(c) => self.items.iter().position(|item| item == &c).unwrap_or(0),
        };
        true
    }

    /// Seeded Fisher-Yates shuffle of the items after the current one.
    /// Same seed → same order (deterministic for tests); Kotlin uses an
    /// unseeded `shuffled()`.
    pub fn shuffle_remaining(&mut self, seed: u64) {
        if self.items.len() <= self.index + 1 {
            return;
        }
        let mut state = seed | 1;
        let mut next_u64 = || {
            // xorshift64*.
            state ^= state >> 12;
            state ^= state << 25;
            state ^= state >> 27;
            state.wrapping_mul(0x2545_f491_4f6c_dd1d)
        };
        let mut i = self.items.len() - 1;
        while i > self.index + 1 {
            let j = self.index + 1 + (next_u64() % (i - self.index) as u64) as usize;
            self.items.swap(i, j);
            i -= 1;
        }
        self.shuffle = true;
    }
}
