//! BetterLyrics client — port of `lyrics/betterlyrics/`
//! (`BetterLyrics.kt` + `models/Track.kt`).
//!
//! `https://lyrics-api.boidu.dev/` with `getLyrics` and
//! `kugou/getLyrics` endpoints (`qq/getLyrics` for Portato).
//! Responses are raw TTML, a `{ttml, score}` JSON object, or a
//! nested JSON payload unwrapped (depth ≤ 2) through
//! `ttml`/`lyrics`/`data`/`result`/`response`.

use std::time::Duration;

use atune_core::{AtuneError, Result};
use regex::Regex;
use serde::Deserialize;
use std::sync::OnceLock;

const API_BASE_URL: &str = "https://lyrics-api.boidu.dev/";
const TTML_LYRICS_PATH: &str = "getLyrics";
const KUGOU_LYRICS_PATH: &str = "kugou/getLyrics";
const PORTATO_LYRICS_PATH: &str = "qq/getLyrics";
const MAX_RESPONSE_UNWRAP_DEPTH: usize = 2;
const MAX_TTML_ROOT_SCAN_LENGTH: usize = 4096;

fn not_found() -> AtuneError {
    AtuneError::Parse {
        context: "betterlyrics",
        message: "Lyrics unavailable".to_string(),
    }
}

fn ttml_root_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?i)<(?:[A-Za-z_][\w.-]*:)?tt(?:\s|>)"#).unwrap_or_else(|_| unreachable!())
    })
}

/// `isTtmlPayload`: a `<tt …>` root in the first 4 KiB.
pub fn is_ttml_payload(value: &str) -> bool {
    let head: String = value.chars().take(MAX_TTML_ROOT_SCAN_LENGTH).collect();
    ttml_root_regex().is_match(&head)
}

#[derive(Debug, Clone, PartialEq)]
pub struct DecodedLyrics {
    pub content: String,
    pub score: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct TtmlResponse {
    #[serde(alias = "lyrics", default)]
    ttml: String,
    #[serde(default)]
    score: Option<f64>,
}

/// `decodeLyrics`: raw TTML, a `{ttml, score}` object, or a nested
/// unwrap (depth ≤ 2).
///
/// Deliberate deviation from Kotlin: Kotlin runs the TTML-root regex
/// over the whole response first, so a JSON envelope whose `ttml`
/// value contains TTML is misdetected as raw TTML and the whole JSON
/// string is returned as the "lyrics". Rust only treats a response
/// as raw TTML when it starts with `<` (after trimming); anything
/// else goes through the JSON path.
pub fn decode_lyrics(response_text: &str) -> Option<DecodedLyrics> {
    let raw = response_text
        .strip_prefix('\u{feff}')
        .unwrap_or(response_text);
    if raw.trim_start().starts_with('<') && is_ttml_payload(raw) {
        return Some(DecodedLyrics {
            content: raw.to_string(),
            score: None,
        });
    }
    let root: serde_json::Value = serde_json::from_str(response_text).ok()?;
    let response: Option<TtmlResponse> = serde_json::from_value(root.clone()).ok();
    if let Some(response) = &response {
        if is_ttml_payload(&response.ttml) {
            return Some(DecodedLyrics {
                content: response.ttml.clone(),
                score: response.score,
            });
        }
    }
    let nested = decode_lyrics_element(&root, 0)?;
    Some(DecodedLyrics {
        content: nested.content,
        score: response.and_then(|r| r.score).or(nested.score),
    })
}

fn decode_lyrics_element(element: &serde_json::Value, depth: usize) -> Option<DecodedLyrics> {
    if depth > MAX_RESPONSE_UNWRAP_DEPTH {
        return None;
    }
    match element {
        serde_json::Value::Object(map) => {
            let score = map.get("score").and_then(|v| v.as_f64());
            let payload = ["ttml", "lyrics", "data", "result", "response"]
                .iter()
                .find_map(|key| map.get(*key))?;
            let decoded = decode_lyrics_element(payload, depth + 1)?;
            Some(DecodedLyrics {
                content: decoded.content,
                score: score.or(decoded.score),
            })
        }
        serde_json::Value::String(content) => {
            if is_ttml_payload(content) {
                Some(DecodedLyrics {
                    content: content.clone(),
                    score: None,
                })
            } else if depth < MAX_RESPONSE_UNWRAP_DEPTH {
                let nested: serde_json::Value = serde_json::from_str(content).ok()?;
                decode_lyrics_element(&nested, depth + 1)
            } else {
                None
            }
        }
        _ => None,
    }
}

pub struct BetterLyricsClient {
    client: reqwest::Client,
}

impl BetterLyricsClient {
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

