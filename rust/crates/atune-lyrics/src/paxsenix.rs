//! Paxsenix client — port of `lyrics/paxsenix/` (`PaxsenixLyrics.kt`).
//!
//! `https://api.paxsenix.org/` with a caller-supplied Bearer API key
//! (no key is ever hardcoded — the app reads it from settings).
//! `lyrics/lrcget`, `lyrics/musixmatch`, `lyrics/applemusic` and
//! `lyrics/spotify` (the last two via a scored track search), plus
//! the `lyrics.paxsenix.org/api/stats` endpoint.

use std::time::Duration;

use atune_core::{AtuneError, Result};
use serde::Deserialize;

const BASE_URL: &str = "https://api.paxsenix.org/";
const STATS_URL: &str = "https://lyrics.paxsenix.org/api/stats";
const MINIMUM_MATCH_SCORE: i64 = 10;

const LYRICS_CONTENT_KEYS: [&str; 9] = [
    "lyrics",
    "lrc",
    "content",
    "lines",
    "text",
    "plainLyrics",
    "syncedLyrics",
    "line",
    "lyric",
];
const TRACK_ID_KEYS: [&str; 4] = ["id", "trackId", "track_id", "realId"];
const TRACK_TITLE_KEYS: [&str; 4] = ["name", "title", "trackName", "track_name"];
const TRACK_ARTIST_KEYS: [&str; 2] = ["artistName", "artist_name"];
const TRACK_DURATION_KEYS: [&str; 4] =
    ["durationInMillis", "durationMs", "duration_ms", "duration"];

fn network(message: impl Into<String>) -> AtuneError {
    AtuneError::Network(message.into())
}

