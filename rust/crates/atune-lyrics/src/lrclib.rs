//! LRCLib client — port of `lyrics/lrclib/` (`LrcLib.kt` +
//! `models/Track.kt`). Public API at `https://lrclib.net`, no auth.
//! Timeouts match Kotlin: 15 s request / 10 s connect / 15 s socket.

use std::time::Duration;

use atune_core::{AtuneError, Result};
use serde::Deserialize;

const BASE_URL: &str = "https://lrclib.net";
/// `LrcLib.MAX_DURATION_DELTA_SECONDS`.
const MAX_DURATION_DELTA_SECONDS: i64 = 2;

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Track {
    pub id: i32,
    pub track_name: String,
    pub artist_name: String,
    pub duration: f64,
    pub plain_lyrics: Option<String>,
    pub synced_lyrics: Option<String>,
}

impl Track {
    pub fn matches_duration(&self, duration: i64) -> bool {
        duration == -1 || (self.duration as i64 - duration).abs() <= MAX_DURATION_DELTA_SECONDS
    }

    pub fn preferred_lyrics(&self) -> Option<&str> {
        self.synced_lyrics
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                self.plain_lyrics
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
            })
    }
}

/// `List<Track>.bestMatchingFor(duration)` — closest duration within 2 s.
pub fn best_matching_for(tracks: &[Track], duration: i64) -> Option<&Track> {
    if tracks.is_empty() {
        return None;
    }
    if duration == -1 {
        return tracks
            .iter()
            .find(|t| t.synced_lyrics.is_some())
            .or_else(|| tracks.first());
    }
    tracks
        .iter()
        .min_by_key(|t| (t.duration as i64 - duration).abs())
        .filter(|t| (t.duration as i64 - duration).abs() <= MAX_DURATION_DELTA_SECONDS)
}

/// `List<Track>.bestMatchingFor(duration, trackName, artistName)` — used
/// when the duration is unknown (-1): string-similarity ranking, needs a
/// mean similarity above 0.6.
pub fn best_matching_by_name<'a>(
    tracks: &'a [Track],
    track_name: &str,
    artist_name: &str,
) -> Option<&'a Track> {
    if tracks.is_empty() {
        return None;
    }
    let name = track_name.trim().to_lowercase();
    let artist = artist_name.trim().to_lowercase();
    let best = tracks.iter().max_by(|a, b| {
        score(a, &name, &artist)
            .partial_cmp(&score(b, &name, &artist))
            .unwrap_or(std::cmp::Ordering::Equal)
    })?;
    let mean = (similarity(&name, &best.track_name.trim().to_lowercase())
        + similarity(&artist, &best.artist_name.trim().to_lowercase()))
        / 2.0;
    if mean > 0.6 {
        Some(best)
    } else {
        None
    }
}

fn score(track: &Track, name: &str, artist: &str) -> f64 {
    let mut score = (similarity(name, &track.track_name.trim().to_lowercase())
        + similarity(artist, &track.artist_name.trim().to_lowercase()))
        / 2.0;
    if track.synced_lyrics.is_some() {
        score += 0.1;
    }
    score
}

/// `LrcLib.calculateStringSimilarity` / `Track.calculateSimilarity`.
pub fn similarity(a: &str, b: &str) -> f64 {
    if a == b {
        return 1.0;
    }
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let contains: f64 = if a.contains(b) || b.contains(a) {
        0.8
    } else {
        0.0
    };
    let max_len = a.chars().count().max(b.chars().count());
    let distance = levenshtein(a, b);
    let distance_score = 1.0 - (distance as f64 / max_len as f64);
    contains.max(distance_score)
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        if let Some(slot) = cur.first_mut() {
            *slot = i + 1;
        }
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            let deletion = prev.get(j + 1).copied().unwrap_or(0) + 1;
            let insertion = cur.get(j).copied().unwrap_or(0) + 1;
            let substitution = prev.get(j).copied().unwrap_or(0) + cost;
            if let Some(slot) = cur.get_mut(j + 1) {
                *slot = deletion.min(insertion).min(substitution);
            }
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev.get(b.len()).copied().unwrap_or(0)
}

pub struct LrcLibClient {
    client: reqwest::Client,
}

impl LrcLibClient {
    /// # Errors
    /// Returns `AtuneError::Network` if the HTTP client cannot be built.
    pub fn new() -> Result<Self> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_millis(15_000))
            .connect_timeout(Duration::from_millis(10_000))
            .build()
            .map_err(|e| AtuneError::Network(e.to_string()))?;
        Ok(Self { client })
    }

    /// `LrcLib.queryLyrics` — `GET /api/search`, usable tracks only.
    ///
    /// # Errors
    /// Returns `AtuneError::Network` on transport failure and
    /// `AtuneError::Parse` on a malformed response.
    pub async fn search(
        &self,
        title: &str,
        artist: &str,
        album: Option<&str>,
    ) -> Result<Vec<Track>> {
        let mut url = reqwest::Url::parse(&format!("{BASE_URL}/api/search"))
            .map_err(|e| AtuneError::Network(e.to_string()))?;
        url.query_pairs_mut()
            .append_pair("track_name", title)
            .append_pair("artist_name", artist);
        if let Some(album) = album {
            url.query_pairs_mut().append_pair("album_name", album);
        }
        let text = self
            .client
            .get(url)
            .send()
            .await
            .map_err(|e| AtuneError::Network(e.to_string()))?
            .error_for_status()
            .map_err(|e| AtuneError::Network(e.to_string()))?
            .text()
            .await
            .map_err(|e| AtuneError::Network(e.to_string()))?;
        let tracks: Vec<Track> = serde_json::from_str(&text).map_err(|e| AtuneError::Parse {
            context: "lrclib",
            message: e.to_string(),
        })?;
        Ok(tracks
            .into_iter()
            .filter(|t| {
                t.synced_lyrics
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty())
                    || t.plain_lyrics
                        .as_deref()
                        .is_some_and(|s| !s.trim().is_empty())
            })
            .collect())
    }

    /// `LrcLib.getLyrics` — best track's preferred (synced, else plain)
    /// lyrics. `duration_secs` is -1 when unknown.
    ///
    /// # Errors
    /// Returns `AtuneError::NotImplemented`-style `Parse` ("Lyrics
    /// unavailable") when no track matches, mirroring the Kotlin
    /// `IllegalStateException("Lyrics unavailable")`.
    pub async fn get_lyrics(
        &self,
        title: &str,
        artist: &str,
        duration_secs: i64,
        album: Option<&str>,
    ) -> Result<String> {
        let tracks = self.search(title, artist, album).await?;
        let track = if duration_secs == -1 {
            best_matching_by_name(&tracks, title, artist)
                .or_else(|| best_matching_for(&tracks, duration_secs))
        } else {
            best_matching_for(&tracks, duration_secs)
        };
        track
            .and_then(Track::preferred_lyrics)
            .map(str::to_string)
            .ok_or_else(|| AtuneError::Parse {
                context: "lrclib",
                message: "Lyrics unavailable".to_string(),
            })
    }
}