    async fn fetch_from_endpoint(
        &self,
        endpoint: &str,
        title: &str,
        artist: &str,
        album: &str,
        duration_seconds: i64,
    ) -> Option<String> {
        let mut url = reqwest::Url::parse(&format!("{API_BASE_URL}{endpoint}")).ok()?;
        {
            let mut query = url.query_pairs_mut();
            query.append_pair("s", title);
            query.append_pair("a", artist);
            if !album.is_empty() {
                query.append_pair("al", album);
            }
            if duration_seconds > 0 {
                query.append_pair("d", &duration_seconds.to_string());
            }
        }
        let response = self.client.get(url).send().await.ok()?;
        if !response.status().is_success() {
            return None;
        }
        let text = response.text().await.ok()?;
        decode_lyrics(&text).and_then(|decoded| {
            let content = decoded.content;
            if content.trim().is_empty() {
                None
            } else {
                Some(content)
            }
        })
    }

    async fn fetch_lyrics(
        &self,
        title: &str,
        artist: &str,
        album: Option<&str>,
        duration_seconds: i64,
        endpoints: &[&str],
    ) -> Option<String> {
        let clean_title = title.trim();
        let clean_artist = artist.trim();
        let clean_album = album.map(str::trim).unwrap_or("");
        if clean_title.is_empty() || clean_artist.is_empty() {
            return None;
        }
        for endpoint in endpoints {
            if let Some(lyrics) = self
                .fetch_from_endpoint(
                    endpoint,
                    clean_title,
                    clean_artist,
                    clean_album,
                    duration_seconds,
                )
                .await
            {
                return Some(lyrics);
            }
        }
        None
    }

    /// `BetterLyrics.getLyrics` — `getLyrics`, then `kugou/getLyrics`.
    ///
    /// # Errors
    /// Returns `AtuneError::Parse` ("Lyrics unavailable") when nothing
    /// is found, plus transport errors.
    pub async fn get_lyrics(
        &self,
        title: &str,
        artist: &str,
        album: Option<&str>,
        duration_seconds: i64,
    ) -> Result<String> {
        if title.trim().is_empty() || artist.trim().is_empty() {
            return Err(AtuneError::InvalidArgument(
                "Song title and artist are required".to_string(),
            ));
        }
        self.fetch_lyrics(
            title,
            artist,
            album,
            duration_seconds,
            &[TTML_LYRICS_PATH, KUGOU_LYRICS_PATH],
        )
        .await
        .ok_or_else(not_found)
    }

    /// `BetterLyrics.getPortatoLyrics` — `qq/getLyrics` only.
    ///
    /// # Errors
    /// Returns `AtuneError::Parse` ("Lyrics unavailable") when nothing
    /// is found.
    pub async fn get_portato_lyrics(
        &self,
        title: &str,
        artist: &str,
        album: Option<&str>,
        duration_seconds: i64,
    ) -> Result<String> {
        if title.trim().is_empty() || artist.trim().is_empty() {
            return Err(AtuneError::InvalidArgument(
                "Song title and artist are required".to_string(),
            ));
        }
        self.fetch_lyrics(
            title,
            artist,
            album,
            duration_seconds,
            &[PORTATO_LYRICS_PATH],
        )
        .await
        .ok_or_else(|| AtuneError::Parse {
            context: "betterlyrics",
            message: "Portato lyrics unavailable".to_string(),
        })
    }

    /// `BetterLyrics.getAllLyrics` — the first lyrics, if any.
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
    fn decode_raw_ttml_and_json_forms() {
        let ttml = "<?xml version=\"1.0\"?><tt xmlns=\"http://www.w3.org/ns/ttml\"><body><div><p>hi</p></div></body></tt>";
        assert!(is_ttml_payload(ttml));
        assert_eq!(decode_lyrics(ttml).unwrap().content, ttml);
        let wrapped = serde_json::json!({"ttml": ttml, "score": 0.9}).to_string();
        let decoded = decode_lyrics(&wrapped).unwrap();
        assert_eq!(decoded.content, ttml);
        assert_eq!(decoded.score, Some(0.9));
        let nested = serde_json::json!({"data": {"lyrics": ttml}}).to_string();
        assert_eq!(decode_lyrics(&nested).unwrap().content, ttml);
        // Kotlin's unwrap stops at depth > 2, so three levels of
        // nesting never reach the payload.
        let too_deep = serde_json::json!({"data": {"result": {"lyrics": ttml}}}).to_string();
        assert!(decode_lyrics(&too_deep).is_none());
        let deep =
            serde_json::json!({"data": {"result": {"response": {"ttml": ttml}}}}).to_string();
        assert!(decode_lyrics(&deep).is_none());
        assert!(decode_lyrics("not lyrics at all").is_none());
        assert!(decode_lyrics("{\"score\": 1.0}").is_none());
    }
}
