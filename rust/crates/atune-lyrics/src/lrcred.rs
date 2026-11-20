//! lrc.red client — port of `lyrics/lrcred/` (`LrcRed.kt`).
//!
//! Search `https://lrc.red/search.json?q=<clean title> <primary
//! artist>`, rank the hits (ISRC validity, title score, artist
//! match, duration within 3 s), then fetch the TTML at
//! `https://lrc.red/s/<ISRC>.ttml`.
//!
//! Normalization is NFKD + strip combining marks + lowercase +
//! strip non-alphanumeric in Kotlin; Rust has no ICU here, so the
//! fold is a hand-rolled Latin diacritic map (documented
//! approximation — it covers the Latin-1/Latin Extended-A
//! precomposed letters the scoring path meets in practice).

use std::time::Duration;

use atune_core::{AtuneError, Result};
use regex::Regex;
use serde::Deserialize;
use std::sync::OnceLock;

const BASE_URL: &str = "https://lrc.red/";
const DEFAULT_CONTACT: &str = "https://github.com/rukamori/ArchiveTune; me@miuka.moe";
const MAX_DURATION_DELTA_SECONDS: f64 = 3.0;
const MAX_RESULTS: usize = 3;

fn not_found() -> AtuneError {
    AtuneError::Parse {
        context: "lrcred",
        message: "Lyrics unavailable".to_string(),
    }
}

fn isrc_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[A-Z0-9]{12}$").unwrap_or_else(|_| unreachable!()))
}

fn bracket_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    // Kotlin's pattern, translated: `\[` inside a class is an escaped
    // literal `[` — the Rust `regex` crate has no nested classes, so
    // `[(\\[]` would not parse as intended.
    RE.get_or_init(|| Regex::new(r"\s*[(\[【][^)\]】]*[)\]】]").unwrap_or_else(|_| unreachable!()))
}

fn featuring_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)\s+(?:feat\.?|ft\.?|featuring)\s+.*$").unwrap_or_else(|_| unreachable!())
    })
}

fn artist_separator_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)\s*(?:,|&|/|\band\b|\bx\b|\bwith\b|\bfeat\.?|\bft\.?)\s*")
            .unwrap_or_else(|_| unreachable!())
    })
}

/// Fold a precomposed Latin letter to its base ASCII letter.
fn fold_diacritic(c: char) -> Option<char> {
    Some(match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => 'c',
        'ď' | 'đ' | 'ð' => 'd',
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => 'e',
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => 'g',
        'ĥ' | 'ħ' => 'h',
        'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => 'i',
        'ĵ' => 'j',
        'ķ' => 'k',
        'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => 'l',
        'ñ' | 'ń' | 'ņ' | 'ň' | 'ŉ' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => 'o',
        'ŕ' | 'ŗ' | 'ř' => 'r',
        'ś' | 'ŝ' | 'ş' | 'š' | 'ș' => 's',
        'ţ' | 'ť' | 'ŧ' | 'ț' => 't',
        'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => 'u',
        'ŵ' => 'w',
        'ý' | 'ÿ' | 'ŷ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        'æ' => 'a', // NFKD would expand æ; single-letter fold is close enough for scoring
        'œ' => 'o',
        'ß' => 's',
        _ => return None,
    })
}

/// `normalize`: NFKD-fold, lowercase, keep only letters/digits.
pub fn normalize(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        if let Some(folded) = fold_diacritic(c) {
            out.push(folded);
        } else if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        }
    }
    out
}

/// `cleanTitle`: strip bracketed and featuring suffixes, cut at " - ".
pub fn clean_title(title: &str) -> String {
    let cleaned = bracket_regex().replace_all(title, "");
    let cleaned = featuring_regex().replace_all(&cleaned, "");
    let cleaned = cleaned.split(" - ").next().unwrap_or("").trim();
    if cleaned.is_empty() {
        title.trim().to_string()
    } else {
        cleaned.to_string()
    }
}

/// `primaryArtist`: the first artist in a separator-separated list.
pub fn primary_artist(artist: &str) -> String {
    artist_separator_regex()
        .split(artist)
        .find(|part| !part.trim().is_empty())
        .map(str::trim)
        .unwrap_or(artist)
        .to_string()
}

