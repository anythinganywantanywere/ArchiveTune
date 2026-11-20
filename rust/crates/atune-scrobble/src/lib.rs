//! atune-scrobble — Last.fm / libre.fm scrobbling (M5) +
//! ListenBrainz submits.
//! Kotlin: `lastfm/` (2 files, 346 lines: `LastFM.kt`,
//! `models/Authentication.kt`) + `ScrobbleManager.kt` (timer + metadata
//! normalization) + `ListenBrainzManager.kt` (submit-listens).
//! Secrets (Last.fm keys, ListenBrainz token): never hardcoded —
//! env / `local.properties` / gitignored file only (AGENT.md §0.5).
#![forbid(unsafe_code)]
pub mod client;
pub mod listenbrainz;
pub mod md5;
pub mod timer;
pub use client::{
    api_sig, legacy_auth_token, normalize_endpoint, Authentication, LastFmClient, LastFmError,
    LastFmException, RuntimeConfig, Session, TokenResponse, DEFAULT_API_ENDPOINT,
    LIBREFM_API_ENDPOINT,
};
pub use listenbrainz::{
    playing_now_payload, single_payload, ListenBrainzClient, ListenBrainzTrack,
    MIN_LISTEN_TIMESTAMP_SECS, SUBMISSION_CLIENT, SUBMIT_LISTENS_URL,
};
pub use md5::{md5, md5_hex};
pub use timer::{
    default_scrobble_delay_ms, normalize_scrobble_metadata, scrobble_delay_ms, ScrobbleTimer,
};

/// A single scrobble (one track, one timestamp).
pub struct Scrobble {
    pub artist: String,
    pub track: String,
    pub timestamp_secs: i64,
    pub album: Option<String>,
    pub track_number: Option<i32>,
    pub duration_secs: Option<i32>,
}
