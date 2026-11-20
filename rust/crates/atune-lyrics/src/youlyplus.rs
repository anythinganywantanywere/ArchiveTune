//! YouLyPlus client — port of `lyrics/youlyplus/` (`YouLyPlus.kt` +
//! `models/YouLyPlusModels.kt`).
//!
//! Five mirror bases, `v1/ttml/get` (raw TTML or a `{ttml}` JSON
//! object) with `v2/lyrics/get` (JSON lines rendered to LRC) as the
//! fallback.

use std::time::Duration;

use atune_core::{AtuneError, Result};
use serde::Deserialize;

const TTML_PATH: &str = "v1/ttml/get";
const LYRICS_PATH: &str = "v2/lyrics/get";

const BASE_URLS: [&str; 5] = [
    "https://lyricsplus.binimum.org/",
    "https://lyricsplus.prjktla.my.id/",
    "https://lyricsplus.prjktla.workers.dev/",
    "https://lyricsplus.atomix.one/",
    "https://lyricsplus-seven.vercel.app/",
];

fn not_found() -> AtuneError {
    AtuneError::Parse {
        context: "youlyplus",
        message: "Lyrics unavailable".to_string(),
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct TtmlResponse {
    #[serde(default)]
    ttml: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct LyricsResponse {
    #[serde(rename = "type", default)]
    pub response_type: Option<String>,
    #[serde(default)]
    pub lyrics: Vec<LyricLine>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct LyricLine {
    #[serde(default)]
    pub time: Option<i64>,
    #[serde(default)]
    pub duration: Option<i64>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub syllabus: Option<Vec<Syllable>>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Syllable {
    #[serde(default)]
    pub time: Option<i64>,
    #[serde(default)]
    pub duration: Option<i64>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(rename = "isBackground", default)]
    pub is_background: bool,
}

/// `[mm:ss.mmm]` (bracketed) or `<mm:ss.mmm>` (word timestamps).
pub fn format_lrc_timestamp(time_ms: i64, bracketed: bool) -> String {
    let safe = time_ms.max(0);
    let minutes = safe / 60_000;
    let seconds = (safe % 60_000) / 1_000;
    let millis = safe % 1_000;
    let timestamp = format!("{minutes:02}:{seconds:02}.{millis:03}");
    if bracketed {
        format!("[{timestamp}]")
    } else {
        format!("<{timestamp}>")
    }
}

/// `YouLyPlusLyricsResponse.toLyricsText`: timed lines (with word
/// syllables when the type is `Word`), else plain lines.
pub fn to_lyrics_text(response: &LyricsResponse) -> Option<String> {
    if response.lyrics.is_empty() {
        return None;
    }
    let timed: Vec<&LyricLine> = response
        .lyrics
        .iter()
        .filter(|line| line.time.is_some())
        .collect();
    if !timed.is_empty() {
        let text = timed
            .iter()
            .map(|line| {
                let mut out = format_lrc_timestamp(line.time.unwrap_or(0), true);
                let syllables: Vec<&Syllable> = line
                    .syllabus
                    .as_deref()
                    .unwrap_or(&[])
                    .iter()
                    .filter(|s| {
                        s.text.as_deref().is_some_and(|t| !t.trim().is_empty()) && s.time.is_some()
                    })
                    .collect();
                if response
                    .response_type
                    .as_deref()
                    .is_some_and(|t| t.eq_ignore_ascii_case("Word"))
                    && !syllables.is_empty()
                {
                    for syllable in syllables {
                        out.push_str(&format_lrc_timestamp(syllable.time.unwrap_or(0), false));
                        out.push_str(syllable.text.as_deref().unwrap_or(""));
                    }
                } else {
                    out.push_str(line.text.as_deref().unwrap_or(""));
                }
                out
            })
            .collect::<Vec<_>>()
            .join("\n");
        return if text.trim().is_empty() {
            None
        } else {
            Some(text)
        };
    }
    let text = response
        .lyrics
        .iter()
        .filter_map(|line| line.text.as_deref())
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    if text.trim().is_empty() {
        None
    } else {
        Some(text)
    }
}

pub struct YouLyPlusClient {
    client: reqwest::Client,
}

impl YouLyPlusClient {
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

    async fn fetch_from_mirrors(
        &self,
        path: &str,
        title: &str,
        artist: &str,
        album: &str,
        duration_seconds: i64,
        decode: impl Fn(&str) -> Option<String>,
    ) -> Option<String> {
        for base_url in BASE_URLS {
            let endpoint = format!("{base_url}{path}");
            let mut url = reqwest::Url::parse(&endpoint).ok()?;
            {
                let mut query = url.query_pairs_mut();
                query.append_pair("title", title);
                query.append_pair("artist", artist);
                if !album.is_empty() {
                    query.append_pair("album", album);
                }
                if duration_seconds > 0 {
                    query.append_pair("duration", &duration_seconds.to_string());
                }
            }
            let response = self
                .client
                .get(url)
                .header("Accept", "application/json")
                .header("User-Agent", "ArchiveTune")
                .send()
                .await
                .ok()?;
            if !response.status().is_success() {
                continue;
            }
            let body = response.text().await.ok()?;
            if let Some(lyrics) = decode(&body) {
                if !lyrics.trim().is_empty() {
                    return Some(lyrics);
                }
            }
        }
        None
    }

    async fn fetch_ttml(
        &self,
        title: &str,
        artist: &str,
        album: &str,
        duration_seconds: i64,
    ) -> Option<String> {
        self.fetch_from_mirrors(TTML_PATH, title, artist, album, duration_seconds, |body| {
            let trimmed = body.trim();
            let candidate = if trimmed.starts_with('<') {
                trimmed.to_string()
            } else {
                let parsed: TtmlResponse = serde_json::from_str(body).ok()?;
                parsed.ttml?.trim().to_string()
            };
            if candidate.is_empty() || !candidate.starts_with('<') {
                None
            } else {
                Some(candidate)
            }
        })
        .await
    }

    async fn fetch_lyrics_as_lrc(
        &self,
        title: &str,
        artist: &str,
        album: &str,
        duration_seconds: i64,
    ) -> Option<String> {
        self.fetch_from_mirrors(
            LYRICS_PATH,
            title,
            artist,
            album,
            duration_seconds,
            |body| {
                let response: LyricsResponse = serde_json::from_str(body).ok()?;
                to_lyrics_text(&response)
            },
        )
        .await
    }

    /// `YouLyPlus.getLyrics` — TTML first, then LRC.
    ///
    /// # Errors
    /// Returns `AtuneError::Parse` ("Lyrics unavailable") when nothing
    /// is found.
    pub async fn get_lyrics(
        &self,
        title: &str,
        artist: &str,
        album: Option<&str>,
        duration_seconds: i64,
    ) -> Result<String> {
        let clean_title = title.trim();
        let clean_artist = artist.trim();
        let clean_album = album.map(str::trim).unwrap_or("");
        if clean_title.is_empty() || clean_artist.is_empty() {
            return Err(AtuneError::InvalidArgument(
                "Song title and artist are required".to_string(),
            ));
        }
        if let Some(lyrics) = self
            .fetch_ttml(clean_title, clean_artist, clean_album, duration_seconds)
            .await
        {
            return Ok(lyrics);
        }
        self.fetch_lyrics_as_lrc(clean_title, clean_artist, clean_album, duration_seconds)
            .await
            .ok_or_else(not_found)
    }

    /// `YouLyPlus.getAllLyrics` — the first lyrics, if any.
    pub async fn get_all_lyrics(
        &self,
        title: &str,
        artist: &str,
        album: Option<&str>,
        duration_seconds: i64,
    ) -> Vec<String> {
        match self
            .get_lyrics(title, artist, album, duration_seconds)
            .await
        {
            Ok(lyrics) => vec![lyrics],
            Err(_) => Vec::new(),
        }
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
    fn lyrics_text_rendering() {
        assert_eq!(format_lrc_timestamp(61_500, true), "[01:01.500]");
        assert_eq!(format_lrc_timestamp(61_500, false), "<01:01.500>");
        let response: LyricsResponse = serde_json::from_str(
            r#"{"type":"Word","lyrics":[
                {"time":1000,"text":"Hello","syllabus":[{"time":1000,"text":"Hel"},{"time":1500,"text":"lo"}]},
                {"time":3000,"text":"World"}
            ]}"#,
        )
        .unwrap();
        assert_eq!(
            to_lyrics_text(&response).as_deref(),
            Some("[00:01.000]<00:01.000>Hel<00:01.500>lo\n[00:03.000]World")
        );
        let plain: LyricsResponse =
            serde_json::from_str(r#"{"type":"Line","lyrics":[{"text":"one"},{"text":"two"}]}"#)
                .unwrap();
        assert_eq!(to_lyrics_text(&plain).as_deref(), Some("one\ntwo"));
        let empty: LyricsResponse = serde_json::from_str(r#"{"type":"Line","lyrics":[]}"#).unwrap();
        assert!(to_lyrics_text(&empty).is_none());
    }
}