/// `splitArtists`: normalized, distinct artist names.
pub fn split_artists(artist: &str) -> Vec<String> {
    let mut out: Vec<String> = artist_separator_regex()
        .split(artist)
        .map(normalize)
        .filter(|part| !part.is_empty())
        .collect();
    out.dedup();
    out
}

fn title_score(wanted: &str, candidate: &str) -> i64 {
    if candidate.is_empty() {
        0
    } else if candidate == wanted {
        2
    } else if candidate.contains(wanted) || wanted.contains(candidate) {
        1
    } else {
        0
    }
}

fn artist_matches(wanted_artists: &[String], candidate_artist: &str) -> bool {
    let candidates = split_artists(candidate_artist);
    let joined = normalize(candidate_artist);
    wanted_artists.iter().any(|wanted| {
        joined.contains(wanted.as_str())
            || candidates.iter().any(|candidate| {
                candidate.contains(wanted.as_str()) || wanted.contains(candidate.as_str())
            })
    })
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct SearchResponse {
    #[serde(default)]
    hits: Vec<SearchHit>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SearchHit {
    pub isrc: String,
    pub title: String,
    pub artist: String,
    #[serde(default)]
    pub duration: Option<f64>,
    #[serde(rename = "byModel", default)]
    pub by_model: bool,
}

/// Rank the search hits exactly like Kotlin's `search()`.
pub fn rank_hits(
    hits: Vec<SearchHit>,
    title: &str,
    artist: &str,
    duration_seconds: i64,
) -> Vec<SearchHit> {
    let wanted_title = normalize(&clean_title(title));
    let wanted_artists = split_artists(artist);
    if wanted_title.is_empty() || wanted_artists.is_empty() {
        return Vec::new();
    }
    let mut ranked: Vec<(SearchHit, i64, f64)> = Vec::new();
    for hit in hits {
        if !isrc_regex().is_match(&hit.isrc) {
            continue;
        }
        let score = title_score(&wanted_title, &normalize(&clean_title(&hit.title)));
        if score == 0 || !artist_matches(&wanted_artists, &hit.artist) {
            continue;
        }
        let delta = if duration_seconds > 0 {
            hit.duration.map(|d| (d - duration_seconds as f64).abs())
        } else {
            None
        };
        if let Some(delta) = delta {
            if delta > MAX_DURATION_DELTA_SECONDS {
                continue;
            }
        }
        ranked.push((hit, score, delta.unwrap_or(f64::MAX)));
    }
    ranked.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| a.0.by_model.cmp(&b.0.by_model))
            .then_with(|| a.2.partial_cmp(&b.2).unwrap_or(std::cmp::Ordering::Equal))
    });
    let mut seen: Vec<String> = Vec::new();
    let mut out: Vec<SearchHit> = Vec::new();
    for (hit, _, _) in ranked {
        if !seen.contains(&hit.isrc) {
            seen.push(hit.isrc.clone());
            out.push(hit);
        }
    }
    out
}

pub struct LrcRedClient {
    client: reqwest::Client,
    user_agent: String,
}

