//! Binimum Lyrics client — port of `lyrics/binimum/` (`BinimumLyrics.kt`).
//!
//! Lookup at `https://lyrics-api.binimum.org/` (`track`, `artist`,
//! `album`, `duration` params), then the TTML is fetched from the
//! returned `lyricsUrl` (https only). Matches prefer word-timed
//! lyrics, then the closest duration; distinct by URL.

use std::time::Duration;

use atune_core::{AtuneError, Result};
use serde::Deserialize;

const BASE_URL: &str = "https://lyrics-api.binimum.org/";

fn not_found() -> AtuneError {
    AtuneError::Parse {
        context: "binimum",
        message: "Lyrics unavailable".to_string(),
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct LookupResponse {
    #[serde(default)]
    results: Vec<TrackMatch>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct TrackMatch {
    #[serde(rename = "lyricsUrl")]
    lyrics_url: String,
    #[serde(rename = "timing_type", default)]
    timing_type: Option<String>,
    #[serde(default)]
    duration: Option<f64>,
}

pub struct BinimumClient {
    client: reqwest::Client,
}

impl BinimumClient {
    /// # Errors
    /// Returns `AtuneError::Network` if the HTTP client cannot be built.
    pub fn new() -> Result<Self> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_millis(8_000))
            .connect_timeout(Duration::from_millis(5_000))
            .build()
            .map_err(|e| AtuneError::Network(e.to_string()))?;
        Ok(Self { client })
    }

    /// `BinimumLyrics.lookup` — the ranked, de-duplicated matches.
    ///
    /// # Errors
    /// Returns `AtuneError::Network` on transport failure and
    /// `AtuneError::Parse` on a malformed response.
    pub async fn lookup(
        &self,
        title: &str,
        artist: &str,
        album: Option<&str>,
        duration_seconds: i64,
    ) -> Result<Vec<String>> {
        if title.trim().is_empty() || artist.trim().is_empty() {
            return Err(AtuneError::InvalidArgument(
                "Song title and artist are required".to_string(),
            ));
        }
        let mut url =
            reqwest::Url::parse(BASE_URL).map_err(|e| AtuneError::Network(e.to_string()))?;
        {
            let mut query = url.query_pairs_mut();
            query.append_pair("track", title.trim());
            query.append_pair("artist", artist.trim());
            if let Some(album) = album.map(str::trim).filter(|a| !a.is_empty()) {
                query.append_pair("album", album);
            }
            if duration_seconds > 0 {
                query.append_pair("duration", &duration_seconds.to_string());
            }
        }
        let text = self
            .client
            .get(url)
            .header("Accept", "application/json")
            .send()
            .await
            .map_err(|e| AtuneError::Network(e.to_string()))?
            .error_for_status()
            .map_err(|e| AtuneError::Network(e.to_string()))?
            .text()
            .await
            .map_err(|e| AtuneError::Network(e.to_string()))?;
        let response: LookupResponse =
            serde_json::from_str(&text).map_err(|e| AtuneError::Parse {
                context: "binimum",
                message: e.to_string(),
            })?;
        let mut matches = response.results;
        matches.sort_by(|a, b| {
            let word_a = a.timing_type.as_deref() == Some("word");
            let word_b = b.timing_type.as_deref() == Some("word");
            word_b.cmp(&word_a).then_with(|| {
                let delta = |m: &TrackMatch| {
                    if duration_seconds > 0 {
                        m.duration
                            .map_or(f64::MAX, |d| (d - duration_seconds as f64).abs())
                    } else {
                        f64::MAX
                    }
                };
                delta(a)
                    .partial_cmp(&delta(b))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
        });
        let mut seen: Vec<String> = Vec::new();
        let mut urls: Vec<String> = Vec::new();
        for m in matches {
            if !seen.contains(&m.lyrics_url) {
                seen.push(m.lyrics_url.clone());
                urls.push(m.lyrics_url);
            }
        }
        Ok(urls)
    }

    /// `BinimumLyrics.fetchTtml` — the TTML at a lookup URL (https
    /// only).
    ///
    /// # Errors
    /// Returns `AtuneError::Network` on transport failure and
    /// `AtuneError::Parse` on a non-https URL.
    pub async fn fetch_ttml(&self, lyrics_url: &str) -> Result<String> {
        let url = reqwest::Url::parse(lyrics_url).map_err(|_| AtuneError::Parse {
            context: "binimum",
            message: "Invalid Binimum lyrics URL".to_string(),
        })?;
        if url.scheme() != "https" || url.host_str().is_none_or(str::is_empty) {
            return Err(AtuneError::Parse {
                context: "binimum",
                message: "Invalid Binimum lyrics URL".to_string(),
            });
        }
        let text = self
            .client
            .get(url)
            .header("Accept", "application/ttml+xml, application/xml, text/xml")
            .send()
            .await
            .map_err(|e| AtuneError::Network(e.to_string()))?
            .error_for_status()
            .map_err(|e| AtuneError::Network(e.to_string()))?
            .text()
            .await
            .map_err(|e| AtuneError::Network(e.to_string()))?;
        Ok(text.trim().to_string())
    }

    /// `BinimumLyrics.getLyrics` — the best match's TTML.
    ///
    /// # Errors
    /// Returns `AtuneError::Parse` ("Lyrics unavailable") when nothing
    /// matches, plus the lookup/fetch errors.
    pub async fn get_lyrics(
        &self,
        title: &str,
        artist: &str,
        album: Option<&str>,
        duration_seconds: i64,
    ) -> Result<String> {
        let urls = self.lookup(title, artist, album, duration_seconds).await?;
        let first = urls.first().ok_or_else(not_found)?;
        self.fetch_ttml(first).await
    }

    /// `BinimumLyrics.getAllLyrics` — every match's TTML, in order.
    ///
    /// # Errors
    /// Propagates the first lookup/fetch error.
    pub async fn get_all_lyrics(
        &self,
        title: &str,
        artist: &str,
        album: Option<&str>,
        duration_seconds: i64,
    ) -> Result<Vec<String>> {
        let urls = self.lookup(title, artist, album, duration_seconds).await?;
        let mut out = Vec::new();
        for url in urls {
            out.push(self.fetch_ttml(&url).await?);
        }
        Ok(out)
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
    fn lookup_response_parses() {
        let text = r#"{"results":[
            {"lyricsUrl":"https://cdn.example.com/a.ttml","timing_type":"word","duration":180.5},
            {"lyricsUrl":"https://cdn.example.com/b.ttml","timing_type":"line","duration":182.0},
            {"lyricsUrl":"https://cdn.example.com/a.ttml","timing_type":"word","duration":180.5}
        ]}"#;
        let response: LookupResponse = serde_json::from_str(text).unwrap();
        assert_eq!(response.results.len(), 3);
        assert_eq!(response.results[0].timing_type.as_deref(), Some("word"));
    }
}