/// `PaxsenixStats` (`models/PaxsenixStats.kt`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct PaxsenixStats {
    #[serde(rename = "uptime_seconds")]
    pub uptime_seconds: f64,
    #[serde(rename = "started_at")]
    pub started_at: String,
    #[serde(rename = "total_requests")]
    pub total_requests: i64,
    #[serde(rename = "successful_requests")]
    pub successful_requests: i64,
    #[serde(rename = "failed_requests")]
    pub failed_requests: i64,
    #[serde(rename = "overall_success_rate")]
    pub overall_success_rate: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AppleMusicLyricsResponse {
    #[serde(rename = "type", default)]
    pub response_type: Option<String>,
    #[serde(default)]
    pub content: Vec<AppleMusicLine>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AppleMusicLine {
    #[serde(default)]
    pub timestamp: i64,
    #[serde(default)]
    pub text: Vec<AppleMusicWord>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AppleMusicWord {
    pub text: String,
    #[serde(default)]
    pub timestamp: Option<i64>,
}

/// Apple Music timed lines rendered as `[mm:ss.cc]` LRC.
pub fn convert_apple_music_to_lrc(response: &AppleMusicLyricsResponse) -> String {
    response
        .content
        .iter()
        .map(|line| {
            let minutes = line.timestamp / 1_000 / 60;
            let seconds = (line.timestamp / 1_000) % 60;
            let hundredths = (line.timestamp % 1_000) / 10;
            let text = line
                .text
                .iter()
                .map(|word| word.text.trim())
                .collect::<Vec<_>>()
                .join(" ");
            format!("[{minutes:02}:{seconds:02}.{hundredths:02}]{text}")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `parseLyrics`: Apple Music timed JSON first, else the generic
/// JSON extractor.
pub fn parse_lyrics(raw: &str) -> Option<String> {
    if let Ok(timed) = serde_json::from_str::<AppleMusicLyricsResponse>(raw) {
        if !timed.content.is_empty() {
            let lrc = convert_apple_music_to_lrc(&timed);
            if !lrc.trim().is_empty() {
                return Some(lrc);
            }
        }
    }
    clean_json_lyrics(raw)
}

fn clean_json_lyrics(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let payload: serde_json::Value = match serde_json::from_str(trimmed) {
        Ok(payload) => payload,
        Err(_) => return Some(trimmed.to_string()),
    };
    extract_lyrics(&payload)
}

fn is_error_payload(object: &serde_json::Map<String, serde_json::Value>) -> bool {
    if object
        .get("isError")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        return true;
    }
    if object.get("ok").and_then(|v| v.as_bool()) == Some(false) {
        return true;
    }
    match object.get("error") {
        None | Some(serde_json::Value::Null) => false,
        Some(serde_json::Value::Bool(value)) => *value,
        Some(serde_json::Value::String(text)) => !text.trim().is_empty(),
        Some(serde_json::Value::Array(items)) => !items.is_empty(),
        Some(serde_json::Value::Object(map)) => !map.is_empty(),
        Some(serde_json::Value::Number(_)) => true,
    }
}

/// `extractLyrics`: recursive JSON walk for a lyrics payload.
pub fn extract_lyrics(element: &serde_json::Value) -> Option<String> {
    match element {
        serde_json::Value::Null => None,
        serde_json::Value::String(text) => {
            let value = text.trim();
            if value.is_empty() {
                return None;
            }
            if let Ok(nested) = serde_json::from_str::<serde_json::Value>(value) {
                if !nested.is_string() {
                    return extract_lyrics(&nested);
                }
            }
            Some(value.to_string())
        }
        serde_json::Value::Array(items) => {
            let joined = items
                .iter()
                .filter_map(extract_lyrics)
                .collect::<Vec<_>>()
                .join("\n");
            let joined = joined.trim();
            if joined.is_empty() {
                None
            } else {
                Some(joined.to_string())
            }
        }
        serde_json::Value::Object(map) => {
            if is_error_payload(map) {
                return None;
            }
            for key in LYRICS_CONTENT_KEYS {
                if let Some(value) = map.get(key).and_then(extract_lyrics) {
                    return Some(value);
                }
            }
            if let Some(serde_json::Value::Object(metadata)) = map.get("metadata") {
                for key in LYRICS_CONTENT_KEYS {
                    if let Some(value) = metadata.get(key).and_then(extract_lyrics) {
                        return Some(value);
                    }
                }
            }
            if let Some(words) = map.get("words") {
                return match words {
                    serde_json::Value::Array(items) => {
                        let joined = items
                            .iter()
                            .filter_map(extract_lyrics)
                            .collect::<Vec<_>>()
                            .join(" ");
                        let joined = joined.trim();
                        if joined.is_empty() {
                            None
                        } else {
                            Some(joined.to_string())
                        }
                    }
                    other => extract_lyrics(other),
                };
            }
            None
        }
        _ => None,
    }
}

#[derive(Debug, Clone)]
struct TrackCandidate {
    id: String,
    title: String,
    artist: String,
    duration_ms: i64,
}

impl TrackCandidate {
    fn score(
        &self,
        requested_title: &str,
        requested_artist: &str,
        requested_duration_ms: i64,
    ) -> i64 {
        let mut score = 0;
        score += text_match_score(&self.title, requested_title, 20, 10);
        score += text_match_score(&self.artist, requested_artist, 15, 5);
        if requested_duration_ms > 0 && self.duration_ms > 0 {
            let difference = (self.duration_ms - requested_duration_ms).abs();
            score += if difference < 3_000 {
                10
            } else if difference < 10_000 {
                5
            } else {
                0
            };
        }
        score
    }
}

fn text_match_score(candidate: &str, requested: &str, exact: i64, partial: i64) -> i64 {
    if candidate.trim().is_empty() || requested.trim().is_empty() {
        return 0;
    }
    if candidate.eq_ignore_ascii_case(requested) {
        exact
    } else if candidate.to_lowercase().contains(&requested.to_lowercase())
        || requested.to_lowercase().contains(&candidate.to_lowercase())
    {
        partial
    } else {
        0
    }
}

fn first_string(
    object: &serde_json::Map<String, serde_json::Value>,
    keys: &[&str],
) -> Option<String> {
    keys.iter()
        .filter_map(|key| object.get(*key)?.as_str())
        .map(str::trim)
        .find(|text| !text.is_empty())
        .map(str::to_string)
}

fn first_long(object: &serde_json::Map<String, serde_json::Value>, keys: &[&str]) -> Option<i64> {
    keys.iter()
        .filter_map(|key| object.get(*key)?.as_i64())
        .next()
}

fn artist_names(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(text) => Some(text.clone()),
        serde_json::Value::Object(map) => first_string(map, &["name", "artistName", "title"]),
        serde_json::Value::Array(items) => {
            let joined = items
                .iter()
                .filter_map(|artist| match artist {
                    serde_json::Value::String(text) => Some(text.clone()),
                    serde_json::Value::Object(map) => {
                        first_string(map, &["name", "artistName", "title"])
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join(", ");
            if joined.trim().is_empty() {
                None
            } else {
                Some(joined)
            }
        }
        _ => None,
    }
}

fn to_track_candidate(
    object: &serde_json::Map<String, serde_json::Value>,
) -> Option<TrackCandidate> {
    let attributes = object.get("attributes").and_then(|v| v.as_object());
    let details = attributes.unwrap_or(object);
    let id =
        first_string(details, &TRACK_ID_KEYS).or_else(|| first_string(object, &TRACK_ID_KEYS))?;
    let title = first_string(details, &TRACK_TITLE_KEYS)?;
    let artist = first_string(details, &TRACK_ARTIST_KEYS).unwrap_or_else(|| {
        details
            .get("artists")
            .or_else(|| details.get("artist"))
            .and_then(artist_names)
            .unwrap_or_default()
    });
    let duration = first_long(details, &TRACK_DURATION_KEYS).map(|value| {
        if value <= 0 {
            0
        } else if value < 10_000 {
            value * 1_000
        } else {
            value
        }
    });
    Some(TrackCandidate {
        id,
        title,
        artist,
        duration_ms: duration.unwrap_or(0),
    })
}

fn collect_track_candidates(element: &serde_json::Value, out: &mut Vec<TrackCandidate>) {
    match element {
        serde_json::Value::Array(items) => {
            for item in items {
                collect_track_candidates(item, out);
            }
        }
        serde_json::Value::Object(map) => {
            if let Some(candidate) = to_track_candidate(map) {
                out.push(candidate);
            }
            for value in map.values() {
                collect_track_candidates(value, out);
            }
        }
        _ => {}
    }
}

pub struct PaxsenixClient {
    client: reqwest::Client,
    api_key: Option<String>,
    user_agent: String,
}

impl PaxsenixClient {
    /// # Errors
    /// Returns `AtuneError::Network` if the HTTP client cannot be built.
    pub fn new() -> Result<Self> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_millis(15_000))
            .connect_timeout(Duration::from_millis(10_000))
            .build()
            .map_err(|e| AtuneError::Network(e.to_string()))?;
        Ok(Self {
            client,
            api_key: None,
            user_agent: "ArchiveTune".to_string(),
        })
    }

    /// `PaxsenixLyrics.setApiKey` — the key comes from the app's
    /// settings, never from a hardcoded value.
    pub fn set_api_key(&mut self, api_key: &str) {
        let key = api_key.trim().to_string();
        self.api_key = if key.is_empty() { None } else { Some(key) };
    }

    /// `PaxsenixLyrics.setUserAgent(appName, versionName)`.
    pub fn set_user_agent(&mut self, app_name: &str, version_name: &str) {
        self.user_agent = format!("{app_name}/{version_name}");
    }

    async fn api_body(&self, path: &str, query: &[(&str, String)]) -> Result<String> {
        let key = self
            .api_key
            .clone()
            .ok_or_else(|| network("Paxsenix API key is not configured"))?;
        let mut url = reqwest::Url::parse(&format!("{BASE_URL}{path}"))
            .map_err(|e| AtuneError::Network(e.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            for (name, value) in query {
                pairs.append_pair(name, value);
            }
        }
        let response = self
            .client
            .get(url)
            .header("Authorization", format!("Bearer {key}"))
            .header("Accept", "application/json, text/plain, */*")
            .header("Accept-Language", "en-US,en;q=0.9")
            .header("User-Agent", &self.user_agent)
            .send()
            .await
            .map_err(|e| AtuneError::Network(e.to_string()))?;
        let status = response.status().as_u16();
        let body = response
            .text()
            .await
            .map_err(|e| AtuneError::Network(e.to_string()))?;
        if !(200..300).contains(&status) {
            return Err(network(format!(
                "Paxsenix request failed with HTTP {status}"
            )));
        }
        Ok(body)
    }

    async fn search_track_id(
        &self,
        path: &str,
        title: &str,
        artist: &str,
        duration_ms: i64,
    ) -> Result<Option<String>> {
        let raw = self
            .api_body(path, &[("q", format!("{title} {artist}"))])
            .await?;
        let payload: serde_json::Value =
            serde_json::from_str(&raw).map_err(|e| AtuneError::Parse {
                context: "paxsenix",
                message: e.to_string(),
            })?;
        let mut candidates: Vec<TrackCandidate> = Vec::new();
        collect_track_candidates(&payload, &mut candidates);
        let best = candidates
            .iter()
            .map(|candidate| (candidate, candidate.score(title, artist, duration_ms)))
            .max_by_key(|(_, score)| *score)
            .filter(|(_, score)| *score >= MINIMUM_MATCH_SCORE)
            .map(|(candidate, _)| candidate.id.clone());
        Ok(best)
    }

    /// `PaxsenixLyrics.getLyrics` — `lyrics/lrcget`.
    ///
    /// # Errors
    /// Returns `AtuneError::Parse` ("Lyrics unavailable") when nothing
    /// is found, `AtuneError::Network` when the key is missing or the
    /// request fails.
    pub async fn get_lyrics(
        &self,
        title: &str,
        artist: &str,
        duration_seconds: i64,
    ) -> Result<String> {
        let _ = duration_seconds;
        let raw = self
            .api_body("lyrics/lrcget", &[("q", format!("{title} {artist}"))])
            .await?;
        parse_lyrics(&raw).ok_or_else(|| AtuneError::Parse {
            context: "paxsenix",
            message: format!("Lyrics unavailable from Paxsenix for {title}"),
        })
    }

    /// `PaxsenixLyrics.getMusixmatchLyrics`.
    ///
    /// # Errors
    /// Same taxonomy as [`PaxsenixClient::get_lyrics`].
    pub async fn get_musixmatch_lyrics(
        &self,
        title: &str,
        artist: &str,
        duration_seconds: i64,
    ) -> Result<String> {
        let raw = self
            .api_body(
                "lyrics/musixmatch",
                &[
                    ("t", title.to_string()),
                    ("a", artist.to_string()),
                    ("d", duration_seconds.to_string()),
                ],
            )
            .await?;
        parse_lyrics(&raw).ok_or_else(|| AtuneError::Parse {
            context: "paxsenix",
            message: "Musixmatch lyrics unavailable".to_string(),
        })
    }

    /// `PaxsenixLyrics.getAppleMusicLyrics`.
    ///
    /// # Errors
    /// Same taxonomy as [`PaxsenixClient::get_lyrics`].
    pub async fn get_apple_music_lyrics(
        &self,
        title: &str,
        artist: &str,
        duration_seconds: i64,
    ) -> Result<String> {
        let song_id = self
            .search_track_id(
                "apple-music/search",
                title,
                artist,
                duration_seconds.max(0) * 1_000,
            )
            .await?
            .ok_or_else(|| AtuneError::Parse {
                context: "paxsenix",
                message: "Apple Music lyrics unavailable".to_string(),
            })?;
        let raw = self
            .api_body("lyrics/applemusic", &[("id", song_id)])
            .await?;
        parse_lyrics(&raw).ok_or_else(|| AtuneError::Parse {
            context: "paxsenix",
            message: "Apple Music lyrics unavailable".to_string(),
        })
    }

    /// `PaxsenixLyrics.getSpotifyLyrics`.
    ///
    /// # Errors
    /// Same taxonomy as [`PaxsenixClient::get_lyrics`].
    pub async fn get_spotify_lyrics(
        &self,
        title: &str,
        artist: &str,
        duration_seconds: i64,
    ) -> Result<String> {
        let track_id = self
            .search_track_id(
                "spotify/search",
                title,
                artist,
                duration_seconds.max(0) * 1_000,
            )
            .await?
            .ok_or_else(|| AtuneError::Parse {
                context: "paxsenix",
                message: "Spotify lyrics unavailable".to_string(),
            })?;
        let raw = self.api_body("lyrics/spotify", &[("id", track_id)]).await?;
        parse_lyrics(&raw).ok_or_else(|| AtuneError::Parse {
            context: "paxsenix",
            message: "Spotify lyrics unavailable".to_string(),
        })
    }

    /// `PaxsenixLyrics.getAllLyrics` — the first lyrics, if any.
    pub async fn get_all_lyrics(&self, title: &str, artist: &str, duration: i64) -> Vec<String> {
        match self.get_lyrics(title, artist, duration).await {
            Ok(lyrics) => vec![lyrics],
            Err(_) => Vec::new(),
        }
    }

    /// `PaxsenixLyrics.getStats`.
    ///
    /// # Errors
    /// Returns `AtuneError::Network` on transport or non-2xx failure
    /// and `AtuneError::Parse` on a malformed response.
    pub async fn get_stats(&self) -> Result<PaxsenixStats> {
        let response = self
            .client
            .get(STATS_URL)
            .header("User-Agent", &self.user_agent)
            .send()
            .await
            .map_err(|e| AtuneError::Network(e.to_string()))?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(network(format!(
                "Paxsenix stats request failed with HTTP {status}"
            )));
        }
        let text = response
            .text()
            .await
            .map_err(|e| AtuneError::Network(e.to_string()))?;
        serde_json::from_str(&text).map_err(|e| AtuneError::Parse {
            context: "paxsenix",
            message: e.to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::panic
    )]
    // Tests may unwrap/index/panic; production code must not (AGENT.md §6).
    use super::*;

    #[test]
    fn apple_music_to_lrc_and_extract() {
        let raw = r#"{"type":"lyrics","content":[
            {"timestamp":1500,"text":[{"text":"Hello"}]},
            {"timestamp":5000,"text":[{"text":"world"},{"text":"!"}]}
        ]}"#;
        assert_eq!(
            parse_lyrics(raw).as_deref(),
            Some("[00:01.50]Hello\n[00:05.00]world !")
        );
        // Kotlin's `extractLyrics` only walks the content keys, then
        // `metadata`, then `words` — `data`/`result` are NOT content
        // keys, so a payload nested under them yields nothing.
        let nested = r#"{"data":{"result":{"lyrics":"[00:01.00]one\n[00:02.00]two"}}}"#;
        assert!(extract_lyrics(&serde_json::from_str(nested).unwrap()).is_none());
        let via_content = r#"{"content":{"lyrics":"[00:01.00]one\n[00:02.00]two"}}"#;
        assert_eq!(
            extract_lyrics(&serde_json::from_str(via_content).unwrap()).as_deref(),
            Some("[00:01.00]one\n[00:02.00]two")
        );
        let error = r#"{"ok":false,"error":"not found"}"#;
        assert!(extract_lyrics(&serde_json::from_str(error).unwrap()).is_none());
        let words = r#"{"words":[{"text":"a"},{"text":"b"}]}"#;
        assert_eq!(
            extract_lyrics(&serde_json::from_str(words).unwrap()).as_deref(),
            Some("a b")
        );
        let plain = "just plain lyrics";
        assert_eq!(parse_lyrics(plain).as_deref(), Some("just plain lyrics"));
    }

    #[test]
    fn track_candidate_scoring() {
        let candidate = TrackCandidate {
            id: "123".to_string(),
            title: "Bohemian Rhapsody".to_string(),
            artist: "Queen".to_string(),
            duration_ms: 354_000,
        };
        assert!(candidate.score("Bohemian Rhapsody", "Queen", 354_000) >= MINIMUM_MATCH_SCORE);
        assert_eq!(candidate.score("Other Song", "Other", 354_000), 10);
    }
}
