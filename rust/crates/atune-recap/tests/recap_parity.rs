//! Recap parity tests: seed an in-memory `Store` (v41 schema) with
//! hand-built play history and assert the recap against expectations
//! computed by hand from the Kotlin queries in `RecapDao.kt` /
//! `ObserveRecapUseCase.kt` / `RecapActionsUseCase.kt` / `RecapText.kt`.
//!
//! Covered: the year-window edges (start-inclusive, end-exclusive, the
//! `+1 ms` end rule), eligibility (podcast / zero playTime / blocked
//! artist, song- and album-level), top-5 ranking and its tie-breaks,
//! monthly top artist (first row per month wins), habits (streak,
//! peaks with ties resolving to the earliest), empty history, month
//! mode, text formatting, and the portable actions.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]
// Tests may unwrap/index/panic; production code must not (AGENT.md §6).

use atune_recap::actions::{eligible_song_ids, menu, play_index, share_chapter, RecapMenu};
use atune_recap::models::{RecapChapter, RecapEntry, RecapEntryKind};
use atune_recap::observe::compute_recap;
use atune_recap::repository::RecapRepository;
use atune_recap::text::{RecapAppearance, RecapText};
use atune_store::Store;
use chrono::{NaiveDate, NaiveDateTime};

fn ms(year: i32, month: u32, day: u32, hour: u32, min: u32) -> i64 {
    NaiveDate::from_ymd_opt(year, month, day)
        .unwrap()
        .and_hms_opt(hour, min, 0)
        .unwrap()
        .and_utc()
        .timestamp_millis()
}

fn dt(year: i32, month: u32, day: u32, hour: u32, min: u32, sec: u32, nano: u32) -> NaiveDateTime {
    NaiveDate::from_ymd_opt(year, month, day)
        .unwrap()
        .and_hms_nano_opt(hour, min, sec, nano)
        .unwrap()
}

