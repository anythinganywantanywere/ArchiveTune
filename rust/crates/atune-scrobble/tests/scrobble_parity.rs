//! M5 parity tests: MD5 vectors (RFC 1321), Last.fm apiSig, endpoint
//! normalization, scrobble timer, metadata normalization.
#![allow(clippy::expect_used, clippy::indexing_slicing, clippy::panic)]
// Tests may expect/index/panic; production code must not (AGENT.md §6).
use atune_scrobble::{
    api_sig, default_scrobble_delay_ms, legacy_auth_token, md5_hex, normalize_endpoint,
    normalize_scrobble_metadata, RuntimeConfig, ScrobbleTimer, DEFAULT_API_ENDPOINT,
    LIBREFM_API_ENDPOINT,
};
use std::collections::BTreeMap;

#[test]
fn md5_matches_rfc1321_vectors() {
    assert_eq!(md5_hex(""), "d41d8cd98f00b204e9800998ecf8427e");
    assert_eq!(md5_hex("a"), "0cc175b9c0f1b6a831c399e269772661");
    assert_eq!(md5_hex("abc"), "900150983cd24fb0d6963f7d28e17f72");
    assert_eq!(
        md5_hex("message digest"),
        "f96b697d7cb7938d525a2f31aaf161d0"
    );
    assert_eq!(
        md5_hex("abcdefghijklmnopqrstuvwxyz"),
        "c3fcd3d76192e4007dfb496cca67e13b"
    );
    assert_eq!(
        md5_hex("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789"),
        "d174ab98d277d9f5a5611c2c9f419d9f"
    );
    assert_eq!(
        md5_hex("12345678901234567890123456789012345678901234567890123456789012345678901234567890"),
        "57edf4a22be3c955ac49da2e2107b67a"
    );
}

#[test]
fn api_sig_matches_reference() {
    // Reference computed with Python hashlib (see PARITY.md).
    let params: BTreeMap<String, String> = [
        ("method", "track.scrobble"),
        ("api_key", "TESTKEY"),
        ("artist[0]", "Queen"),
        ("sk", "SESSION"),
        ("timestamp[0]", "1700000000"),
        ("track[0]", "Bohemian Rhapsody"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    assert_eq!(
        api_sig(&params, "TESTSECRET"),
        "3028717b076c38e8926a1530314c5b3a"
    );
    // Key order in the map must not matter.
    let reversed: BTreeMap<String, String> = params.into_iter().rev().collect();
    assert_eq!(
        api_sig(&reversed, "TESTSECRET"),
        "3028717b076c38e8926a1530314c5b3a"
    );
}

#[test]
fn legacy_auth_token_matches_reference() {
    assert_eq!(
        legacy_auth_token("TestUser", "hunter2"),
        "f12da2de8a1140b031e5ece049f3c14f"
    );
}

#[test]
fn normalize_endpoint_cases() {
    assert_eq!(
        normalize_endpoint("https://ws.audioscrobbler.com/2.0/").expect("valid"),
        DEFAULT_API_ENDPOINT
    );
    assert_eq!(
        normalize_endpoint("https://libre.fm").expect("valid"),
        LIBREFM_API_ENDPOINT
    );
    assert_eq!(
        normalize_endpoint("https://example.com/custom/").expect("valid"),
        "https://example.com/custom/"
    );
    assert!(normalize_endpoint("ftp://example.com/2.0/").is_err());
    assert!(normalize_endpoint("https://example.com/2.0/?q=1").is_err());
    assert!(normalize_endpoint("not a url").is_err());
}

#[test]
fn runtime_config_has_no_hardcoded_fallback() {
    let cfg = RuntimeConfig::new(DEFAULT_API_ENDPOINT, "KEY", "SECRET").expect("valid");
    assert!(cfg.is_initialized());
    let empty = RuntimeConfig::new(DEFAULT_API_ENDPOINT, "", "").expect("valid");
    assert!(!empty.is_initialized());
}

#[test]
fn scrobble_delay_math() {
    // 355 s song: 50% = 177.5 s, under the 180 s cap.
    assert_eq!(default_scrobble_delay_ms(355), Some(177_500));
    // 600 s song: 50% = 300 s, capped at 180 s.
    assert_eq!(default_scrobble_delay_ms(600), Some(180_000));
    // At/below the 30 s minimum: no scrobble.
    assert_eq!(default_scrobble_delay_ms(30), None);
    assert_eq!(default_scrobble_delay_ms(10), None);
    assert_eq!(default_scrobble_delay_ms(31), Some(15_500));
}

#[test]
fn scrobble_timer_pause_resume() {
    let mut timer = ScrobbleTimer::new();
    assert!(!timer.start(355, 1_000));
    assert!(timer.active);
    assert_eq!(timer.remaining_ms, 177_500);
    // Pause after 7.5 s of listening: 170 s remain.
    timer.pause(8_500);
    assert!(!timer.active);
    assert_eq!(timer.remaining_ms, 170_000);
    timer.resume(20_000);
    assert!(timer.is_due(190_000));
    assert!(!timer.is_due(189_999));
    timer.stop();
    assert!(!timer.active);
    assert_eq!(timer.remaining_ms, 0);
    // Too-short song: timer never starts.
    let mut short = ScrobbleTimer::new();
    assert!(!short.start(20, 0));
    assert!(!short.active);
}

#[test]
fn normalize_scrobble_metadata_cases() {
    let artists = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let (title, artist) = normalize_scrobble_metadata(
        "Bohemian Rhapsody (feat. Angelina Jordan)",
        &artists(&["Queen"]),
    );
    assert_eq!(title, "Bohemian Rhapsody");
    assert_eq!(artist, "Queen, Angelina Jordan");
    let (title, artist) = normalize_scrobble_metadata("Song - feat. A & B", &artists(&["Main"]));
    assert_eq!(title, "Song");
    assert_eq!(artist, "Main, A, B");
    // No feat: unchanged.
    let (title, artist) = normalize_scrobble_metadata("Plain Song", &artists(&["Queen"]));
    assert_eq!(title, "Plain Song");
    assert_eq!(artist, "Queen");
    // Featured artist already listed: no duplicate.
    let (title, artist) = normalize_scrobble_metadata("Song (feat. Queen)", &artists(&["Queen"]));
    assert_eq!(title, "Song");
    assert_eq!(artist, "Queen");
}
