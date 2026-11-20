//! Innertube client. Kotlin: `core/.../innertube/YouTube.kt`,
//! `InnerTube.kt`, `MusicBackend.kt`, `pages/`, `utils/`.
//!
//! Anonymous WEB_REMIX requests only: no login cookie, no visitor data,
//! no `poToken`. Request shape copied from `InnerTube.search` +
//! `HttpRequestBuilder.ytClient` + the `WEB_REMIX` profile in
//! `core/src/main/resources/innertube/youtube_clients.json`
//! (clientId 67, clientVersion `1.20260707.12.00`).
//!
//! Seam (ADR 0001 Q3, pending owner decision): only ONE file touches
//! NewPipeExtractor — `core/.../innertube/pages/NewPipe.kt` (205 lines,
//! `YoutubeJavaScriptPlayerManager`: signature decipher + throttling-param
//! deobfuscation via a custom OkHttp Downloader). This client covers
//! search/browse parsing; `player` stream-URL resolution that needs the
//! decipher is NOT implemented here until Q3 is decided.
use crate::search::parse_search_summary;
use crate::SearchSummaryPage;
use atune_core::{AtuneError, Result};

const API_BASE: &str = "https://music.youtube.com/youtubei/v1/";
const CLIENT_NAME: &str = "WEB_REMIX";
const CLIENT_VERSION: &str = "1.20260707.12.00";
const CLIENT_ID: &str = "67";
const USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:140.0) Gecko/20100101 Firefox/140.0";
const ORIGIN: &str = "https://music.youtube.com";

pub struct InnertubeClient {
    client: reqwest::Client,
}

impl InnertubeClient {
    /// # Errors
    /// Returns `AtuneError::Network` when the HTTP client cannot be built.
    pub fn new() -> Result<Self> {
        // Kotlin `InnerTube.createClient`: 15s request, 10s connect timeouts.
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(15))
            .connect_timeout(std::time::Duration::from_secs(10))
            .build()
            .map_err(|e| AtuneError::Network(e.to_string()))?;
        Ok(Self { client })
    }

    fn search_body(query: &str) -> serde_json::Value {
        serde_json::json!({
            "context": {
                "client": {
                    "clientName": CLIENT_NAME,
                    "clientVersion": CLIENT_VERSION,
                    "gl": "US",
                    "hl": "en",
                }
            },
            "query": query,
        })
    }

    fn player_body(video_id: &str) -> serde_json::Value {
        serde_json::json!({
            "context": {
                "client": {
                    "clientName": CLIENT_NAME,
                    "clientVersion": CLIENT_VERSION,
                    "gl": "US",
                    "hl": "en",
                }
            },
            "videoId": video_id,
        })
    }

    /// Anonymous search, parsed exactly like Kotlin `YouTube.searchSummary`.
    ///
    /// # Errors
    /// Returns `AtuneError::Network` on transport/HTTP failure and
    /// `AtuneError::Parse` when the response is not a search response.
    pub async fn search_summary(&self, query: &str) -> Result<SearchSummaryPage> {
        let response = self
            .client
            .post(format!("{API_BASE}search?prettyPrint=false"))
            .header("X-Goog-Api-Format-Version", "1")
            .header("X-YouTube-Client-Name", CLIENT_ID)
            .header("X-YouTube-Client-Version", CLIENT_VERSION)
            .header("X-Origin", ORIGIN)
            .header("Referer", format!("{ORIGIN}/"))
            .header("User-Agent", USER_AGENT)
            .json(&Self::search_body(query))
            .send()
            .await
            .map_err(|e| AtuneError::Network(e.to_string()))?
            .error_for_status()
            .map_err(|e| AtuneError::Network(e.to_string()))?;
        let text = response
            .text()
            .await
            .map_err(|e| AtuneError::Network(e.to_string()))?;
        parse_search_summary(&text)
    }

    /// Anonymous `player` POST, raw text. Expect `UNPLAYABLE` without
    /// poToken (see `player.rs`); the parse step is
    /// `parse_player_response`.
    ///
    /// # Errors
    ///
    /// Returns `AtuneError::Network` on transport/HTTP failure.
    pub async fn player_raw(&self, video_id: &str) -> Result<String> {
        let response = self
            .client
            .post(format!("{API_BASE}player?prettyPrint=false"))
            .header("X-Goog-Api-Format-Version", "1")
            .header("X-YouTube-Client-Name", CLIENT_ID)
            .header("X-YouTube-Client-Version", CLIENT_VERSION)
            .header("X-Origin", ORIGIN)
            .header("Referer", format!("{ORIGIN}/"))
            .header("User-Agent", USER_AGENT)
            .json(&Self::player_body(video_id))
            .send()
            .await
            .map_err(|e| AtuneError::Network(e.to_string()))?
            .error_for_status()
            .map_err(|e| AtuneError::Network(e.to_string()))?;
        response
            .text()
            .await
            .map_err(|e| AtuneError::Network(e.to_string()))
    }
}

impl Default for InnertubeClient {
    fn default() -> Self {
        Self {
            client: reqwest::Client::new(),
        }
    }
}
