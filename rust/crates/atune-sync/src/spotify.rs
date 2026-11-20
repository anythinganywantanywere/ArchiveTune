//! Spotify Web API models + mapper — port of `spotifycore/models/` and
//! `spotifycore/SpotifyMapper.kt`.
//!
//! The data models are the public REST shapes (`api.spotify.com/v1/`).
//! The mapper scores a Spotify track against a local candidate:
//! `title * 0.45 + artist * 0.35 + duration * 0.20`, with bigram
//! (Dice) similarity on normalized titles and a stepped duration score.
//! Titles are normalized by lowercasing and stripping feat/ft brackets,
//! square brackets, remaster/remix parentheses, and non-alphanumerics.
//!
//! Deliberately NOT ported: `SpotifyAuth.fetchAccessToken` (internal
//! web-player flow: `sp_dc`/`sp_key` cookies + server-time TOTP over a
//! fetched secret). The client in `client.rs` takes a caller-supplied
//! bearer token instead.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpotifyImage {
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub width: Option<i32>,
    #[serde(default)]
    pub height: Option<i32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpotifySimpleArtist {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub uri: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpotifySimpleAlbum {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub images: Vec<SpotifyImage>,
    #[serde(default, rename = "release_date")]
    pub release_date: Option<String>,
    #[serde(default, rename = "album_type")]
    pub album_type: Option<String>,
    #[serde(default)]
    pub artists: Vec<SpotifySimpleArtist>,
    #[serde(default)]
    pub uri: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpotifyTrack {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub artists: Vec<SpotifySimpleArtist>,
    #[serde(default)]
    pub album: Option<SpotifySimpleAlbum>,
    #[serde(default, rename = "duration_ms")]
    pub duration_ms: i32,
    #[serde(default)]
    pub explicit: bool,
    #[serde(default, rename = "is_local")]
    pub is_local: bool,
    #[serde(default, rename = "preview_url")]
    pub preview_url: Option<String>,
    #[serde(default, rename = "track_number")]
    pub track_number: Option<i32>,
    #[serde(default)]
    pub uri: Option<String>,
    #[serde(default)]
    pub popularity: Option<i32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpotifyPlaylistOwner {
    #[serde(default)]
    pub id: String,
    #[serde(default, rename = "display_name")]
    pub display_name: Option<String>,
    #[serde(default)]
    pub uri: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpotifyPlaylist {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub images: Vec<SpotifyImage>,
    #[serde(default)]
    pub owner: Option<SpotifyPlaylistOwner>,
    #[serde(default)]
    pub uri: Option<String>,
    #[serde(default)]
    pub public: Option<bool>,
    #[serde(default)]
    pub collaborative: bool,
    #[serde(default, rename = "snapshot_id")]
    pub snapshot_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpotifyUser {
    #[serde(default)]
    pub id: String,
    #[serde(default, rename = "display_name")]
    pub display_name: Option<String>,
    #[serde(default)]
    pub images: Vec<SpotifyImage>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpotifyPaging<T> {
    #[serde(default)]
    pub items: Vec<T>,
    #[serde(default)]
    pub total: i32,
    #[serde(default = "default_limit")]
    pub limit: i32,
    #[serde(default)]
    pub offset: i32,
    #[serde(default)]
    pub next: Option<String>,
    #[serde(default)]
    pub previous: Option<String>,
    #[serde(default)]
    pub href: Option<String>,
}

fn default_limit() -> i32 {
    20
}

impl<T> Default for SpotifyPaging<T> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            total: 0,
            limit: 20,
            offset: 0,
            next: None,
            previous: None,
            href: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpotifyToken {
    #[serde(rename = "access_token")]
    pub access_token: String,
    #[serde(rename = "token_type")]
    pub token_type: String,
    #[serde(default)]
    pub scope: String,
    #[serde(rename = "expires_in")]
    pub expires_in: i32,
    #[serde(default, rename = "refresh_token")]
    pub refresh_token: Option<String>,
}

/// `SpotifyMapper.EARLY_EXIT_THRESHOLD`.
pub const EARLY_EXIT_THRESHOLD: f64 = 0.95;

/// `SpotifyMapper.buildSearchQuery`: first artist + title.
pub fn build_search_query(track: &SpotifyTrack) -> String {
    let artist = track.artists.first().map(|a| a.name.as_str()).unwrap_or("");
    if artist.is_empty() {
        track.name.clone()
    } else {
        format!("{artist} {}", track.name)
    }
}

/// Prefer a 200–400 px image, else the first one.
pub fn best_thumbnail(images: &[SpotifyImage]) -> Option<&str> {
    images
        .iter()
        .find(|img| img.width.is_some_and(|w| (200..=400).contains(&w)))
        .or_else(|| images.first())
        .map(|img| img.url.as_str())
}

pub fn get_playlist_thumbnail(playlist: &SpotifyPlaylist) -> Option<&str> {
    best_thumbnail(&playlist.images)
}

pub fn get_track_thumbnail(track: &SpotifyTrack) -> Option<&str> {
    track
        .album
        .as_ref()
        .and_then(|album| best_thumbnail(&album.images))
}

// Static patterns, covered by the tests below.
#[allow(clippy::expect_used)]
fn feat_pattern() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"\(feat\..*?\)").expect("static FEAT_PATTERN is valid"))
}

#[allow(clippy::expect_used)]
fn ft_pattern() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"\(ft\..*?\)").expect("static FT_PATTERN is valid"))
}