impl LrcRedClient {
    /// # Errors
    /// Returns `AtuneError::Network` if the HTTP client cannot be built.
    pub fn new() -> Result<Self> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_millis(10_000))
            .connect_timeout(Duration::from_millis(5_000))
            .build()
            .map_err(|e| AtuneError::Network(e.to_string()))?;
        Ok(Self {
            client,
            user_agent: format!("ArchiveTune (+{DEFAULT_CONTACT})"),
        })
    }

    /// `LrcRed.setUserAgent(appName, versionName)`.
    pub fn set_user_agent(&mut self, app_name: &str, version_name: &str) {
        self.user_agent = format!("{app_name}/{version_name} (+{DEFAULT_CONTACT})");
    }

    /// `LrcRed.search` — the ranked hits.
    ///
    /// # Errors
    /// Returns `AtuneError::Network` on transport failure and
    /// `AtuneError::Parse` on a malformed response.
    pub async fn search(
        &self,
        title: &str,
        artist: &str,
        duration_seconds: i64,
    ) -> Result<Vec<SearchHit>> {
        let query_title = title.trim();
        let query_artist = artist.trim();
        if query_title.is_empty() || query_artist.is_empty() {
            return Err(AtuneError::InvalidArgument(
                "Song title and artist are required".to_string(),
            ));
        }
        let mut url = reqwest::Url::parse(&format!("{BASE_URL}search.json"))
            .map_err(|e| AtuneError::Network(e.to_string()))?;
        url.query_pairs_mut().append_pair(
            "q",
            format!(
                "{} {}",
                clean_title(query_title),
                primary_artist(query_artist)
            )
            .trim(),
        );
        let text = self
            .client
            .get(url)
            .header("User-Agent", &self.user_agent)
            .header("Accept", "application/json")
            .send()
            .await
            .map_err(|e| AtuneError::Network(e.to_string()))?
            .error_for_status()
            .map_err(|e| AtuneError::Network(e.to_string()))?
            .text()
            .await
            .map_err(|e| AtuneError::Network(e.to_string()))?;
        let response: SearchResponse =
            serde_json::from_str(&text).map_err(|e| AtuneError::Parse {
                context: "lrcred",
                message: e.to_string(),
            })?;
        Ok(rank_hits(response.hits, title, artist, duration_seconds))
    }

    /// `LrcRed.fetchTtml` — the TTML for one ISRC.
    ///
    /// # Errors
    /// Returns `AtuneError::Parse` on an invalid ISRC and
    /// `AtuneError::Network` on transport failure.
    pub async fn fetch_ttml(&self, isrc: &str) -> Result<String> {
        if !isrc_regex().is_match(isrc) {
            return Err(AtuneError::Parse {
                context: "lrcred",
                message: "Invalid lrc.red ISRC".to_string(),
            });
        }
        let text = self
            .client
            .get(format!("{BASE_URL}s/{isrc}.ttml"))
            .header("User-Agent", &self.user_agent)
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

    /// `LrcRed.getLyrics` — the best match's TTML.
    ///
    /// # Errors
    /// Returns `AtuneError::Parse` ("Lyrics unavailable") when nothing
    /// matches, plus the search/fetch errors.
    pub async fn get_lyrics(
        &self,
        title: &str,
        artist: &str,
        duration_seconds: i64,
    ) -> Result<String> {
        let hits = self.search(title, artist, duration_seconds).await?;
        let first = hits.first().ok_or_else(not_found)?;
        self.fetch_ttml(&first.isrc).await
    }

    /// `LrcRed.getAllLyrics` — up to 3 matches' TTML, in order.
    ///
    /// # Errors
    /// Propagates the first search/fetch error.
    pub async fn get_all_lyrics(
        &self,
        title: &str,
        artist: &str,
        duration_seconds: i64,
    ) -> Result<Vec<String>> {
        let hits = self.search(title, artist, duration_seconds).await?;
        let mut out = Vec::new();
        for hit in hits.iter().take(MAX_RESULTS) {
            out.push(self.fetch_ttml(&hit.isrc).await?);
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
    fn normalize_and_clean_title() {
        assert_eq!(normalize("Beyoncé feat. Jay-Z"), "beyoncefeatjayz");
        assert_eq!(normalize(" Hello, World! "), "helloworld");
        assert_eq!(
            clean_title("Bohemian Rhapsody (Remastered)"),
            "Bohemian Rhapsody"
        );
        assert_eq!(clean_title("Song feat. Someone"), "Song");
        assert_eq!(clean_title("Song - Live"), "Song");
        assert_eq!(primary_artist("Queen & David Bowie"), "Queen");
        assert_eq!(split_artists("A, B & C"), vec!["a", "b", "c"]);
    }

    #[test]
    fn rank_hits_scores() {
        let hits = vec![
            SearchHit {
                isrc: "GBUM71029604".to_string(),
                title: "Bohemian Rhapsody".to_string(),
                artist: "Queen".to_string(),
                duration: Some(354.0),
                by_model: false,
            },
            SearchHit {
                isrc: "BAD".to_string(),
                title: "Bohemian Rhapsody".to_string(),
                artist: "Queen".to_string(),
                duration: Some(354.0),
                by_model: false,
            },
            SearchHit {
                isrc: "GBUM71029605".to_string(),
                title: "Bohemian Rhapsody (Live)".to_string(),
                artist: "Queen".to_string(),
                duration: Some(400.0),
                by_model: true,
            },
        ];
        let ranked = rank_hits(hits, "Bohemian Rhapsody", "Queen", 355);
        assert_eq!(ranked.len(), 1);
        assert_eq!(ranked[0].isrc, "GBUM71029604");
    }
}
