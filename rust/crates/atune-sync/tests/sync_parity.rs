//! M6 parity tests: Spotify mapper + backup archive inspection.
//! Fixtures in `fixtures/backup/` were built by the test author from
//! the BackupArchiveRepository layout (not a real user backup).
#![allow(clippy::expect_used, clippy::indexing_slicing, clippy::panic)]
// Tests may expect/index/panic; production code must not (AGENT.md §6).
use atune_sync::spotify::{
    bigram_similarity, build_search_query, match_score, normalize_title, SpotifyTrack,
};
use atune_sync::BackupArchive;

fn fixture_bytes(dir: &str, name: &str) -> Vec<u8> {
    std::fs::read(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../fixtures")
            .join(dir)
            .join(name),
    )
    .expect("fixture present")
}

fn track(name: &str, artist: &str, duration_ms: i32) -> SpotifyTrack {
    serde_json::from_value(serde_json::json!({
        "id": "x", "name": name,
        "artists": [{"name": artist}],
        "duration_ms": duration_ms,
    }))
    .expect("track parses")
}

#[test]
fn normalize_title_strips_noise() {
    assert_eq!(
        normalize_title("Bohemian Rhapsody (Remastered 2011)"),
        "bohemian rhapsody"
    );
    assert_eq!(normalize_title("Song (feat. X) [Official Video]"), "song");
    assert_eq!(normalize_title("Track (Club Remix)"), "track");
    assert_eq!(normalize_title("  Hello   World!  "), "hello world");
}

#[test]
fn bigram_similarity_cases() {
    assert_eq!(bigram_similarity("abc", "abc"), 1.0);
    assert!((bigram_similarity("abc", "abd") - 0.5).abs() < f64::EPSILON);
    assert_eq!(bigram_similarity("a", "b"), 0.0);
    assert_eq!(bigram_similarity("", ""), 1.0);
}

#[test]
fn match_score_weights() {
    // Identical title/artist/duration: 1.0.
    let s = match_score(
        "Bohemian Rhapsody",
        "Queen",
        355_000,
        "Bohemian Rhapsody",
        "Queen",
        Some(355),
    );
    assert!((s - 1.0).abs() < 1e-9);
    // Remastered variant normalizes to the same title.
    let s = match_score(
        "Bohemian Rhapsody (Remastered 2011)",
        "Queen",
        355_000,
        "Bohemian Rhapsody",
        "Queen",
        Some(355),
    );
    assert!((s - 1.0).abs() < 1e-9);
    // Duration 60 s off: duration score 0, so 0.45 + 0.35 = 0.8.
    let s = match_score(
        "Bohemian Rhapsody",
        "Queen",
        355_000,
        "Bohemian Rhapsody",
        "Queen",
        Some(295),
    );
    assert!((s - 0.8).abs() < 1e-9);
    // Unknown duration: 0.5 duration score → 0.45 + 0.35 + 0.1 = 0.9.
    let s = match_score(
        "Bohemian Rhapsody",
        "Queen",
        355_000,
        "Bohemian Rhapsody",
        "Queen",
        None,
    );
    assert!((s - 0.9).abs() < 1e-9);
}

#[test]
fn build_search_query_cases() {
    let t = track("Bohemian Rhapsody", "Queen", 355_000);
    assert_eq!(build_search_query(&t), "Queen Bohemian Rhapsody");
    let no_artist = SpotifyTrack {
        id: "x".to_string(),
        name: "Solo".to_string(),
        artists: vec![],
        album: None,
        duration_ms: 1000,
        explicit: false,
        is_local: false,
        preview_url: None,
        track_number: None,
        uri: None,
        popularity: None,
    };
    assert_eq!(build_search_query(&no_artist), "Solo");
}

#[test]
fn backup_archive_inspection() {
    let bytes = fixture_bytes("backup", "full.zip");
    let archive = BackupArchive::inspect(&bytes).expect("backup parses");
    assert!(archive.categories.settings);
    assert!(archive.categories.modules);
    assert!(archive.categories.library);
    assert!(archive.categories.downloads);
    assert!(archive.entries.contains(&"settings.xml".to_string()));
    let settings = BackupArchive::settings_xml(&bytes).expect("settings read");
    assert!(settings.is_some_and(|s| s.contains("theme")));
    let modules = BackupArchive::modules_json(&bytes).expect("modules read");
    assert!(modules.is_some_and(|s| s.contains("org.example.my-provider")));
}

#[test]
fn backup_settings_only() {
    let bytes = fixture_bytes("backup", "settings-only.zip");
    let archive = BackupArchive::inspect(&bytes).expect("backup parses");
    assert!(archive.categories.settings);
    assert!(!archive.categories.modules);
    assert!(!archive.categories.library);
    assert!(BackupArchive::modules_json(&bytes).expect("read").is_none());
}
