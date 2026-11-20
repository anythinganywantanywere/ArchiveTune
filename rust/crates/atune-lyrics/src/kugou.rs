//! KuGou lyrics client — port of `lyrics/kugou/KuGou.kt` + its models.
//! Flow: search song on `mobileservice.kugou.com` → lyrics candidates by
//! hash on `lyrics.kugou.com/search` → download base64 LRC on
//! `lyrics.kugou.com/download`. No auth, no API key.

use std::time::Duration;

use atune_core::{AtuneError, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::Deserialize;

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SearchSongResponse {
    pub status: i32,
    pub errcode: i32,
    #[serde(default)]
    pub error: String,
    pub data: SearchSongData,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SearchSongData {
    #[serde(default)]
    pub info: Vec<SearchSongInfo>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SearchSongInfo {
    #[serde(default)]
    pub duration: i32,
    #[serde(default)]
    pub hash: String,
    #[serde(default)]
    pub songname: String,
    #[serde(default)]
    pub singername: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SearchLyricsResponse {
    pub status: i32,
    #[serde(default)]
    pub info: String,
    pub errcode: i32,
    #[serde(default)]
    pub errmsg: String,
    #[serde(default)]
    pub expire: i32,
    #[serde(default)]
    pub candidates: Vec<Candidate>,
}

/// KuGou sends some numbers as JSON strings (e.g. `"id": "209655425"`);
/// kotlinx.serialization's lenient mode coerces those. Accept both.
fn de_lenient_i64<'de, D>(deserializer: D) -> std::result::Result<i64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct Lenient;
    impl serde::de::Visitor<'_> for Lenient {
        type Value = i64;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("an integer or a string holding an integer")
        }
        fn visit_i64<E: serde::de::Error>(self, v: i64) -> std::result::Result<i64, E> {
            Ok(v)
        }
        fn visit_u64<E: serde::de::Error>(self, v: u64) -> std::result::Result<i64, E> {
            i64::try_from(v).map_err(|_| E::custom("u64 out of i64 range"))
        }
        fn visit_str<E: serde::de::Error>(self, v: &str) -> std::result::Result<i64, E> {
            v.parse().map_err(E::custom)
        }
    }
    deserializer.deserialize_any(Lenient)
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Candidate {
    #[serde(deserialize_with = "de_lenient_i64")]
    pub id: i64,
    #[serde(default, rename = "product_from")]
    pub product_from: String,
    #[serde(default, deserialize_with = "de_lenient_i64")]
    pub duration: i64,
    #[serde(default)]
    pub accesskey: String,
    #[serde(default)]
    pub song: String,
    #[serde(default)]
    pub singer: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct DownloadLyricsResponse {
    #[serde(default)]
    pub content: String,
}

/// Decode a `DownloadLyricsResponse.content` (base64, UTF-8 with BOM).
///
/// # Errors
/// Returns `AtuneError::Parse` on bad base64 or non-UTF-8 content.
pub fn decode_download(response: &DownloadLyricsResponse) -> Result<String> {
    let bytes = STANDARD
        .decode(response.content.trim())
        .map_err(|e| AtuneError::Parse {
            context: "kugou",
            message: e.to_string(),
        })?;
    let text = String::from_utf8(bytes).map_err(|e| AtuneError::Parse {
        context: "kugou",
        message: e.to_string(),
    })?;
    Ok(text.trim_start_matches('\u{feff}').to_string())
}

pub struct KugouClient {
    client: reqwest::Client,
}

impl KugouClient {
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

    async fn get_text(&self, url: reqwest::Url) -> Result<String> {
        self.client
            .get(url)
            .send()
            .await
            .map_err(|e| AtuneError::Network(e.to_string()))?
            .error_for_status()
            .map_err(|e| AtuneError::Network(e.to_string()))?
            .text()
            .await
            .map_err(|e| AtuneError::Network(e.to_string()))
    }

    /// `KuGou.searchSongs` — `GET mobileservice.kugou.com/api/v3/search/song`.
    ///
    /// # Errors
    /// Returns `AtuneError::Network` on transport failure and
    /// `AtuneError::Parse` on a malformed response.
    pub async fn search_songs(&self, keyword: &str) -> Result<SearchSongResponse> {
        let mut url = reqwest::Url::parse("https://mobileservice.kugou.com/api/v3/search/song")
            .map_err(|e| AtuneError::Network(e.to_string()))?;
        url.query_pairs_mut()
            .append_pair("version", "9108")
            .append_pair("plat", "0")
            .append_pair("pagesize", "10")
            .append_pair("showtype", "0")
            .append_pair("keyword", keyword);
        let text = self.get_text(url).await?;
        serde_json::from_str(&text).map_err(|e| AtuneError::Parse {
            context: "kugou",
            message: e.to_string(),
        })
    }

    /// `KuGou.searchLyricsByHash` — `GET lyrics.kugou.com/search`.
    ///
    /// # Errors
    /// Returns `AtuneError::Network` on transport failure and
    /// `AtuneError::Parse` on a malformed response.
    pub async fn search_lyrics_by_hash(&self, hash: &str) -> Result<SearchLyricsResponse> {
        let mut url = reqwest::Url::parse("https://lyrics.kugou.com/search")
            .map_err(|e| AtuneError::Network(e.to_string()))?;
        url.query_pairs_mut()
            .append_pair("ver", "1")
            .append_pair("man", "yes")
            .append_pair("client", "pc")
            .append_pair("hash", hash);
        let text = self.get_text(url).await?;
        serde_json::from_str(&text).map_err(|e| AtuneError::Parse {
            context: "kugou",
            message: e.to_string(),
        })
    }

    /// `KuGou.downloadLyrics` — `GET lyrics.kugou.com/download`, decoded.
    ///
    /// # Errors
    /// Returns `AtuneError::Network` on transport failure and
    /// `AtuneError::Parse` on a malformed response.
    pub async fn download_lyrics(&self, id: i64, access_key: &str) -> Result<String> {
        let mut url = reqwest::Url::parse("https://lyrics.kugou.com/download")
            .map_err(|e| AtuneError::Network(e.to_string()))?;
        url.query_pairs_mut()
            .append_pair("fmt", "lrc")
            .append_pair("charset", "utf8")
            .append_pair("client", "pc")
            .append_pair("ver", "1")
            .append_pair("id", &id.to_string())
            .append_pair("accesskey", access_key);
        let text = self.get_text(url).await?;
        let response: DownloadLyricsResponse =
            serde_json::from_str(&text).map_err(|e| AtuneError::Parse {
                context: "kugou",
                message: e.to_string(),
            })?;
        decode_download(&response)
    }

    /// Full flow for one song hash: first candidate → decoded LRC text.
    ///
    /// # Errors
    /// Returns `AtuneError::Parse` ("Lyrics unavailable") when no
    /// candidate exists.
    pub async fn get_lyrics_by_hash(&self, hash: &str) -> Result<String> {
        let found = self.search_lyrics_by_hash(hash).await?;
        let candidate = found.candidates.first().ok_or_else(|| AtuneError::Parse {
            context: "kugou",
            message: "Lyrics unavailable".to_string(),
        })?;
        self.download_lyrics(candidate.id, &candidate.accesskey)
            .await
    }
}
