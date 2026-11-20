//! Queue loading status + filters — port of `Queue.Status` in
//! `app/.../playback/queues/Queue.kt` and `ListQueue.getInitialStatus`.
//!
//! `Status` is what a queue *loads*: a title, the items, the start
//! index, and the start position. The filters (`filter_explicit`,
//! `filter_video`, `filter_blocked_artists`) share one algorithm:
//! keep the matching items and recompute the current index as the
//! number of kept items before the old index; an empty result resets
//! the index to 0.

use atune_core::SongId;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueItem {
    pub id: SongId,
    pub explicit: bool,
    pub is_music_video: bool,
    pub artist_ids: Vec<String>,
}

impl QueueItem {
    pub fn new(id: SongId) -> Self {
        Self {
            id,
            explicit: false,
            is_music_video: false,
            artist_ids: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueStatus {
    pub title: Option<String>,
    pub items: Vec<QueueItem>,
    pub index: usize,
    pub position_ms: i64,
}

impl QueueStatus {
    pub fn new(
        title: Option<String>,
        items: Vec<QueueItem>,
        index: usize,
        position_ms: i64,
    ) -> Self {
        Self {
            title,
            items,
            index,
            position_ms,
        }
    }

    /// `ListQueue.getInitialStatus`: coerce the start index into range
    /// (empty queue → 0).
    pub fn list_queue(
        title: Option<String>,
        items: Vec<QueueItem>,
        start_index: usize,
        position_ms: i64,
    ) -> Self {
        let index = if items.is_empty() {
            0
        } else {
            start_index.min(items.len() - 1)
        };
        Self::new(title, items, index, position_ms)
    }

    fn filter_items(&self, keep: impl Fn(&QueueItem) -> bool) -> Self {
        if self.items.is_empty() {
            return self.clone();
        }
        let current_index = self.index.min(self.items.len() - 1);
        let mut filtered_index = 0usize;
        let mut filtered: Vec<QueueItem> = Vec::with_capacity(self.items.len());
        for (index, item) in self.items.iter().enumerate() {
            if keep(item) {
                if index < current_index {
                    filtered_index += 1;
                }
                filtered.push(item.clone());
            }
        }
        if filtered.is_empty() {
            return Self::new(self.title.clone(), Vec::new(), 0, self.position_ms);
        }
        let index = filtered_index.min(filtered.len() - 1);
        Self::new(self.title.clone(), filtered, index, self.position_ms)
    }

    pub fn filter_explicit(&self, enabled: bool) -> Self {
        if enabled {
            self.filter_items(|item| !item.explicit)
        } else {
            self.clone()
        }
    }

    pub fn filter_video(&self, enabled: bool) -> Self {
        if enabled {
            self.filter_items(|item| !item.is_music_video)
        } else {
            self.clone()
        }
    }

    pub fn filter_blocked_artists(&self, blocked_artist_ids: &[String]) -> Self {
        if blocked_artist_ids.is_empty() {
            return self.clone();
        }
        self.filter_items(|item| {
            !item
                .artist_ids
                .iter()
                .any(|id| blocked_artist_ids.contains(id))
        })
    }
}