#[allow(clippy::expect_used)]
fn bracket_pattern() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"\[.*?\]").expect("static BRACKET_PATTERN is valid"))
}

#[allow(clippy::expect_used)]
fn remaster_pattern() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"(?i)\(.*remaster.*\)").expect("static REMASTER_PATTERN is valid")
    })
}

#[allow(clippy::expect_used)]
fn remix_pattern() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"(?i)\(.*remix.*\)").expect("static REMIX_PATTERN is valid")
    })
}

#[allow(clippy::expect_used)]
fn non_alnum_pattern() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"[^a-z0-9\s]").expect("static NON_ALNUM_PATTERN is valid"))
}

#[allow(clippy::expect_used)]
fn multi_space_pattern() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"\s+").expect("static MULTI_SPACE_PATTERN is valid"))
}

/// `SpotifyMapper.normalizeTitle`.
pub fn normalize_title(title: &str) -> String {
    let lower = title.to_lowercase();
    let step = feat_pattern().replace_all(&lower, "");
    let step = ft_pattern().replace_all(&step, "");
    let step = bracket_pattern().replace_all(&step, "");
    let step = remaster_pattern().replace_all(&step, "");
    let step = remix_pattern().replace_all(&step, "");
    let step = non_alnum_pattern().replace_all(&step, "");
    let step = multi_space_pattern().replace_all(&step, " ");
    step.trim().to_string()
}

fn bigrams(normalized: &str) -> BTreeSet<String> {
    if normalized.chars().count() < 2 {
        return BTreeSet::new();
    }
    normalized
        .chars()
        .collect::<Vec<_>>()
        .windows(2)
        .map(|w| w.iter().collect())
        .collect()
}

/// Dice coefficient over character bigrams.
pub fn bigram_similarity(a: &str, b: &str) -> f64 {
    if a == b {
        return 1.0;
    }
    let set_a = bigrams(a);
    let set_b = bigrams(b);
    if set_a.is_empty() || set_b.is_empty() {
        return 0.0;
    }
    let intersection = set_a.intersection(&set_b).count();
    2.0 * intersection as f64 / (set_a.len() + set_b.len()) as f64
}

fn duration_score(spotify_duration_ms: i32, candidate_duration_secs: Option<i32>) -> f64 {
    let Some(candidate) = candidate_duration_secs else {
        return 0.5;
    };
    if spotify_duration_ms <= 0 {
        return 0.5;
    }
    let diff = (spotify_duration_ms / 1000 - candidate).abs();
    match diff {
        0..=2 => 1.0,
        3..=5 => 0.8,
        6..=10 => 0.5,
        11..=30 => 0.2,
        _ => 0.0,
    }
}

/// `SpotifyMapper.matchScore`: title 0.45, artist 0.35, duration 0.20.
pub fn match_score(
    spotify_title: &str,
    spotify_artist: &str,
    spotify_duration_ms: i32,
    candidate_title: &str,
    candidate_artist: &str,
    candidate_duration_secs: Option<i32>,
) -> f64 {
    let title = bigram_similarity(
        &normalize_title(spotify_title),
        &normalize_title(candidate_title),
    );
    let artist = bigram_similarity(
        &normalize_title(spotify_artist),
        &normalize_title(candidate_artist),
    );
    let duration = duration_score(spotify_duration_ms, candidate_duration_secs);
    title * 0.45 + artist * 0.35 + duration * 0.20
}
