//! M8 parity tests: queue state machine + Status filters.
#![allow(clippy::expect_used, clippy::indexing_slicing, clippy::panic)]
// Tests may expect/index/panic; production code must not (AGENT.md §6).
use atune_core::SongId;
use atune_queue::{Queue, QueueItem, QueueStatus, RepeatMode};

fn id(s: &str) -> SongId {
    SongId::new(s).expect("valid id")
}

fn ids(items: &[&str]) -> Vec<SongId> {
    items.iter().map(|s| id(s)).collect()
}

#[test]
fn advance_and_previous_with_repeat_modes() {
    let mut q = Queue::new(ids(&["a", "b", "c"]));
    assert_eq!(q.current(), Some(&id("a")));
    assert_eq!(q.advance(), Some(&id("b")));
    assert_eq!(q.previous(), Some(&id("a")));
    assert_eq!(q.previous(), None);
    // Repeat All wraps.
    let mut q = Queue::new(ids(&["a", "b"]));
    q.repeat = RepeatMode::All;
    q.advance();
    assert_eq!(q.advance(), Some(&id("a")));
    // Repeat One stays.
    let mut q = Queue::new(ids(&["a", "b"]));
    q.repeat = RepeatMode::One;
    assert_eq!(q.advance(), Some(&id("a")));
    assert_eq!(q.previous(), Some(&id("a")));
    // Repeat Off ends.
    let mut q = Queue::new(ids(&["a", "b"]));
    q.advance();
    assert_eq!(q.advance(), None);
    assert_eq!(q.current(), Some(&id("b")));
}

#[test]
fn play_next_and_move() {
    let mut q = Queue::new_at(ids(&["a", "b", "c", "d"]), 1);
    assert!(q.play_next(&id("d")));
    assert_eq!(q.items(), &ids(&["a", "b", "d", "c"]));
    assert_eq!(q.current(), Some(&id("b")));
    // Move "a" after "c".
    assert!(q.move_after(&id("a"), Some(&id("c"))));
    assert_eq!(q.items(), &ids(&["b", "d", "c", "a"]));
    assert_eq!(q.current(), Some(&id("b")));
    // Move to front.
    assert!(q.move_after(&id("c"), None));
    assert_eq!(q.items(), &ids(&["c", "b", "d", "a"]));
    assert_eq!(q.current(), Some(&id("b")));
    // Unknown id.
    assert!(!q.play_next(&id("zzz")));
    assert!(!q.play(&id("zzz")));
    assert!(q.play(&id("d")));
    assert_eq!(q.index(), 2);
}

#[test]
fn remove_and_undo_restores_order() {
    let mut q = Queue::new_at(ids(&["a", "b", "c", "d"]), 2);
    let removal = q.remove(&[id("b"), id("d")]).expect("removal");
    assert_eq!(q.items(), &ids(&["a", "c"]));
    assert_eq!(q.current(), Some(&id("c")));
    assert!(q.undo_removal(removal));
    assert_eq!(q.items(), &ids(&["a", "b", "c", "d"]));
    assert_eq!(q.current(), Some(&id("c")));
    // Removing the current track: next item takes its place.
    let mut q = Queue::new_at(ids(&["a", "b", "c"]), 1);
    let removal = q.remove(&[id("b")]).expect("removal");
    assert_eq!(q.items(), &ids(&["a", "c"]));
    assert_eq!(q.current(), Some(&id("c")));
    assert!(q.undo_removal(removal));
    assert_eq!(q.items(), &ids(&["a", "b", "c"]));
    assert_eq!(q.current(), Some(&id("c")));
    // Removing nothing.
    assert!(q.remove(&[id("zzz")]).is_none());
}

#[test]
fn seeded_shuffle_is_deterministic_and_keeps_current() {
    let mut a = Queue::new(ids(&["a", "b", "c", "d", "e", "f", "g", "h"]));
    let mut b = Queue::new(ids(&["a", "b", "c", "d", "e", "f", "g", "h"]));
    a.shuffle_remaining(42);
    b.shuffle_remaining(42);
    assert_eq!(a.items(), b.items());
    assert_eq!(a.current(), Some(&id("a")));
    // Different seed, different order (very likely for 7 items).
    let mut c = Queue::new(ids(&["a", "b", "c", "d", "e", "f", "g", "h"]));
    c.shuffle_remaining(7);
    assert_ne!(a.items(), c.items());
    // All items still present.
    let mut sorted_a: Vec<&str> = a.items().iter().map(|s| s.0.as_str()).collect();
    sorted_a.sort_unstable();
    assert_eq!(sorted_a, vec!["a", "b", "c", "d", "e", "f", "g", "h"]);
}

#[test]
fn status_filters_recompute_index() {
    let mut items = vec![
        QueueItem::new(id("a")),
        QueueItem::new(id("b")),
        QueueItem::new(id("c")),
        QueueItem::new(id("d")),
    ];
    items[1].explicit = true;
    items[2].is_music_video = true;
    items[3].artist_ids = vec!["blocked".to_string()];
    let status = QueueStatus::list_queue(Some("Mix".to_string()), items, 3, 0);
    // Filter explicit: "b" goes, current was "d" (index 3) → new index 2.
    let filtered = status.filter_explicit(true);
    assert_eq!(filtered.items.len(), 3);
    assert_eq!(filtered.index, 2);
    assert_eq!(filtered.items[2].id, id("d"));
    // Filter video too: "c" goes → index 1.
    let filtered = filtered.filter_video(true);
    assert_eq!(filtered.items.len(), 2);
    assert_eq!(filtered.index, 1);
    // Filter blocked artist: "d" goes → only "a" left, index 0.
    let filtered = filtered.filter_blocked_artists(&["blocked".to_string()]);
    assert_eq!(filtered.items.len(), 1);
    assert_eq!(filtered.index, 0);
    // Filtering everything out resets to empty + index 0.
    let all = QueueStatus::list_queue(
        None,
        vec![QueueItem {
            id: id("x"),
            explicit: true,
            is_music_video: false,
            artist_ids: vec![],
        }],
        0,
        0,
    );
    let filtered = all.filter_explicit(true);
    assert!(filtered.items.is_empty());
    assert_eq!(filtered.index, 0);
    // Disabled filters are identity.
    assert_eq!(status.filter_explicit(false), status);
}

#[test]
fn list_queue_start_index_coercion() {
    let items = vec![QueueItem::new(id("a")), QueueItem::new(id("b"))];
    assert_eq!(
        QueueStatus::list_queue(None, items.clone(), 9, 500).index,
        1
    );
    assert_eq!(
        QueueStatus::list_queue(None, items, 0, 500).position_ms,
        500
    );
    assert_eq!(QueueStatus::list_queue(None, vec![], 3, 0).index, 0);
}
