//! SimpMusic client — port of `lyrics/simpmusic/` (`SimpMusicLyrics.kt`
//! + `models/LyricsResponse.kt`).
//!
//! `GET https://api-lyrics.simpmusic.org/v1/<videoId>`; success iff
//! the response `type` is `"success"`. Keyed by YouTube video id
//! (the app passes the song id straight through).

use std::time::Duration;

use atune_core::{AtuneError, Result};
use serde::Deserialize;

const BASE_URL: &str = "https://api-lyrics.simpmusic.org/v1/";

fn not_found() -> AtuneError {
    AtuneError::Parse {
        context: "simpmusic",
        message: "Lyrics unavailable".to_string(),
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct LyricsData {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(rename = "videoId", default)]
    pub video_id: Option<String>,
    #[serde(rename = "songTitle", default)]
    pub title: Option<String>,
    #[serde(rename = "artistName", default)]
    pub artist: Option<String>,
    #[serde(rename = "albumName", default)]
    pub album: Option<String>,
    #[serde(rename = "durationSeconds", default)]
    pub duration: Option<i64>,
    #[serde(rename = "syncedLyrics", default)]
    pub synced_lyrics: Option<String>,
    #[serde(rename = "plainLyric", default)]
    pub plain_lyrics: Option<String>,
    #[serde(rename = "richSyncLyrics", default)]
    pub rich_sync_lyrics: Option<String>,
    #[serde(default)]
    pub vote: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct ApiResponse {
    #[serde(rename = "type", default)]
    response_type: Option<String>,
    #[serde(default)]
    data: Vec<LyricsData>,
}

impl ApiResponse {
    fn success(&self) -> bool {
        self.response_type.as_deref() == Some("success")
    }
}

/// Pick the best track: closest duration when one is known and
/// there is more than one track, else the first.
pub fn best_match(tracks: &[LyricsData], duration: i64) -> Option<&LyricsData> {
    if tracks.is_empty() {
        return None;
    }
    if duration > 0 && tracks.len() > 1 {
        tracks
            .iter()
            .min_by_key(|track| (track.duration.unwrap_or(0) - duration).abs())
    } else {
        tracks.first()
    }
}

pub struct SimpMusicClient {
    client: reqwest::Client,
}

impl SimpMusicClient {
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

    /// `SimpMusicLyrics.getLyricsByVideoId` — the tracks for a video,
    /// or an empty list on any failure.
    pub async fn get_lyrics_by_video_id(&self, video_id: &str) -> Vec<LyricsData> {
        let url = format!("{BASE_URL}{video_id}");
        let Ok(response) = self
            .client
            .get(url)
            .header("Accept", "application/json")
            .header("User-Agent", "SimpMusicLyrics/1.0")
            .header("Content-Type", "application/json")
            .send()
            .await
        else {
            return Vec::new();
        };
        if !response.status().is_success() {
            return Vec::new();
        }
        let Ok(text) = response.text().await else {
            return Vec::new();
        };
        let Ok(parsed): std::result::Result<ApiResponse, _> = serde_json::from_str(&text) else {
            return Vec::new();
        };
        if parsed.success() {
            parsed.data
        } else {
            Vec::new()
        }
    }

    /// `SimpMusicLyrics.getLyrics` — synced lyrics, else plain.
    ///
    /// # Errors
    /// Returns `AtuneError::Parse` ("Lyrics unavailable") when nothing
    /// is found.
    pub async fn get_lyrics(&self, video_id: &str, duration: i64) -> Result<String> {
        let tracks = self.get_lyrics_by_video_id(video_id).await;
        let best = best_match(&tracks, duration).ok_or_else(not_found)?;
        best.synced_lyrics
            .clone()
            .or_else(|| best.plain_lyrics.clone())
            .filter(|lyrics| !lyrics.is_empty())
            .ok_or_else(not_found)
    }

    /// `SimpMusicLyrics.getAllLyrics` — synced tracks within 5 s
    /// (at most 5 callbacks) plus the first plain track within 5 s.
    pub async fn get_all_lyrics(&self, video_id: &str, duration: i64) -> Vec<String> {
        let tracks = self.get_lyrics_by_video_id(video_id).await;
        let mut sorted = tracks.clone();
        if duration > 0 {
            sorted.sort_by_key(|track| (track.duration.unwrap_or(0) - duration).abs());
        }
        let mut out: Vec<String> = Vec::new();
        let mut count = 0;
        let mut plain = 0;
        for track in &sorted {
            if count <= 4 {
                if track.synced_lyrics.is_some()
                    && (track.duration.unwrap_or(0) - duration).abs() <= 5
                {
                    count += 1;
                    if let Some(lyrics) = &track.synced_lyrics {
                        out.push(lyrics.clone());
                    }
                }
                if track.plain_lyrics.is_some()
                    && (track.duration.unwrap_or(0) - duration).abs() <= 5
                    && plain == 0
                {
                    count += 1;
                    plain += 1;
                    if let Some(lyrics) = &track.plain_lyrics {
                        out.push(lyrics.clone());
                    }
                }
            }
        }
        out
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
    fn api_response_parses_and_best_match() {
        let text = r#"{"type":"success","data":[
            {"videoId":"abc","songTitle":"Song","artistName":"Artist","durationSeconds":180,"syncedLyrics":"[00:01.00]one","plainLyric":"one"},
            {"videoId":"abc","songTitle":"Song","artistName":"Artist","durationSeconds":200,"syncedLyrics":"[00:01.00]two"}
        ]}"#;
        let parsed: ApiResponse = serde_json::from_str(text).unwrap();
        assert!(parsed.success());
        assert_eq!(best_match(&parsed.data, 195).unwrap().duration, Some(200));
        assert_eq!(best_match(&parsed.data, 0).unwrap().duration, Some(180));
        let failed: ApiResponse = serde_json::from_str(r#"{"type":"error","data":[]}"#).unwrap();
        assert!(!failed.success());
    }
}