/// The "2026 mix" fixture (see the module docs for the hand-computed
/// expectations). `now` is 2026-06-15 12:00:00.500000123 — sub-millisecond
/// nanos, so `RecapRepository.load` adds 1 ms to the window end.
fn seed_mix(store: &Store) {
    let conn = store.conn();
    conn.execute_batch(
        "
        INSERT INTO song (id, title, titleOverride, duration, explicit, liked, totalPlayTime, isMusicVideo, isPodcast, isLocal, thumbnailUrl, albumId) VALUES
          ('s1', 'Song One', 0, 200000, 0, 0, 0, 0, 0, 0, 'http://art/s1', 'al1'),
          ('s2', 'Song Two', 0, 300000, 0, 0, 0, 0, 0, 0, 'http://art/s2', 'al1'),
          ('s3', 'Song Three', 0, 200000, 0, 0, 0, 0, 1, 0, 'http://art/s3', NULL),
          ('s4', 'Song Four', 0, 200000, 0, 0, 0, 0, 0, 0, 'http://art/s4', NULL),
          ('s5', 'Song Five', 0, 240000, 0, 0, 0, 0, 0, 0, 'http://art/s5', 'al2');
        INSERT INTO artist (id, name, lastUpdateTime, isLocal, thumbnailUrl, blockedAt) VALUES
          ('a1', 'Artist A', 0, 0, 'http://art/a1', NULL),
          ('a2', 'Artist B', 0, 0, 'http://art/a2', NULL),
          ('a3', 'Blocked Artist', 0, 0, 'http://art/a3', 1000),
          ('aa1', 'Album Artist', 0, 0, 'http://art/aa1', NULL);
        INSERT INTO album (id, title, songCount, duration, explicit, lastUpdateTime, isLocal, thumbnailUrl) VALUES
          ('al1', 'Album One', 2, 500000, 0, 0, 0, 'http://art/al1'),
          ('al2', 'Album Two', 1, 240000, 0, 0, 0, 'http://art/al2');
        INSERT INTO song_artist_map (songId, artistId, position) VALUES
          ('s1', 'a1', 0), ('s2', 'a1', 0), ('s2', 'a2', 1),
          ('s3', 'a2', 0), ('s4', 'a3', 0), ('s5', 'a1', 0);
        INSERT INTO song_album_map (songId, albumId, \"index\") VALUES
          ('s1', 'al1', 0), ('s2', 'al1', 1), ('s5', 'al2', 0);
        INSERT INTO album_artist_map (albumId, artistId, \"order\") VALUES
          ('al1', 'aa1', 0), ('al2', 'a3', 0);
        ",
    )
    .unwrap();
    let events: [(i64, &str, i64, i64); 14] = [
        (1, "s1", ms(2025, 12, 31, 23, 0), 600_000), // previous year
        (2, "s2", ms(2026, 1, 1, 0, 0), 30_000),     // exactly window start
        (3, "s1", ms(2026, 1, 5, 10, 0), 180_000),
        (4, "s1", ms(2026, 1, 5, 11, 0), 120_000),
        (5, "s1", ms(2026, 1, 6, 10, 0), 60_000),
        (6, "s1", ms(2026, 1, 6, 10, 0), 0), // zero playTime
        (7, "s2", ms(2026, 2, 10, 20, 0), 300_000),
        (8, "s2", ms(2026, 2, 10, 21, 0), 300_000),
        (9, "s3", ms(2026, 2, 10, 20, 0), 1_000_000), // podcast
        (10, "s4", ms(2026, 2, 11, 10, 0), 1_000_000), // blocked artist
        (11, "s5", ms(2026, 3, 1, 9, 0), 240_000),
        (12, "s1", ms(2027, 1, 1, 0, 0), 999_000), // next year start
        (13, "s1", ms(2026, 6, 15, 12, 0) + 500, 60_000), // exactly now
        (14, "s2", ms(2026, 6, 15, 12, 0) + 501, 60_000), // 1 ms after now
    ];
    for (id, song, timestamp, play_time) in events {
        conn.execute(
            "INSERT INTO event (id, songId, timestamp, playTime) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![id, song, timestamp, play_time],
        )
        .unwrap();
    }
}

fn mix_now() -> NaiveDateTime {
    dt(2026, 6, 15, 12, 0, 0, 500_000_123)
}

#[test]
fn year_window_totals_and_ranking() {
    let store = Store::open_in_memory().unwrap();
    seed_mix(&store);
    let result = compute_recap(&store, 2026, None, mix_now()).unwrap();
    let data = &result.data;
    // Eligible: s1 420_000 (4 plays), s2 630_000 (3), s5 240_000 (1).
    assert_eq!(data.milliseconds, 1_290_000);
    assert_eq!(data.plays, 8);
    assert_eq!(data.distinct_tracks, 3);
    assert_eq!(data.year, 2026);
    assert_eq!(data.month, None);
    assert_eq!(
        data.through_date,
        NaiveDate::from_ymd_opt(2026, 6, 15).unwrap()
    );
    // Ranking: ms desc, plays desc, id asc.
    assert_eq!(
        data.songs.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
        vec!["s2", "s1", "s5"]
    );
    assert_eq!(data.songs[0].milliseconds, 630_000);
    assert_eq!(data.songs[0].subtitle, "Artist A, Artist B");
    assert_eq!(data.songs[1].subtitle, "Artist A");
    assert_eq!(data.songs[0].artwork.as_deref(), Some("http://art/s2"));
    // Artists: a1 1_290_000 (8 plays — s1, s2 and s5 are all a1's),
    // a2 630_000 (3).
    assert_eq!(
        data.artists
            .iter()
            .map(|e| e.id.as_str())
            .collect::<Vec<_>>(),
        vec!["a1", "a2"]
    );
    assert_eq!(data.artists[0].milliseconds, 1_290_000);
    assert_eq!(data.artists[0].plays, 8);
    // Albums: only al1 (al2's artist is blocked).
    assert_eq!(data.albums.len(), 1);
    assert_eq!(data.albums[0].id, "al1");
    assert_eq!(data.albums[0].milliseconds, 1_050_000);
    assert_eq!(data.albums[0].subtitle, "Album Artist");
    // Years: first eligible event is 2025-12-31 (firstTimestamp has no
    // window), so the list runs 2026 down to 2025.
    assert_eq!(result.years, vec![2026, 2025]);
    // All ten chapters: songs, artists and albums are non-empty.
    assert_eq!(
        data.chapters,
        vec![
            RecapChapter::Intro,
            RecapChapter::Time,
            RecapChapter::Track,
            RecapChapter::Songs,
            RecapChapter::Artists,
            RecapChapter::Albums,
            RecapChapter::Months,
            RecapChapter::Habits,
            RecapChapter::Summary,
            RecapChapter::End,
        ]
    );
}

#[test]
fn year_window_months_and_habits() {
    let store = Store::open_in_memory().unwrap();
    seed_mix(&store);
    let data = &compute_recap(&store, 2026, None, mix_now()).unwrap().data;
    // Monthly buckets: Jan 390_000, Feb 600_000, Mar 240_000, Jun 60_000.
    let monthly: Vec<i64> = data.months.iter().map(|m| m.milliseconds).collect();
    assert_eq!(
        monthly,
        vec![390_000, 600_000, 240_000, 0, 0, 60_000, 0, 0, 0, 0, 0, 0]
    );
    // Months 1..=6 available (current year, up to June); later not.
    assert_eq!(
        data.months.iter().map(|m| m.available).collect::<Vec<_>>(),
        vec![true, true, true, true, true, true, false, false, false, false, false, false]
    );
    // Top artist per month: Jan a1 (390k), Feb a1 (tie 600k/2 plays with
    // a2, id asc wins), Mar a1, Jun a1.
    assert_eq!(data.months[0].artist.as_ref().unwrap().id, "a1");
    assert_eq!(data.months[1].artist.as_ref().unwrap().id, "a1");
    assert_eq!(data.months[2].artist.as_ref().unwrap().id, "a1");
    assert_eq!(data.months[3].artist, None);
    assert_eq!(data.months[5].artist.as_ref().unwrap().id, "a1");
    assert_eq!(data.months[5].artist.as_ref().unwrap().milliseconds, 60_000);
    // Habits: 6 active days; longest streak 2 (Jan 5-6); busiest Feb;
    // most-listened weekday Tuesday (2); most-listened hour 20 (tie
    // with 21, earliest wins).
    assert_eq!(data.habits.active_days, 6);
    assert_eq!(data.habits.longest_streak, 2);
    assert_eq!(data.habits.busiest_month, Some(2));
    assert_eq!(data.habits.weekday, Some(2));
    assert_eq!(data.habits.hour, Some(20));
}

#[test]
fn empty_history() {
    let store = Store::open_in_memory().unwrap();
    let result = compute_recap(&store, 2026, None, mix_now()).unwrap();
    let data = &result.data;
    assert_eq!(data.milliseconds, 0);
    assert_eq!(data.plays, 0);
    assert_eq!(data.distinct_tracks, 0);
    assert!(data.songs.is_empty());
    assert!(data.artists.is_empty());
    assert!(data.albums.is_empty());
    assert!(data.months.iter().all(|m| m.milliseconds == 0));
    assert!(data.months.iter().all(|m| m.artist.is_none()));
    assert_eq!(data.habits.active_days, 0);
    assert_eq!(data.habits.longest_streak, 0);
    assert_eq!(data.habits.busiest_month, None);
    assert_eq!(data.habits.weekday, None);
    assert_eq!(data.habits.hour, None);
    assert_eq!(result.years, vec![2026]);
    // No TRACK/SONGS/ARTISTS/ALBUMS chapters without ranked rows.
    assert_eq!(
        data.chapters,
        vec![
            RecapChapter::Intro,
            RecapChapter::Time,
            RecapChapter::Months,
            RecapChapter::Habits,
            RecapChapter::Summary,
            RecapChapter::End,
        ]
    );
}

#[test]
fn month_mode_february() {
    let store = Store::open_in_memory().unwrap();
    seed_mix(&store);
    let data = &compute_recap(&store, 2026, Some(2), mix_now())
        .unwrap()
        .data;
    assert_eq!(data.month, Some(2));
    assert_eq!(data.milliseconds, 600_000);
    assert_eq!(data.plays, 2);
    assert_eq!(data.distinct_tracks, 1);
    assert_eq!(data.songs.len(), 1);
    assert_eq!(data.songs[0].id, "s2");
    // Artists tie again (a1/a2, 600k, 2 plays) -> a1 first.
    assert_eq!(data.artists[0].id, "a1");
    assert_eq!(data.artists[1].id, "a2");
    assert_eq!(data.albums[0].id, "al1");
    // Habits from the single Feb 10 day.
    assert_eq!(data.habits.active_days, 1);
    assert_eq!(data.habits.longest_streak, 1);
    assert_eq!(data.habits.busiest_month, Some(2));
    assert_eq!(data.habits.weekday, Some(2));
    assert_eq!(data.habits.hour, Some(20));
    // The 12-month list still exists; only February has play time.
    assert_eq!(data.months[1].milliseconds, 600_000);
    assert!(data
        .months
        .iter()
        .enumerate()
        .all(|(i, m)| i == 1 || m.milliseconds == 0));
}

#[test]
fn month_mode_invalid() {
    let store = Store::open_in_memory().unwrap();
    assert!(compute_recap(&store, 2026, Some(0), mix_now()).is_err());
    assert!(compute_recap(&store, 2026, Some(13), mix_now()).is_err());
}

#[test]
fn end_plus_one_ms_rule() {
    // One song, one event stamped exactly at `now`.
    let store = Store::open_in_memory().unwrap();
    let conn = store.conn();
    let at_now = ms(2026, 6, 15, 12, 0);
    conn.execute_batch(
        "INSERT INTO song (id, title, titleOverride, duration, explicit, liked, totalPlayTime, isMusicVideo, isPodcast, isLocal) \
         VALUES ('s1', 'Song One', 0, 200000, 0, 0, 0, 0, 0, 0);",
    )
    .unwrap();
    conn.execute(
        "INSERT INTO event (id, songId, timestamp, playTime) VALUES (1, 's1', ?1, 60000)",
        rusqlite::params![at_now],
    )
    .unwrap();
    // `now` exactly on the millisecond: until == now, end-exclusive,
    // so the event is outside the window.
    let exact = dt(2026, 6, 15, 12, 0, 0, 0);
    let data = &compute_recap(&store, 2026, None, exact).unwrap().data;
    assert_eq!(data.plays, 0);
    // `now` 500 ms later (sub-millisecond nanos): until = now_ms + 1,
    // so the event at the old `now` is inside.
    let later = exact + chrono::Duration::milliseconds(500);
    let data = &compute_recap(&store, 2026, None, later).unwrap().data;
    assert_eq!(data.plays, 1);
    assert_eq!(data.milliseconds, 60_000);
}

#[test]
fn repository_songs_order_and_missing() {
    let store = Store::open_in_memory().unwrap();
    seed_mix(&store);
    let repo = RecapRepository::new(&store);
    let songs = repo
        .songs(&["s2".to_string(), "gone".to_string(), "s1".to_string()])
        .unwrap();
    assert_eq!(
        songs.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
        vec!["s2", "s1"]
    );
    assert!(repo.song("gone").unwrap().is_none());
    assert!(repo.song_has_blocked_artist("s4").unwrap());
    assert!(!repo.song_has_blocked_artist("s1").unwrap());
}

#[test]
fn text_formatting() {
    let text = RecapText::new();
    assert_eq!(text.number(1_290_000), "1,290,000");
    assert_eq!(text.number(0), "0");
    assert_eq!(text.number(999), "999");
    assert_eq!(text.minutes(1_290_000), "21 min");
    assert_eq!(text.plays(1), "1 play");
    assert_eq!(text.plays(8), "8 plays");
    assert_eq!(text.plays(0), "0 plays");
    assert_eq!(text.days(1), "1 day");
    assert_eq!(text.days(2), "2 days");
    assert_eq!(text.month(1, false).unwrap(), "January");
    assert_eq!(text.month(1, true).unwrap(), "Jan");
    assert_eq!(text.month(12, false).unwrap(), "December");
    assert!(text.month(0, false).is_err());
    assert_eq!(text.period(2026, None).unwrap(), "2026");
    assert_eq!(text.period(2026, Some(2)).unwrap(), "February 2026");
    assert_eq!(text.chapter_title(RecapChapter::Track), "Your top track");
    assert_eq!(
        text.chapter_title(RecapChapter::Intro),
        "This is your year in music."
    );
    assert_eq!(
        text.chapter_title(RecapChapter::End),
        "There is even more to hear."
    );
    // 12-hour clock.
    let text12 = RecapText::new().with_24h(false);
    let store = Store::open_in_memory().unwrap();
    seed_mix(&store);
    let data = &compute_recap(&store, 2026, None, mix_now()).unwrap().data;
    let facts = text.facts(data).unwrap();
    assert_eq!(facts.len(), 5);
    assert_eq!(
        facts[0],
        atune_recap::text::RecapFact {
            label: "Days with music".to_string(),
            value: "6".to_string(),
        }
    );
    assert_eq!(facts[1].value, "2 days");
    assert_eq!(facts[2].value, "February");
    assert_eq!(facts[3].value, "Tuesday");
    assert_eq!(facts[4].value, "20:00");
    assert_eq!(text12.facts(data).unwrap()[4].value, "8 PM");
    assert_eq!(
        text.streak_statement(data),
        "Your longest listening streak was 2 days."
    );
    assert_eq!(text.period_for(data).unwrap(), "2026 · Year so far");
    assert_eq!(
        text.month_listening(
            &compute_recap(&store, 2026, Some(2), mix_now())
                .unwrap()
                .data
        )
        .unwrap(),
        "You listened for 10 minutes in February."
    );
    // Past year: no "so far".
    let past = &compute_recap(&store, 2025, None, mix_now()).unwrap().data;
    assert_eq!(text.period_for(past).unwrap(), "2025");
}

#[test]
fn appearance_scenes() {
    assert!(RecapAppearance::scene(RecapChapter::Intro).light);
    assert!(!RecapAppearance::scene(RecapChapter::Time).light);
    assert!(!RecapAppearance::scene(RecapChapter::Artists).light);
    assert_eq!(
        RecapAppearance::scene(RecapChapter::Songs),
        RecapAppearance::scene(RecapChapter::Summary)
    );
    // 2026 mod 3 == 1 -> second atmosphere row.
    assert_eq!(RecapAppearance::atmosphere(2026)[0], 0xFFF5_9A3Cu32 as i32);
    assert_eq!(RecapAppearance::atmosphere(2027)[0], 0xFF5B_8CF0u32 as i32);
    assert_eq!(RecapAppearance::atmosphere(2025)[0], 0xFFF7_C948u32 as i32);
}

#[test]
fn actions_share_chapter_and_play() {
    let store = Store::open_in_memory().unwrap();
    seed_mix(&store);
    let year = &compute_recap(&store, 2026, None, mix_now()).unwrap().data;
    assert_eq!(
        share_chapter(year, RecapChapter::Songs),
        RecapChapter::Songs
    );
    assert_eq!(share_chapter(year, RecapChapter::Time), RecapChapter::Time);
    // Month recap: always SUMMARY, whatever the chapter.
    let month = &compute_recap(&store, 2026, Some(2), mix_now())
        .unwrap()
        .data;
    assert_eq!(
        share_chapter(month, RecapChapter::Songs),
        RecapChapter::Summary
    );
    // Whole-year recap, chapter not in the story (empty history has no
    // TRACK chapter): SUMMARY.
    let empty = &compute_recap(&Store::open_in_memory().unwrap(), 2026, None, mix_now())
        .unwrap()
        .data;
    assert_eq!(
        share_chapter(empty, RecapChapter::Track),
        RecapChapter::Summary
    );

    let ids = eligible_song_ids(&store, year).unwrap();
    assert_eq!(
        ids,
        vec!["s2".to_string(), "s1".to_string(), "s5".to_string()]
    );
    assert_eq!(play_index(&ids, None).unwrap(), 0);
    assert_eq!(play_index(&ids, Some("s1")).unwrap(), 1);
    assert!(play_index(&ids, Some("gone")).is_err());
    // A recap of only the podcast song has no eligible songs.
    let mut podcast_only = year.clone();
    podcast_only.songs = vec![RecapEntry {
        id: "s3".to_string(),
        title: "Song Three".to_string(),
        subtitle: String::new(),
        artwork: None,
        milliseconds: 1_000_000,
        plays: 1,
        kind: RecapEntryKind::Song,
    }];
    assert!(eligible_song_ids(&store, &podcast_only).is_err());
}

#[test]
fn actions_menu_and_alias() {
    let store = Store::open_in_memory().unwrap();
    seed_mix(&store);
    store
        .conn()
        .execute_batch(
            "INSERT INTO local_music_alias (sourceId, targetId, kind) VALUES
             ('a-old', 'a1', 'artist'), ('al-old', 'al1', 'album');",
        )
        .unwrap();
    let song_entry = RecapEntry {
        id: "s1".to_string(),
        title: String::new(),
        subtitle: String::new(),
        artwork: None,
        milliseconds: 0,
        plays: 0,
        kind: RecapEntryKind::Song,
    };
    assert!(matches!(menu(&store, &song_entry).unwrap(), RecapMenu::SongMenu(s) if s.id == "s1"));
    let artist_entry = RecapEntry {
        id: "a-old".to_string(),
        ..song_entry.clone()
    };
    let artist_entry = RecapEntry {
        kind: RecapEntryKind::Artist,
        ..artist_entry
    };
    assert!(
        matches!(menu(&store, &artist_entry).unwrap(), RecapMenu::ArtistMenu(a) if a.id == "a1")
    );
    let album_entry = RecapEntry {
        id: "al-old".to_string(),
        kind: RecapEntryKind::Album,
        ..song_entry.clone()
    };
    assert!(
        matches!(menu(&store, &album_entry).unwrap(), RecapMenu::AlbumMenu(a) if a.id == "al1")
    );
    let gone = RecapEntry {
        id: "gone".to_string(),
        kind: RecapEntryKind::Song,
        ..song_entry
    };
    assert!(menu(&store, &gone).is_err());
}
