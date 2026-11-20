//! M2-player parity tests: PlayerResponse parsing (model only —
//! stream resolution waits for Q3).
#![allow(clippy::expect_used, clippy::indexing_slicing, clippy::panic)]
// Tests may expect/panic; production code must not (AGENT.md §6).
use atune_innertube::{parse_player_response, PlayerSummary};

const FIXTURE: &str = include_str!("../../../../fixtures/innertube/player-fJ9rUzIMcZQ.raw.json");

const SYNTHETIC_OK: &str = r#"{
  "playabilityStatus": {"status": "OK"},
  "playerConfig": {"audioConfig": {"loudnessDb": -7.5, "perceptualLoudnessDb": -3.0}},
  "videoDetails": {"videoId": "fJ9rUzIMcZQ", "title": "Bohemian Rhapsody", "author": "Queen", "lengthSeconds": "359"},
  "streamingData": {
    "expiresInSeconds": 21540,
    "adaptiveFormats": [
      {"itag": 140, "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"", "bitrate": 128000, "audioQuality": "AUDIO_QUALITY_MEDIUM", "audioSampleRate": 44100, "contentLength": "12345678", "url": "https://example.invalid/audio", "loudnessDb": -7.5},
      {"itag": 251, "mimeType": "audio/webm; codecs=\"opus\"", "bitrate": 160000, "audioQuality": "AUDIO_QUALITY_MEDIUM", "signatureCipher": "s=abc&sp=sig&url=https://example.invalid/opus"},
      {"itag": 22, "mimeType": "video/mp4; codecs=\"avc1.64001F, mp4a.40.2\"", "bitrate": 2000000, "width": 1280, "height": 720, "url": "https://example.invalid/video"}
    ]
  },
  "playbackTracking": {"videostatsPlaybackUrl": {"baseUrl": "https://example.invalid/stats"}}
}"#;

#[test]
fn anonymous_player_fixture_is_unplayable_but_parses() {
    let summary = parse_player_response(FIXTURE).expect("fixture parses");
    assert_eq!(summary.playability.as_deref(), Some("UNPLAYABLE"));
    assert!(!summary.playable());
    assert_eq!(summary.video_id.as_deref(), Some("fJ9rUzIMcZQ"));
    assert_eq!(
        summary.title.as_deref(),
        Some("Bohemian Rhapsody (Digital Remaster)")
    );
    assert_eq!(summary.author.as_deref(), Some("Queen"));
    assert_eq!(summary.length_seconds, Some(359));
    // No streams, no loudness without poToken.
    assert!(summary.audio_formats.is_empty());
    assert!(summary.video_formats.is_empty());
    assert_eq!(summary.loudness_db, None);
    assert_eq!(summary.perceptual_loudness_db, None);
}

#[test]
fn synthetic_ok_response_parses_audio_config_and_formats() {
    let summary: PlayerSummary = parse_player_response(SYNTHETIC_OK).expect("synthetic parses");
    assert!(summary.playable());
    assert_eq!(summary.loudness_db, Some(-7.5));
    assert_eq!(summary.perceptual_loudness_db, Some(-3.0));
    assert_eq!(summary.length_seconds, Some(359));
    assert_eq!(summary.audio_formats.len(), 2);
    assert_eq!(summary.video_formats.len(), 1);
    let itag140 = &summary.audio_formats[0];
    assert_eq!(itag140.itag, 140);
    assert!(itag140.has_url);
    assert!(!itag140.needs_decipher);
    assert_eq!(itag140.loudness_db, Some(-7.5));
    // Cipher-only format: no direct URL, needs the decipher.
    let itag251 = &summary.audio_formats[1];
    assert_eq!(itag251.itag, 251);
    assert!(!itag251.has_url);
    assert!(itag251.needs_decipher);
    assert_eq!(
        summary.playback_tracking_url.as_deref(),
        Some("https://example.invalid/stats")
    );
}

#[test]
fn invalid_json_is_a_parse_error() {
    assert!(parse_player_response("{not json").is_err());
    // Empty object parses (tolerant model) but is not playable.
    let summary = parse_player_response("{}").expect("empty object parses");
    assert!(!summary.playable());
}
