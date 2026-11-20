//! Megalobiz client — port of `lyrics/megalobiz/` (`MegalobizLyrics.kt`).
//!
//! HTML scraping: search `https://www.megalobiz.com/searchall`
//! (`qry=<artist> <title>`), follow the first
//! `/lrc/maker/download/…` link, and extract the lyrics from the
//! `lrc_<…>_details` span, unescaping entities and `<br>` tags.
//! The app-side `isLineSyncedLrc` check is the caller's job (the
//! submodule returns the raw text).

use std::time::Duration;

use atune_core::{AtuneError, Result};
use regex::Regex;
use std::sync::OnceLock;

const BASE_URL: &str = "https://www.megalobiz.com";
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64)";

fn not_found() -> AtuneError {
    AtuneError::Parse {
        context: "megalobiz",
        message: "Lyrics unavailable".to_string(),
    }
}

fn lrc_path_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"href=["'](/lrc/maker/download/[^"']+)["']"#)
            .unwrap_or_else(|_| unreachable!())
    })
}

fn lrc_span_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?s)id=["']lrc_[^"']*_details["'][^>]*>(.*?)</span>"#)
            .unwrap_or_else(|_| unreachable!())
    })
}

fn html_tag_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"<[^>]+>").unwrap_or_else(|_| unreachable!()))
}

/// Extract the lyrics text from a detail page's HTML (the
/// `lrc_<…>_details` span, or the whole page when it is absent).
pub fn extract_lyrics_text(detail_html: &str) -> Option<String> {
    let raw = lrc_span_regex()
        .captures(detail_html)
        .and_then(|captures| captures.get(1))
        .map(|m| m.as_str())
        .unwrap_or(detail_html);
    let cleaned = raw
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
        .replace("<br>", "\n")
        .replace("<br/>", "\n")
        .replace("<br />", "\n");
    let cleaned = html_tag_regex().replace_all(&cleaned, "");
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned.to_string())
    }
}

/// Find the first download path in a search page's HTML.
pub fn find_lrc_path(search_html: &str) -> Option<String> {
    lrc_path_regex()
        .captures(search_html)
        .and_then(|captures| captures.get(1))
        .map(|m| m.as_str().to_string())
}

pub struct MegalobizClient {
    client: reqwest::Client,
}

impl MegalobizClient {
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

    async fn fetch_html(&self, url: &str) -> Result<Option<String>> {
        let response = self
            .client
            .get(url)
            .header("User-Agent", USER_AGENT)
            .send()
            .await
            .map_err(|e| AtuneError::Network(e.to_string()))?;
        if !response.status().is_success() {
            return Ok(None);
        }
        let text = response
            .text()
            .await
            .map_err(|e| AtuneError::Network(e.to_string()))?;
        Ok(Some(text))
    }

    /// `MegalobizLyrics.getLyrics` — search, follow, extract.
    ///
    /// # Errors
    /// Returns `AtuneError::Parse` ("Lyrics unavailable") when nothing
    /// is found, plus transport errors.
    pub async fn get_lyrics(&self, title: &str, artist: &str) -> Result<String> {
        let query = format!("{} {}", artist.trim(), title.trim());
        let mut search_url = reqwest::Url::parse(&format!("{BASE_URL}/searchall"))
            .map_err(|e| AtuneError::Network(e.to_string()))?;
        search_url.query_pairs_mut().append_pair("qry", &query);
        let search_html = self
            .fetch_html(search_url.as_str())
            .await?
            .ok_or_else(not_found)?;
        let path = find_lrc_path(&search_html).ok_or_else(not_found)?;
        let detail_html = self
            .fetch_html(&format!("{BASE_URL}{path}"))
            .await?
            .ok_or_else(not_found)?;
        extract_lyrics_text(&detail_html).ok_or_else(not_found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_path_and_span_extraction() {
        let search = r#"<a href="/lrc/maker/download/queen-bohemian-rhapsody.lrc">LRC</a>"#;
        assert_eq!(
            find_lrc_path(search).as_deref(),
            Some("/lrc/maker/download/queen-bohemian-rhapsody.lrc")
        );
        let detail = r#"<span id="lrc_123_details">[00:01.00]Is this the real life?<br>[00:05.00]Is this just fantasy?</span>"#;
        assert_eq!(
            extract_lyrics_text(detail).as_deref(),
            Some("[00:01.00]Is this the real life?\n[00:05.00]Is this just fantasy?")
        );
        // Kotlin unescapes `&lt;`/`&gt;`/`&amp;` first, then strips
        // `<[^>]+>` tags — so the literal `<tag>` text is removed
        // too, leaving its surrounding spaces behind.
        let escaped = r#"<span id="lrc_1_details">A &lt;tag&gt; &amp; more<br/>next</span>"#;
        assert_eq!(
            extract_lyrics_text(escaped).as_deref(),
            Some("A  & more\nnext")
        );
        assert!(extract_lyrics_text("<span></span>").is_none());
    }
}
