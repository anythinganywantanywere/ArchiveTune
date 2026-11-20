//! M4 parity tests: `LyricsUtils` parsing + LRCLib/KuGou fixtures.
//! Fixtures in `fixtures/lyrics/` were fetched live (anonymous, no PII):
//! `lrclib-bohemian-rhapsody.json` (20 tracks), Kugou song/lyrics
//! search JSONs, and the decoded Kugou LRC (74 lines).
#![allow(clippy::expect_used, clippy::indexing_slicing, clippy::panic)]
// Tests may expect/index/panic; production code must not (AGENT.md §6).
use atune_lyrics::kugou::{decode_download, DownloadLyricsResponse};
use atune_lyrics::lrclib::{best_matching_for, Track};
use atune_lyrics::{
    display_lyrics_text, find_current_line_index, has_word_synced_lyrics,
    insert_instrumental_breaks, is_line_synced_lrc, is_qrc, is_ttml, lyrics_or_not_found,
    normalize_lyrics_text, parse_lyrics, parse_qrc, parse_ttml, LyricsEntry, LYRICS_NOT_FOUND,
};

fn fixture(name: &str) -> String {
    std::fs::read_to_string(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../fixtures/lyrics")
            .join(name),
    )
    .expect("fixture present")
}

fn lrclib_tracks() -> Vec<Track> {
    serde_json::from_str(&fixture("lrclib-bohemian-rhapsody.json")).expect("fixture parses")
}

#[test]
fn line_synced_lrc_parses() {
    let entries =
        parse_lyrics("[00:01.33] Is this the real life?\n[00:07.27] Caught in a landslide\n");
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].time, 1330);
    assert_eq!(entries[0].text, "Is this the real life?");
    assert_eq!(entries[1].time, 7270);
}

#[test]
fn multi_timestamp_line_expands() {
    let entries = parse_lyrics("[00:01.00][00:05.00] Chorus\n[00:10.00] Verse\n");
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[0].time, 1000);
    assert_eq!(entries[1].time, 5000);
    assert_eq!(entries[2].time, 10_000);
    assert_eq!(entries[0].text, "Chorus");
}

#[test]
fn metadata_lines_are_ignored() {
    let entries = parse_lyrics("[ti:Bohemian Rhapsody]\n[ar:Queen]\n[00:01.00] Line\n");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].text, "Line");
}

#[test]
fn enhanced_lrc_word_timings() {
    let entries =
        parse_lyrics("[00:01.00] <00:01.00>Hel<00:01.50>lo <00:02.00>world\n[00:05.00] Next\n");
    assert_eq!(entries.len(), 2);
    let first = &entries[0];
    assert_eq!(first.time, 1000);
    assert_eq!(first.text, "Hello world");
    let words = first.words.as_ref().expect("words present");
    assert_eq!(words.len(), 3);
    assert_eq!(words[0].text, "Hel");
    assert!((words[0].start_time - 1.0).abs() < f64::EPSILON);
    assert!((words[0].end_time - 1.5).abs() < f64::EPSILON);
    assert!(
        (words[2].end_time - 5.0).abs() < f64::EPSILON,
        "last word ends at next line"
    );
}

#[test]
fn yrc_millisecond_lines_parse() {
    let entries = parse_lyrics("[1234,5678] First line\n[9000,1000] Second\n");
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].time, 1234);
    assert_eq!(entries[0].text, "First line");
    assert_eq!(entries[1].time, 9000);
}

#[test]
fn qrc_word_timings_parse() {
    let qrc =
        "[0,5000]Hel(0,200)lo(200,300) world(500,400)\n[6000,4000]Next(6000,500) line(6500,500)\n";
    assert!(is_qrc(qrc));
    let entries = parse_qrc(qrc);
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].time, 0);
    assert_eq!(entries[0].text, "Hello world");
    let words = entries[0].words.as_ref().expect("words present");
    assert_eq!(words.len(), 3);
    assert!((words[0].end_time - 0.2).abs() < f64::EPSILON);
    assert_eq!(entries[1].time, 6000);
}

#[test]
fn same_timestamp_second_line_becomes_translation() {
    let entries = parse_lyrics("[00:01.00] Hello\n[00:01.00] Halo\n[00:05.00] World\n");
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].text, "Hello");
    assert_eq!(
        entries[0].provider_translation_text.as_deref(),
        Some("Halo")
    );
}

#[test]
fn instrumental_breaks_follow_thresholds() {
    let entries = vec![
        LyricsEntry::new(10_000, "First vocal"),
        LyricsEntry::new(20_000, "Last vocal"),
    ];
    let with = insert_instrumental_breaks(&entries, 40_000);
    assert_eq!(with.len(), 4);
    assert!(with[0].is_instrumental);
    assert_eq!(with[0].time, 1000);
    assert_eq!(with[0].duration_ms, 9000);
    assert!(with[3].is_instrumental);
    assert_eq!(with[3].time, 22_500);
    // No intro when the first vocal starts before the 5 s threshold.
    let early = vec![LyricsEntry::new(3_000, "Early")];
    assert_eq!(insert_instrumental_breaks(&early, 40_000).len(), 2);
}

