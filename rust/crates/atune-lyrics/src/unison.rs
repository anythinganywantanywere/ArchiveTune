//! Unison client — port of `lyrics/unison/` (`Unison.kt` +
//! `models/UnisonModels.kt`).
//!
//! `https://unison.betterlyrics.org/`: `lyrics?v=<videoId>`,
//! `lyrics?song=&artist=&album=&duration=`,
//! `lyrics/variants/<videoId>?limit=5`, and
//! `lyrics/search?song=&artist=&album=&duration=&limit=5`.
//! Responses are `{success, code, data}` envelopes.

use std::time::Duration;

use atune_core::{AtuneError, Result};
use regex::Regex;
use serde::Deserialize;
use std::sync::OnceLock;

const API_BASE_URL: &str = "https://unison.betterlyrics.org/";
const MAX_RESULTS: usize = 5;

fn not_found() -> AtuneError {
    AtuneError::Parse {
        context: "unison",
        message: "Lyrics unavailable".to_string(),
    }
}

fn video_id_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[A-Za-z0-9_-]{11}$").unwrap_or_else(|_| unreachable!()))
}

fn key_id_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[A-Za-z0-9_-]{1,128}$").unwrap_or_else(|_| unreachable!()))
}

/// A YouTube video id, or `None` when the input is not one.
pub fn to_video_id_or_null(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|v| video_id_regex().is_match(v))
        .map(str::to_string)
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct UnisonSubmitter {
    #[serde(rename = "keyId", default)]
    key_id: Option<String>,
    #[serde(rename = "displayName", default)]
    display_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct UnisonEntry {
    id: i64,
    #[serde(rename = "videoId", default)]
    video_id: Option<String>,
    #[serde(default)]
    lyrics: Option<String>,
    #[serde(default)]
    format: Option<String>,
    #[serde(rename = "syncType", default)]
    sync_type: Option<String>,
    #[serde(rename = "matchedBy", default)]
    matched_by: Option<String>,
    #[serde(default)]
    hidden: bool,
    #[serde(default)]
    submitter: Option<UnisonSubmitter>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct UnisonResponse {
    #[serde(default)]
    success: bool,
    #[serde(default)]
    data: Option<UnisonEntry>,
    #[serde(default)]
    code: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct UnisonListResponse {
    #[serde(default)]
    success: bool,
    #[serde(default)]
    data: Option<Vec<UnisonEntry>>,
    #[serde(default)]
    code: Option<String>,
}

/// The attributed lyrics one lookup returns.
#[derive(Debug, Clone, PartialEq)]
pub struct UnisonLyrics {
    pub id: i64,
    pub video_id: Option<String>,
    pub lyrics: String,
    pub format: Option<String>,
    pub sync_type: Option<String>,
    pub submitter_key_id: Option<String>,
    pub submitter_name: Option<String>,
}

impl UnisonLyrics {
    /// `Unison.lyricsPageUrl`.
    #[must_use]
    pub fn lyrics_page_url(&self) -> Option<String> {
        self.video_id
            .as_deref()
            .and_then(|v| to_video_id_or_null(Some(v)))
            .map(|video_id| format!("{API_BASE_URL}song/{video_id}?variantId={}", self.id))
    }

    /// `Unison.submitterPageUrl`.
    #[must_use]
    pub fn submitter_page_url(&self) -> Option<String> {
        self.submitter_key_id
            .as_deref()
            .filter(|key_id| key_id_regex().is_match(key_id))
            .map(|key_id| format!("{API_BASE_URL}curator/{key_id}"))
    }
}

fn to_lyrics(entry: &UnisonEntry) -> Option<UnisonLyrics> {
    if entry.hidden {
        return None;
    }
    let body = entry.lyrics.as_deref().filter(|s| !s.trim().is_empty())?;
    Some(UnisonLyrics {
        id: entry.id,
        video_id: entry
            .video_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        lyrics: body.to_string(),
        format: entry.format.clone(),
        sync_type: entry.sync_type.clone(),
        submitter_key_id: entry
            .submitter
            .as_ref()
            .and_then(|s| s.key_id.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        submitter_name: entry
            .submitter
            .as_ref()
            .and_then(|s| s.display_name.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
    })
}

pub struct UnisonClient {
    client: reqwest::Client,
}

impl UnisonClient {
    /// # Errors
    /// Returns `AtuneError::Network` if the HTTP client cannot be built.
    pub fn new() -> Result<Self> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_millis(20_000))
            .connect_timeout(Duration::from_millis(15_000))
            .build()
            .map_err(|e| AtuneError::Network(e.to_string()))?;
        Ok(Self { client })
    }

    async fn fetch_body(&self, url: reqwest::Url) -> Result<Option<String>> {
        let response = self
            .client
            .get(url)
            .send()
            .await
            .map_err(|e| AtuneError::Network(e.to_string()))?;
        if response.status().is_success() {
            Ok(Some(
                response
                    .text()
                    .await
                    .map_err(|e| AtuneError::Network(e.to_string()))?,
            ))
        } else {
            Ok(None)
        }
    }

    fn metadata_url(
        &self,
        path: &str,
        title: &str,
        artist: &str,
        album: Option<&str>,
        duration_seconds: i64,
    ) -> Result<reqwest::Url> {
        let mut url = reqwest::Url::parse(&format!("{API_BASE_URL}{path}"))
            .map_err(|e| AtuneError::Network(e.to_string()))?;
        {
            let mut query = url.query_pairs_mut();
            query.append_pair("song", title);
            query.append_pair("artist", artist);
            if let Some(album) = album.map(str::trim).filter(|a| !a.is_empty()) {
                query.append_pair("album", album);
            }
            if duration_seconds > 0 {
                query.append_pair("duration", &duration_seconds.to_string());
            }
        }
        Ok(url)
    }

    async fn fetch_single(&self, url: reqwest::Url) -> Result<Option<UnisonLyrics>> {
        let Some(body) = self.fetch_body(url).await? else {
            return Ok(None);
        };
        let parsed: UnisonResponse = match serde_json::from_str(&body) {
            Ok(parsed) => parsed,
            Err(_) => return Ok(None),
        };
        if !parsed.success {
            return Ok(None);
        }
        Ok(parsed.data.as_ref().and_then(to_lyrics))
    }

    async fn fetch_list(&self, url: reqwest::Url) -> Result<Vec<UnisonLyrics>> {
        let Some(body) = self.fetch_body(url).await? else {
            return Ok(Vec::new());
        };
        let parsed: UnisonListResponse = match serde_json::from_str(&body) {
            Ok(parsed) => parsed,
            Err(_) => return Ok(Vec::new()),
        };
        if !parsed.success {
            return Ok(Vec::new());
        }
        Ok(parsed
            .data
            .unwrap_or_default()
            .iter()
            .filter_map(to_lyrics)
            .collect())
    }

    /// `Unison.getLyrics` — by video id first, then by metadata.
    ///
    /// # Errors
    /// Returns `AtuneError::Parse` ("Lyrics unavailable") when nothing
    /// is found, plus transport errors.
    pub async fn get_lyrics(
        &self,
        video_id: Option<&str>,
        title: &str,
        artist: &str,
        album: Option<&str>,
        duration_seconds: i64,
    ) -> Result<UnisonLyrics> {
        let clean_video_id = to_video_id_or_null(video_id);
        let clean_title = title.trim();
        let clean_artist = artist.trim();
        let has_metadata = !clean_title.is_empty() && !clean_artist.is_empty();
        if clean_video_id.is_none() && !has_metadata {
            return Err(AtuneError::InvalidArgument(
                "A video id or song title and artist are required".to_string(),
            ));
        }
        if let Some(video_id) = &clean_video_id {
            let mut url = reqwest::Url::parse(&format!("{API_BASE_URL}lyrics"))
                .map_err(|e| AtuneError::Network(e.to_string()))?;
            url.query_pairs_mut().append_pair("v", video_id);
            if let Some(entry) = self.fetch_single(url).await? {
                return Ok(entry);
            }
        }
        if has_metadata {
            let url =
                self.metadata_url("lyrics", clean_title, clean_artist, album, duration_seconds)?;
            if let Some(entry) = self.fetch_single(url).await? {
                return Ok(entry);
            }
        }
        Err(not_found())
    }

    /// `Unison.getAllLyrics` — variants first, then metadata search;
    /// de-duplicated by id, at most 5.
    pub async fn get_all_lyrics(
        &self,
        video_id: Option<&str>,
        title: &str,
        artist: &str,
        album: Option<&str>,
        duration_seconds: i64,
    ) -> Vec<UnisonLyrics> {
        let clean_video_id = to_video_id_or_null(video_id);
        let clean_title = title.trim();
        let clean_artist = artist.trim();
        let mut seen: Vec<i64> = Vec::new();
        let mut delivered: Vec<UnisonLyrics> = Vec::new();
        let deliver =
            |delivered: &mut Vec<UnisonLyrics>, seen: &mut Vec<i64>, entries: Vec<UnisonLyrics>| {
                for entry in entries {
                    if delivered.len() >= MAX_RESULTS {
                        return;
                    }
                    if !seen.contains(&entry.id) {
                        seen.push(entry.id);
                        delivered.push(entry);
                    }
                }
            };
        if let Some(video_id) = &clean_video_id {
            let url = reqwest::Url::parse(&format!("{API_BASE_URL}lyrics/variants/{video_id}"))
                .map(|mut url| {
                    url.query_pairs_mut()
                        .append_pair("limit", &MAX_RESULTS.to_string());
                    url
                });
            if let Ok(url) = url {
                if let Ok(entries) = self.fetch_list(url).await {
                    deliver(&mut delivered, &mut seen, entries);
                }
            }
        }
        if delivered.len() < MAX_RESULTS && !clean_title.is_empty() && !clean_artist.is_empty() {
            if let Ok(url) = self.metadata_url(
                "lyrics/search",
                clean_title,
                clean_artist,
                album,
                duration_seconds,
            ) {
                let mut url = url;
                url.query_pairs_mut()
                    .append_pair("limit", &MAX_RESULTS.to_string());
                if let Ok(entries) = self.fetch_list(url).await {
                    deliver(&mut delivered, &mut seen, entries);
                }
            }
        }
        delivered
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
    fn unison_response_parses_and_filters() {
        assert_eq!(
            to_video_id_or_null(Some("fJ9rUzIMcZQ")).as_deref(),
            Some("fJ9rUzIMcZQ")
        );
        assert!(to_video_id_or_null(Some("too short")).is_none());
        let text = r#"{"success":true,"data":{"id":42,"videoId":"fJ9rUzIMcZQ","lyrics":"[00:01.00]hi","format":"lrc","syncType":"line","submitter":{"keyId":"abc-1","displayName":"Curator"}}}"#;
        let parsed: UnisonResponse = serde_json::from_str(text).unwrap();
        let lyrics = to_lyrics(parsed.data.as_ref().unwrap()).unwrap();
        assert_eq!(lyrics.id, 42);
        assert_eq!(
            lyrics.lyrics_page_url().as_deref(),
            Some("https://unison.betterlyrics.org/song/fJ9rUzIMcZQ?variantId=42")
        );
        assert_eq!(
            lyrics.submitter_page_url().as_deref(),
            Some("https://unison.betterlyrics.org/curator/abc-1")
        );
        let hidden = r#"{"success":true,"data":{"id":1,"hidden":true,"lyrics":"x"}}"#;
        let parsed: UnisonResponse = serde_json::from_str(hidden).unwrap();
        assert!(to_lyrics(parsed.data.as_ref().unwrap()).is_none());
    }
}