#[test]
fn find_current_line_index_binary_search() {
    let entries = vec![
        LyricsEntry::new(1000, "a"),
        LyricsEntry::new(5000, "b"),
        LyricsEntry::new(9000, "c"),
    ];
    assert_eq!(find_current_line_index(&entries, 0, 300), 0);
    assert_eq!(find_current_line_index(&entries, 5200, 300), 1);
    assert_eq!(find_current_line_index(&entries, 20_000, 300), 2);
    assert_eq!(find_current_line_index(&[], 0, 300), -1);
}

#[test]
fn ttml_subset_parses_paragraphs_and_spans() {
    let ttml = r#"<?xml version="1.0" encoding="UTF-8"?>
<tt xmlns="http://www.w3.org/ns/ttml"><body><div>
<p begin="00:00:01.330" end="00:00:07.270"><span begin="00:00:01.330" end="00:00:03.000">Is this</span> <span begin="00:00:03.000" end="00:00:07.270">the real life?</span></p>
<p begin="7.27s" dur="8.21s">Caught in a landslide</p>
</div></body></tt>"#;
    assert!(is_ttml(ttml));
    let entries = parse_ttml(ttml);
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].time, 1330);
    assert_eq!(entries[0].text, "Is this the real life?");
    assert_eq!(entries[0].words.as_ref().map(|w| w.len()), Some(2));
    assert_eq!(entries[1].time, 7270);
    assert_eq!(entries[1].duration_ms, 8210);
}

#[test]
fn ttml_plain_seconds_times_parse() {
    // Apple TTML uses plain seconds for sub-minute times
    // (`begin="0.000"`); the subset parser used to drop those lines
    // because it only accepted colon times and suffixed offsets.
    let ttml = r#"<tt xmlns="http://www.w3.org/ns/ttml"><body><div>
<p begin="0.000" end="2.906"><span begin="0.000" end="0.458">Is</span> <span begin="0.458" end="2.906">this</span></p>
<p begin="61.636" end="64.234">Put a gun against his head</p>
<p begin="1:05.000" end="1:08.000">Mama</p>
</div></body></tt>"#;
    let entries = parse_ttml(ttml);
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[0].time, 0);
    assert_eq!(entries[0].text, "Is this");
    assert_eq!(entries[0].words.as_ref().map(|w| w.len()), Some(2));
    assert_eq!(entries[1].time, 61_636);
    assert_eq!(entries[2].time, 65_000);
}

#[test]
fn display_and_normalize() {
    assert_eq!(
        normalize_lyrics_text("\u{feff}[00:01.00] Hi\n"),
        "[00:01.00] Hi"
    );
    assert_eq!(
        display_lyrics_text("[00:01.00] Hello\n[00:05.00] World\n"),
        "Hello\nWorld"
    );
    assert_eq!(display_lyrics_text("plain\nlyrics\n"), "plain\nlyrics");
    assert_eq!(display_lyrics_text(""), "");
    assert_eq!(lyrics_or_not_found(""), LYRICS_NOT_FOUND);
    assert!(is_line_synced_lrc("[00:01.00] x\n"));
    assert!(has_word_synced_lyrics("[00:01.00] <00:01.00>word\n"));
}

#[test]
fn lrclib_fixture_best_match_and_parse() {
    let tracks = lrclib_tracks();
    assert_eq!(tracks.len(), 20);
    let best = best_matching_for(&tracks, 355).expect("match for 355");
    assert_eq!(best.id, 7_510_479);
    assert_eq!(best.track_name, "Bohemian Rhapsody");
    let best360 = best_matching_for(&tracks, 360).expect("match for 360");
    assert_eq!(best360.id, 7_359_105);
    // No track within 2 s of 100 s.
    assert!(best_matching_for(&tracks, 100).is_none());
    let synced = best.synced_lyrics.as_deref().expect("synced lyrics");
    let entries = parse_lyrics(synced);
    assert!(!entries.is_empty());
    assert_eq!(entries[0].time, 1330);
    assert_eq!(
        entries[0].text,
        "Is this the real life? Is this just fantasy?"
    );
    assert!(entries.windows(2).all(|w| w[0].time <= w[1].time), "sorted");
}

#[test]
fn kugou_fixture_decodes_and_parses() {
    let raw = fixture("kugou-bohemian-rhapsody.lrc");
    let response: DownloadLyricsResponse =
        serde_json::from_str(&raw).expect("download json parses");
    let decoded = decode_download(&response).expect("base64 decodes");
    assert!(decoded.starts_with("[id:$00000000]"));
    let entries = parse_lyrics(&decoded);
    assert_eq!(entries.len(), 64);
    assert_eq!(entries[0].time, 0);
    assert_eq!(entries[0].text, "Bohemian Rhapsody - Queen");
    assert_eq!(entries[entries.len() - 1].time, 343_360);
    assert_eq!(entries[entries.len() - 1].text, "Any way the wind blows");
}
