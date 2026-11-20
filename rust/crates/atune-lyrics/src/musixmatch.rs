//! Musixmatch client — port of `lyrics/musixmatch/` (`Musixmatch.kt`,
//! `MusixmatchInternal.kt`, `MusixmatchSearch.kt`,
//! `MusixmatchTtml.kt`, `LyricsFormat.kt`, `SearchTokenState.kt`,
//! `MusixmatchError.kt`, `models/`).
//!
//! `https://apic-appmobile.musixmatch.com/ws/1.1/` with a token
//! (`token.get`, `app_id` `mac-ios-v2.0`), a macro call
//! (`macro.subtitles.get`, namespace `lyrics_richsynched`), and a
//! ranked-search fallback. RichSync is rendered to TTML, subtitles
//! to LRC, plain lyrics as-is.
//!
//! Concurrency note: Kotlin fans the search candidates out with
//! coroutines; Rust uses `tokio::task::JoinSet` + a semaphore (2).
//! `get_all_lyrics` delivers successes in completion order after
//! the fan-out finishes (Kotlin streams them); the delivered set
//! is the same.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use atune_core::{AtuneError, Result};
use serde::Deserialize;
use tokio::sync::{Mutex, Semaphore};

const BASE_URL: &str = "https://apic-appmobile.musixmatch.com/ws/1.1/";
const APP_ID: &str = "mac-ios-v2.0";
const SEARCH_PAGE_SIZE: usize = 20;
const SEARCH_MAX_CANDIDATES: usize = 4;
const SEARCH_CONCURRENCY: usize = 2;
const DURATION_TOLERANCE: i64 = 8;
const SEARCH_FALLBACK_MAX_ATTEMPTS: usize = 2;

/// `MusixmatchError` (`MusixmatchError.kt`).
#[derive(Debug, Clone, PartialEq)]
pub enum MusixmatchError {
    TokenInvalid(String),
    RateLimited(String),
    NoMatch(String),
    Restricted(String),
    Instrumental(String),
    ServerError(i64),
    MalformedResponse(String),
    Mismatch(String),
}

impl MusixmatchError {
    fn message(&self) -> String {
        match self {
            Self::TokenInvalid(detail) => format!("Token invalid: {detail}"),
            Self::RateLimited(detail) => format!("Rate limited: {detail}"),
            Self::NoMatch(detail) => format!("No match: {detail}"),
            Self::Restricted(detail) => format!("Lyrics restricted: {detail}"),
            Self::Instrumental(detail) => detail.clone(),
            Self::ServerError(code) => format!("Server error: {code}"),
            Self::MalformedResponse(detail) => format!("Malformed response: {detail}"),
            Self::Mismatch(detail) => format!("Match rejected: {detail}"),
        }
    }
}

impl From<MusixmatchError> for AtuneError {
    fn from(error: MusixmatchError) -> Self {
        match &error {
            MusixmatchError::TokenInvalid(_)
            | MusixmatchError::RateLimited(_)
            | MusixmatchError::ServerError(_) => AtuneError::Network(error.message()),
            MusixmatchError::NoMatch(_)
            | MusixmatchError::Mismatch(_)
            | MusixmatchError::Restricted(_)
            | MusixmatchError::Instrumental(_)
            | MusixmatchError::MalformedResponse(_) => AtuneError::Parse {
                context: "musixmatch",
                message: error.message(),
            },
        }
    }
}

// ---------------------------------------------------------------- models

/// The Musixmatch envelope. The body is kept as a JSON value and
/// decoded into the caller's type afterwards: a generic
/// `ApiResponse<T>` would make serde's derive demand `T: Default`
/// for the `#[serde(default)]` fields.
#[derive(Debug, Clone, PartialEq, Deserialize)]
struct ApiResponse {
    #[serde(default)]
    message: Option<ApiMessage>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct ApiMessage {
    #[serde(default)]
    header: MusixmatchHeader,
    #[serde(default)]
    body: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Default)]
struct MusixmatchHeader {
    #[serde(rename = "status_code", default)]
    status_code: i64,
    #[serde(rename = "execute_time", default)]
    execute_time: f64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct TokenBody {
    #[serde(rename = "user_token", default)]
    user_token: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SearchBody {
    #[serde(rename = "track_list", default)]
    pub track_list: Vec<SearchTrackItem>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SearchTrackItem {
    #[serde(default)]
    pub track: Option<Track>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Track {
    #[serde(rename = "track_id", default)]
    pub track_id: i64,
    #[serde(rename = "commontrack_id", default)]
    pub common_track_id: i64,
    #[serde(rename = "track_name", default)]
    pub track_name: String,
    #[serde(rename = "artist_name", default)]
    pub artist_name: String,
    #[serde(rename = "album_name", default)]
    pub album_name: String,
    #[serde(rename = "track_rating", default)]
    pub track_rating: i64,
    #[serde(rename = "track_length", default)]
    pub track_length: i64,
    #[serde(rename = "has_richsync", default)]
    pub has_richsync: i64,
    #[serde(rename = "has_subtitles", default)]
    pub has_subtitles: i64,
    #[serde(rename = "has_lyrics", default)]
    pub has_lyrics: i64,
    #[serde(rename = "has_lyrics_crowd", default)]
    pub has_lyrics_crowd: i64,
    #[serde(default)]
    pub instrumental: i64,
}

impl Track {
    #[must_use]
    pub fn is_instrumental(&self) -> bool {
        self.instrumental == 1
    }

    #[must_use]
    pub fn is_richsync_available(&self) -> bool {
        self.has_richsync == 1
    }

    #[must_use]
    pub fn is_subtitles_available(&self) -> bool {
        self.has_subtitles == 1
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct MacroResponseBody {
    #[serde(rename = "macro_calls", default)]
    macro_calls: Option<MacroCalls>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Default)]
struct MacroCalls {
    #[serde(rename = "matcher.track.get", default)]
    matcher_track_get: Option<MacroCall>,
    #[serde(rename = "track.lyrics.get", default)]
    track_lyrics_get: Option<MacroCall>,
    #[serde(rename = "track.subtitles.get", default)]
    track_subtitles_get: Option<MacroCall>,
    #[serde(rename = "track.richsync.get", default)]
    track_richsync_get: Option<MacroCall>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Default)]
struct MacroCall {
    #[serde(default)]
    message: MacroMessage,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Default)]
struct MacroMessage {
    #[serde(default)]
    header: MusixmatchHeader,
    #[serde(default)]
    body: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct MatcherBody {
    #[serde(default)]
    track: Option<Track>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct LyricsBody {
    #[serde(default)]
    lyrics: Option<LyricsData>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct LyricsData {
    #[serde(rename = "lyrics_id", default)]
    lyrics_id: i64,
    #[serde(rename = "lyrics_body", default)]
    lyrics_body: Option<String>,
    #[serde(default)]
    restricted: i64,
    #[serde(default)]
    instrumental: i64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct SubtitlesBody {
    #[serde(rename = "subtitle_list", default)]
    subtitle_list: Vec<SubtitleItem>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct SubtitleItem {
    #[serde(default)]
    subtitle: Option<SubtitleData>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct SubtitleBody {
    #[serde(default)]
    subtitle: Option<SubtitleData>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct SubtitleData {
    #[serde(rename = "subtitle_body", default)]
    subtitle_body: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SubtitleLine {
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub time: Option<SubtitleTime>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SubtitleTime {
    #[serde(default)]
    pub total: f64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct RichSyncBody {
    #[serde(default)]
    richsync: Option<RichSyncData>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct RichSyncData {
    #[serde(rename = "richsync_id", default)]
    richsync_id: i64,
    #[serde(rename = "richsync_body", default)]
    richsync_body: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct RichSyncLine {
    #[serde(rename = "ts", default)]
    pub start_time: f64,
    #[serde(rename = "te", default)]
    pub end_time: f64,
    #[serde(rename = "l", default)]
    pub words: Vec<RichSyncWord>,
    #[serde(rename = "x", default)]
    pub text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct RichSyncWord {
    #[serde(rename = "c", default)]
    pub text: String,
    #[serde(rename = "o", default)]
    pub offset: f64,
}

/// `MacroTarget` (`MusixmatchInternal.kt`).
#[derive(Debug, Clone, PartialEq)]
pub enum MacroTarget {
    ByName {
        title: String,
        artist: String,
        album: String,
        duration_seconds: i64,
    },
    ById {
        track_id: i64,
        title: String,
        artist: String,
        duration_seconds: i64,
    },
}

/// `ResolvedLyrics` (`MusixmatchInternal.kt`).
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedLyrics {
    pub lyrics: String,
    pub quality: i64,
    pub terminal_error: Option<MusixmatchError>,
}

/// `SearchCandidate` (`MusixmatchInternal.kt`).
#[derive(Debug, Clone, PartialEq)]
pub struct SearchCandidate {
    pub track: Track,
    pub demerit: i64,
}

// Kotlin carries the candidate on every outcome; this port only
// reads `rank`/`error` so far, so the field is kept for parity.
#[allow(dead_code)]
enum CandidateOutcome {
    Success {
        candidate: SearchCandidate,
        rank: usize,
        lyrics: ResolvedLyrics,
    },
    TerminalFailure {
        candidate: SearchCandidate,
        rank: usize,
        error: MusixmatchError,
    },
    LocalFailure {
        candidate: SearchCandidate,
        rank: usize,
        error: MusixmatchError,
    },
}

fn outcome_rank(outcome: &CandidateOutcome) -> usize {
    match outcome {
        CandidateOutcome::Success { rank, .. }
        | CandidateOutcome::TerminalFailure { rank, .. }
        | CandidateOutcome::LocalFailure { rank, .. } => *rank,
    }
}

/// `FALLBACK_SUCCESS_COMPARATOR` (`MusixmatchSearch.kt`): lower
/// demerit, higher quality, higher rating, lower rank wins.
fn fallback_success_comparator(
    a: &(SearchCandidate, usize, ResolvedLyrics),
    b: &(SearchCandidate, usize, ResolvedLyrics),
) -> std::cmp::Ordering {
    a.0.demerit
        .cmp(&b.0.demerit)
        .then_with(|| b.2.quality.cmp(&a.2.quality))
        .then_with(|| b.0.track.track_rating.cmp(&a.0.track.track_rating))
        .then_with(|| a.1.cmp(&b.1))
}

// ------------------------------------------------------------- token state

struct TokenStateInner {
    token: String,
    terminal_failure: Option<MusixmatchError>,
    renewal_failed: bool,
    renewal_used: bool,
}

/// `SearchTokenState` (`SearchTokenState.kt`): one renewal per
/// operation, terminal failures stop everything.
#[derive(Clone)]
struct TokenState {
    inner: Arc<Mutex<TokenStateInner>>,
}

impl TokenState {
    fn new(token: String) -> Self {
        Self {
            inner: Arc::new(Mutex::new(TokenStateInner {
                token,
                terminal_failure: None,
                renewal_failed: false,
                renewal_used: false,
            })),
        }
    }

    /// Best-effort renewal-failure flag (used only as a pre-check
    /// before starting fan-out work; the authoritative check is
    /// inside `execute`).
    fn is_renewal_failed(&self) -> bool {
        self.inner
            .try_lock()
            .map(|guard| guard.renewal_failed)
            .unwrap_or(false)
    }
}

// ------------------------------------------------------------------ client

struct Inner {
    http: reqwest::Client,
    cached_token: Mutex<Option<String>>,
}

pub struct MusixmatchClient {
    inner: Arc<Inner>,
}

impl MusixmatchClient {
    /// # Errors
    /// Returns `AtuneError::Network` if the HTTP client cannot be built.
    pub fn new() -> Result<Self> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_millis(20_000))
            .connect_timeout(Duration::from_millis(15_000))
            .build()
            .map_err(|e| AtuneError::Network(e.to_string()))?;
        Ok(Self {
            inner: Arc::new(Inner {
                http: client,
                cached_token: Mutex::new(None),
            }),
        })
    }

    /// `Musixmatch.getLyrics`.
    ///
    /// # Errors
    /// Returns `AtuneError::Parse` ("Lyrics unavailable") when nothing
    /// matches, plus token/transport errors.
    pub async fn get_lyrics(
        &self,
        title: &str,
        artist: &str,
        album: Option<&str>,
        duration_seconds: i64,
    ) -> Result<String> {
        let clean_title = title.trim();
        let clean_artist = artist.trim();
        let clean_album = album.map(str::trim).unwrap_or("").to_string();
        if clean_title.is_empty() || clean_artist.is_empty() {
            return Err(AtuneError::InvalidArgument(
                "Song title and artist are required".to_string(),
            ));
        }
        let token = self.inner.get_token().await?;
        let state = TokenState::new(token);
        let target = MacroTarget::ByName {
            title: clean_title.to_string(),
            artist: clean_artist.to_string(),
            album: clean_album,
            duration_seconds,
        };
        match self.resolve_request(&state, target, "playback").await {
            Ok(resolved) => {
                if let Some(error) = resolved.terminal_error {
                    return Err(error.into());
                }
                Ok(resolved.lyrics)
            }
            Err(MusixmatchError::Instrumental(_)) => Ok("♪ Instrumental ♪".to_string()),
            Err(MusixmatchError::NoMatch(_) | MusixmatchError::Mismatch(_)) => self
                .resolve_search_fallback(&state, clean_title, clean_artist, duration_seconds)
                .await
                .map_err(AtuneError::from),
            Err(error) => Err(error.into()),
        }
    }

    /// `Musixmatch.getAllLyrics` — the fan-out's successes, in
    /// completion order; a terminal error throws after the fan-out.
    ///
    /// # Errors
    /// Returns the best terminal error when the fan-out ends with
    /// one, plus token/transport errors.
    pub async fn get_all_lyrics(
        &self,
        title: &str,
        artist: &str,
        album: Option<&str>,
        duration_seconds: i64,
    ) -> Result<Vec<String>> {
        let clean_title = title.trim();
        let clean_artist = artist.trim();
        if clean_title.is_empty() || clean_artist.is_empty() {
            return Ok(Vec::new());
        }
        let token = self.inner.get_token().await?;
        let state = TokenState::new(token);
        let search_body = self
            .inner
            .execute(&state, |token| {
                let inner = Arc::clone(&self.inner);
                let title = clean_title.to_string();
                let artist = clean_artist.to_string();
                async move {
                    inner
                        .execute_track_search(&title, &artist, token, "fan-out")
                        .await
                }
            })
            .await?;
        let candidates = select_search_candidates(
            &search_body,
            clean_title,
            duration_seconds,
            SEARCH_MAX_CANDIDATES,
        );
        if candidates.is_empty() {
            let target = MacroTarget::ByName {
                title: clean_title.to_string(),
                artist: clean_artist.to_string(),
                album: album.map(str::trim).unwrap_or("").to_string(),
                duration_seconds,
            };
            return match self.resolve_request(&state, target, "title-fallback").await {
                Ok(resolved) => {
                    if let Some(error) = resolved.terminal_error {
                        return Err(error.into());
                    }
                    Ok(vec![resolved.lyrics])
                }
                Err(MusixmatchError::Instrumental(_)) => Ok(Vec::new()),
                Err(
                    error @ (MusixmatchError::TokenInvalid(_) | MusixmatchError::RateLimited(_)),
                ) => Err(error.into()),
                Err(_) => Ok(Vec::new()),
            };
        }
        let stop = Arc::new(AtomicBool::new(false));
        let semaphore = Arc::new(Semaphore::new(SEARCH_CONCURRENCY));
        let mut join_set: tokio::task::JoinSet<(
            usize,
            Option<ResolvedLyrics>,
            Option<MusixmatchError>,
        )> = tokio::task::JoinSet::new();
        for (index, candidate) in candidates.iter().enumerate() {
            let rank = index + 1;
            let inner = Arc::clone(&self.inner);
            let state = state.clone();
            let stop = Arc::clone(&stop);
            let semaphore = Arc::clone(&semaphore);
            let target = MacroTarget::ById {
                track_id: candidate.track.track_id,
                title: clean_title.to_string(),
                artist: clean_artist.to_string(),
                duration_seconds,
            };
            let client = MusixmatchClient {
                inner: Arc::clone(&inner),
            };
            join_set.spawn(async move {
                if stop.load(Ordering::SeqCst) || state.is_renewal_failed() {
                    return (rank, None, None);
                }
                let Ok(_permit) = semaphore.acquire_owned().await else {
                    return (rank, None, None);
                };
                if stop.load(Ordering::SeqCst) || state.is_renewal_failed() {
                    return (rank, None, None);
                }
                match client
                    .resolve_request(&state, target, &format!("fan-out ranked {rank}"))
                    .await
                {
                    Ok(resolved) => {
                        if let Some(error) = resolved.terminal_error.clone() {
                            stop.store(true, Ordering::SeqCst);
                            (rank, None, Some(error))
                        } else {
                            (rank, Some(resolved), None)
                        }
                    }
                    Err(MusixmatchError::Instrumental(_)) => (rank, None, None),
                    Err(
                        error
                        @ (MusixmatchError::TokenInvalid(_) | MusixmatchError::RateLimited(_)),
                    ) => {
                        stop.store(true, Ordering::SeqCst);
                        (rank, None, Some(error))
                    }
                    Err(_) => (rank, None, None),
                }
            });
        }
        let mut lyrics: Vec<String> = Vec::new();
        let mut terminals: Vec<(usize, MusixmatchError)> = Vec::new();
        while let Some(outcome) = join_set.join_next().await {
            let Ok((rank, resolved, terminal)) = outcome else {
                continue;
            };
            if let Some(resolved) = resolved {
                lyrics.push(resolved.lyrics);
            }
            if let Some(error) = terminal {
                terminals.push((rank, error));
            }
        }
        if let Some((_, error)) = terminals.into_iter().min_by_key(|(rank, _)| *rank) {
            return Err(error.into());
        }
        Ok(lyrics)
    }

    /// `Musixmatch.resolveRequest` (`Musixmatch.kt`).
    async fn resolve_request(
        &self,
        state: &TokenState,
        target: MacroTarget,
        context_label: &str,
    ) -> std::result::Result<ResolvedLyrics, MusixmatchError> {
        let calls = self
            .inner
            .execute(state, |token| {
                let target = target.clone();
                let context = context_label.to_string();
                let inner = Arc::clone(&self.inner);
                async move { inner.execute_macro(&target, token, &context).await }
            })
            .await?
            .macro_calls;
        let track = match &target {
            MacroTarget::ByName {
                title,
                artist,
                duration_seconds,
                ..
            } => {
                let matched = matched_track(&calls, None)?;
                validate_match(Some(&matched), title, artist, *duration_seconds)?;
                matched
            }
            MacroTarget::ById {
                track_id,
                title,
                artist,
                duration_seconds,
            } => {
                let matched = matched_track(&calls, Some(*track_id))?;
                if !title.is_empty() || !artist.is_empty() {
                    validate_match(Some(&matched), title, artist, *duration_seconds)?;
                } else if *duration_seconds > 0
                    && matched.track_length > 0
                    && (matched.track_length - *duration_seconds).abs() > DURATION_TOLERANCE
                {
                    return Err(MusixmatchError::Mismatch(
                        "Matcher metadata no longer matches candidate".to_string(),
                    ));
                }
                matched
            }
        };
        if calls
            .as_ref()
            .and_then(|c| c.track_lyrics_get.as_ref())
            .and_then(|call| call.message.body.as_ref())
            .and_then(|body| serde_json::from_value::<LyricsBody>(body.clone()).ok())
            .and_then(|lyrics_body| lyrics_body.lyrics)
            .is_some_and(|lyrics| lyrics.restricted == 1)
        {
            return Err(MusixmatchError::Restricted("Lyrics restricted".to_string()));
        }
        if track.is_instrumental() {
            return Err(MusixmatchError::Instrumental(
                "Track is instrumental".to_string(),
            ));
        }
        let inline_richsync = inline_body(&calls, |c| c.track_richsync_get.as_ref())
            .and_then(|body| serde_json::from_value::<RichSyncBody>(body).ok())
            .and_then(|richsync_body| richsync_body.richsync)
            .and_then(|richsync| richsync.richsync_body);
        let inline_subtitle = inline_body(&calls, |c| c.track_subtitles_get.as_ref())
            .and_then(|body| serde_json::from_value::<SubtitlesBody>(body).ok())
            .and_then(|subtitles| subtitles.subtitle_list.into_iter().next())
            .and_then(|item| item.subtitle)
            .and_then(|subtitle| subtitle.subtitle_body);
        let mut enrichment_terminal: Option<MusixmatchError> = None;
        if let Some(formatted) =
            format_rich_sync(inline_richsync.as_deref(), inline_subtitle.as_deref())
        {
            return Ok(ResolvedLyrics {
                lyrics: formatted.content,
                quality: formatted.quality,
                terminal_error: enrichment_terminal,
            });
        }
        if track.is_richsync_available() {
            let standalone = self
                .resolve_enrichment(state, |inner, token| {
                    let common = track.common_track_id;
                    let length = track.track_length;
                    async move {
                        inner
                            .fetch_rich_sync_separately(token, common, length)
                            .await
                    }
                })
                .await;
            if let Some(error) = standalone.terminal {
                enrichment_terminal = Some(error);
            }
            if let Some(richsync) = standalone.value {
                if let Some(formatted) =
                    format_rich_sync(Some(&richsync), inline_subtitle.as_deref())
                {
                    return Ok(ResolvedLyrics {
                        lyrics: formatted.content,
                        quality: formatted.quality,
                        terminal_error: enrichment_terminal,
                    });
                }
            }
        }
        let mut subtitle = try_lrc(inline_subtitle.as_deref());
        if subtitle.is_none() && enrichment_terminal.is_none() && track.is_subtitles_available() {
            let standalone = self
                .resolve_enrichment(state, |inner, token| {
                    let track_id = track.track_id;
                    let length = track.track_length;
                    async move {
                        inner
                            .fetch_subtitle_separately(token, track_id, length)
                            .await
                    }
                })
                .await;
            if let Some(error) = standalone.terminal {
                enrichment_terminal = Some(error);
            }
            subtitle = standalone.value.as_deref().and_then(|s| try_lrc(Some(s)));
        }
        if let Some(subtitle) = subtitle {
            return Ok(ResolvedLyrics {
                lyrics: subtitle,
                quality: 1,
                terminal_error: enrichment_terminal,
            });
        }
        let plain = calls
            .as_ref()
            .and_then(|c| c.track_lyrics_get.as_ref())
            .filter(|call| call.message.header.status_code == 200)
            .and_then(|call| call.message.body.as_ref())
            .and_then(|body| serde_json::from_value::<LyricsBody>(body.clone()).ok())
            .and_then(|lyrics_body| lyrics_body.lyrics)
            .and_then(|lyrics| lyrics.lyrics_body);
        if let Some(cleaned) = plain.as_deref().and_then(|s| try_plain(Some(s))) {
            return Ok(ResolvedLyrics {
                lyrics: cleaned,
                quality: 0,
                terminal_error: enrichment_terminal,
            });
        }
        if let Some(error) = enrichment_terminal {
            return Err(error);
        }
        Err(MusixmatchError::NoMatch(
            "No lyrics found in any format".to_string(),
        ))
    }

    /// Run one enrichment fetch through the token state. The fetch
    /// returns `Ok(None)` for ordinary failures and `Err` only for
    /// terminal token/rate errors.
    async fn resolve_enrichment<F, Fut>(&self, state: &TokenState, fetch: F) -> EnrichmentOutcome
    where
        F: Fn(Arc<Inner>, String) -> Fut,
        Fut: std::future::Future<Output = std::result::Result<Option<String>, MusixmatchError>>,
    {
        let result = self
            .inner
            .execute(state, |token| {
                let fetch = &fetch;
                let inner = Arc::clone(&self.inner);
                async move { fetch(inner, token).await }
            })
            .await;
        match result {
            Ok(value) => EnrichmentOutcome {
                value,
                terminal: None,
            },
            Err(error @ (MusixmatchError::TokenInvalid(_) | MusixmatchError::RateLimited(_))) => {
                EnrichmentOutcome {
                    value: None,
                    terminal: Some(error),
                }
            }
            Err(_) => EnrichmentOutcome {
                value: None,
                terminal: None,
            },
        }
    }

    /// `Musixmatch.resolveSearchFallback` (`MusixmatchSearch.kt`).
    async fn resolve_search_fallback(
        &self,
        state: &TokenState,
        title: &str,
        artist: &str,
        duration_seconds: i64,
    ) -> std::result::Result<String, MusixmatchError> {
        let body = self
            .inner
            .execute(state, |token| {
                let title = title.to_string();
                let artist = artist.to_string();
                let inner = Arc::clone(&self.inner);
                async move {
                    inner
                        .execute_track_search(&title, &artist, token, "fallback")
                        .await
                }
            })
            .await?;
        let candidates =
            select_search_candidates(&body, title, duration_seconds, SEARCH_FALLBACK_MAX_ATTEMPTS);
        if candidates.is_empty() {
            return Err(MusixmatchError::NoMatch(
                "Search fallback returned no usable lyrics".to_string(),
            ));
        }
        let mut join_set: tokio::task::JoinSet<CandidateOutcome> = tokio::task::JoinSet::new();
        for (index, candidate) in candidates.iter().enumerate() {
            let rank = index + 1;
            let candidate = candidate.clone();
            let target = MacroTarget::ById {
                track_id: candidate.track.track_id,
                title: title.to_string(),
                artist: artist.to_string(),
                duration_seconds,
            };
            let client = MusixmatchClient {
                inner: Arc::clone(&self.inner),
            };
            let state = state.clone();
            join_set.spawn(async move {
                let context = format!("fallback ranked {rank}");
                match client.resolve_request(&state, target, &context).await {
                    Ok(resolved) => CandidateOutcome::Success {
                        candidate,
                        rank,
                        lyrics: resolved,
                    },
                    Err(MusixmatchError::Instrumental(_)) => CandidateOutcome::LocalFailure {
                        candidate,
                        rank,
                        error: MusixmatchError::Instrumental("Track is instrumental".to_string()),
                    },
                    Err(
                        error
                        @ (MusixmatchError::TokenInvalid(_) | MusixmatchError::RateLimited(_)),
                    ) => CandidateOutcome::TerminalFailure {
                        candidate,
                        rank,
                        error,
                    },
                    Err(error) => CandidateOutcome::LocalFailure {
                        candidate,
                        rank,
                        error,
                    },
                }
            });
        }
        let mut outcomes: Vec<CandidateOutcome> = Vec::new();
        let mut best_success: Option<(SearchCandidate, usize, ResolvedLyrics)> = None;
        while let Some(outcome) = join_set.join_next().await {
            let Ok(outcome) = outcome else {
                continue;
            };
            if let CandidateOutcome::Success {
                candidate,
                rank,
                lyrics,
            } = &outcome
            {
                let better = match &best_success {
                    None => true,
                    Some((best_candidate, best_rank, best_lyrics)) => {
                        fallback_success_comparator(
                            &(candidate.clone(), *rank, lyrics.clone()),
                            &(best_candidate.clone(), *best_rank, best_lyrics.clone()),
                        ) == std::cmp::Ordering::Less
                    }
                };
                if better {
                    best_success = Some((candidate.clone(), *rank, lyrics.clone()));
                }
            }
            outcomes.push(outcome);
            if let Some((best_candidate, best_rank, best_lyrics)) = &best_success {
                let remaining: Vec<&SearchCandidate> = candidates
                    .iter()
                    .enumerate()
                    .filter(|(idx, _)| outcomes.iter().all(|o| outcome_rank(o) != idx + 1))
                    .map(|(_, candidate)| candidate)
                    .collect();
                let unbeatable = remaining.iter().all(|remaining| {
                    let max_possible = (
                        (*remaining).clone(),
                        candidates
                            .iter()
                            .position(|c| c == *remaining)
                            .map(|i| i + 1)
                            .unwrap_or(0),
                        ResolvedLyrics {
                            lyrics: String::new(),
                            quality: 2,
                            terminal_error: None,
                        },
                    );
                    fallback_success_comparator(
                        &(best_candidate.clone(), *best_rank, best_lyrics.clone()),
                        &max_possible,
                    ) != std::cmp::Ordering::Greater
                });
                if unbeatable && !remaining.is_empty() {
                    join_set.abort_all();
                    break;
                }
            }
        }
        if let Some((_, _, lyrics)) = best_success {
            return Ok(lyrics.lyrics);
        }
        if let Some(CandidateOutcome::TerminalFailure { error, .. }) = outcomes
            .iter()
            .filter(|o| matches!(o, CandidateOutcome::TerminalFailure { .. }))
            .min_by_key(|o| outcome_rank(o))
        {
            return Err(error.clone());
        }
        if let Some(CandidateOutcome::LocalFailure { error, .. }) = outcomes
            .iter()
            .filter(|o| matches!(o, CandidateOutcome::LocalFailure { .. }))
            .min_by_key(|o| outcome_rank(o))
        {
            return Err(error.clone());
        }
        Err(MusixmatchError::NoMatch(
            "Search fallback returned no usable lyrics".to_string(),
        ))
    }
}

/// The inline body of a macro call with HTTP 200, if any.
fn inline_body(
    calls: &Option<MacroCalls>,
    pick: impl Fn(&MacroCalls) -> Option<&MacroCall>,
) -> Option<serde_json::Value> {
    let call = calls.as_ref().and_then(pick)?;
    if call.message.header.status_code != 200 {
        return None;
    }
    call.message.body.clone()
}

struct EnrichmentOutcome {
    value: Option<String>,
    terminal: Option<MusixmatchError>,
}

impl Inner {
    async fn get_token(&self) -> std::result::Result<String, MusixmatchError> {
        {
            let cached = self.cached_token.lock().await;
            if let Some(token) = cached.as_ref() {
                return Ok(token.clone());
            }
        }
        let token = self.fetch_token().await?;
        let mut cached = self.cached_token.lock().await;
        *cached = Some(token.clone());
        Ok(token)
    }

    async fn renew_token(&self, previous: &str) -> std::result::Result<String, MusixmatchError> {
        let mut cached = self.cached_token.lock().await;
        if let Some(current) = cached.as_ref() {
            if current != previous {
                return Ok(current.clone());
            }
        }
        let token = self.fetch_token().await?;
        *cached = Some(token.clone());
        Ok(token)
    }

    async fn fetch_token(&self) -> std::result::Result<String, MusixmatchError> {
        let mut url = reqwest::Url::parse(&format!("{BASE_URL}token.get"))
            .map_err(|e| MusixmatchError::MalformedResponse(e.to_string()))?;
        url.query_pairs_mut().append_pair("app_id", APP_ID);
        let response =
            self.http.get(url).send().await.map_err(|e| {
                MusixmatchError::MalformedResponse(format!("token.get failed: {e}"))
            })?;
        let status = response.status();
        if status == reqwest::StatusCode::UNAUTHORIZED
            || status == reqwest::StatusCode::TOO_MANY_REQUESTS
        {
            return Err(MusixmatchError::RateLimited(format!(
                "HTTP {} on token.get",
                status.as_u16()
            )));
        }
        if status.as_u16() >= 500 {
            return Err(MusixmatchError::ServerError(i64::from(status.as_u16())));
        }
        if !status.is_success() {
            return Err(MusixmatchError::MalformedResponse(format!(
                "HTTP {} on token.get",
                status.as_u16()
            )));
        }
        let body = response.text().await.map_err(|e| {
            MusixmatchError::MalformedResponse(format!("token.get read failed: {e}"))
        })?;
        let parsed: ApiResponse = serde_json::from_str(&body).map_err(|_| {
            MusixmatchError::MalformedResponse("Failed to parse token response".to_string())
        })?;
        let status_code = parsed
            .message
            .as_ref()
            .map(|m| m.header.status_code)
            .unwrap_or(0);
        if status_code == 401 || status_code == 429 {
            return Err(MusixmatchError::RateLimited(format!(
                "Status code {status_code} on token.get"
            )));
        }
        if status_code >= 500 {
            return Err(MusixmatchError::ServerError(status_code));
        }
        if status_code != 200 {
            return Err(MusixmatchError::MalformedResponse(format!(
                "Status code {status_code} on token.get"
            )));
        }
        let token = parsed
            .message
            .and_then(|m| m.body)
            .and_then(|body| serde_json::from_value::<TokenBody>(body).ok())
            .and_then(|b| b.user_token)
            .unwrap_or_default();
        if token.is_empty() || token.chars().all(|c| c == '0') || token.starts_with("UpgradeOnly") {
            return Err(MusixmatchError::TokenInvalid(
                "Token missing or blacklisted".to_string(),
            ));
        }
        Ok(token)
    }

    /// `SearchTokenState.execute`: run with the current token, renew
    /// once on `TokenInvalid`, stop everything on `RateLimited`.
    async fn execute<T, F, Fut>(
        &self,
        state: &TokenState,
        op: F,
    ) -> std::result::Result<T, MusixmatchError>
    where
        F: Fn(String) -> Fut,
        Fut: std::future::Future<Output = std::result::Result<T, MusixmatchError>>,
    {
        {
            let guard = state.inner.lock().await;
            if let Some(error) = &guard.terminal_failure {
                return Err(error.clone());
            }
        }
        let previous = state.inner.lock().await.token.clone();
        match op(previous.clone()).await {
            Ok(value) => return Ok(value),
            Err(MusixmatchError::RateLimited(detail)) => {
                let error = MusixmatchError::RateLimited(detail);
                state.inner.lock().await.terminal_failure = Some(error.clone());
                return Err(error);
            }
            Err(MusixmatchError::TokenInvalid(_)) => {}
            Err(error) => return Err(error),
        }
        let retry_token = {
            let mut guard = state.inner.lock().await;
            if let Some(error) = &guard.terminal_failure {
                return Err(error.clone());
            }
            if guard.token != previous {
                guard.token.clone()
            } else {
                if guard.renewal_used {
                    return Err(MusixmatchError::TokenInvalid("Token invalid".to_string()));
                }
                guard.renewal_used = true;
                match self.renew_token(&previous).await {
                    Ok(token) => {
                        guard.token = token.clone();
                        token
                    }
                    Err(error) => {
                        guard.renewal_failed = true;
                        if let MusixmatchError::RateLimited(_) = &error {
                            guard.terminal_failure = Some(error.clone());
                            return Err(error);
                        }
                        return Err(MusixmatchError::TokenInvalid(
                            "Search token renewal failed".to_string(),
                        ));
                    }
                }
            }
        };
        match op(retry_token).await {
            Ok(value) => Ok(value),
            Err(error @ (MusixmatchError::TokenInvalid(_) | MusixmatchError::RateLimited(_))) => {
                state.inner.lock().await.terminal_failure = Some(error.clone());
                Err(error)
            }
            Err(error) => Err(error),
        }
    }

    async fn api_get(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> std::result::Result<(reqwest::StatusCode, String), MusixmatchError> {
        let mut url = reqwest::Url::parse(&format!("{BASE_URL}{path}"))
            .map_err(|e| MusixmatchError::MalformedResponse(e.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            for (name, value) in query {
                pairs.append_pair(name, value);
            }
        }
        let response = self
            .http
            .get(url)
            .header("Accept", "application/json")
            .header("Accept-Language", "en-US,en;q=0.9")
            .header("X-Cookie", "x-mxm-token-guid=")
            .header("x-mxm-app-version", "10.1.1")
            .header(
                "X-User-Agent",
                "Musixmatch/2025120901 CFNetwork/3860.300.31 Darwin/25.2.0",
            )
            .send()
            .await
            .map_err(|e| MusixmatchError::MalformedResponse(e.to_string()))?;
        let status = response.status();
        let body = response
            .text()
            .await
            .map_err(|e| MusixmatchError::MalformedResponse(e.to_string()))?;
        Ok((status, body))
    }

    async fn execute_track_search(
        &self,
        title: &str,
        artist: &str,
        token: String,
        _path_label: &str,
    ) -> std::result::Result<SearchBody, MusixmatchError> {
        let (status, body) = self
            .api_get(
                "track.search",
                &[
                    ("q_track", title.to_string()),
                    ("q_artist", artist.to_string()),
                    ("page_size", SEARCH_PAGE_SIZE.to_string()),
                    ("f_has_lyrics", "1".to_string()),
                    ("app_id", APP_ID.to_string()),
                    ("usertoken", token),
                ],
            )
            .await?;
        decode_api_response::<SearchBody>(status, &body, "search", false).and_then(|body| {
            body.ok_or_else(|| MusixmatchError::MalformedResponse("Empty search body".to_string()))
        })
    }

    async fn execute_macro(
        &self,
        target: &MacroTarget,
        token: String,
        _context_label: &str,
    ) -> std::result::Result<MacroResponseBody, MusixmatchError> {
        let mut query: Vec<(&str, String)> = vec![
            ("format", "json".to_string()),
            ("namespace", "lyrics_richsynched".to_string()),
            ("subtitle_format", "mxm".to_string()),
            ("app_id", APP_ID.to_string()),
            ("optional_calls", "track.richsync".to_string()),
            ("richsync_compact_type", "words".to_string()),
            ("usertoken", token),
        ];
        match target {
            MacroTarget::ByName {
                title,
                artist,
                album,
                duration_seconds,
            } => {
                query.push(("q_track", title.clone()));
                query.push(("q_artist", artist.clone()));
                if !album.trim().is_empty() {
                    query.push(("q_album", album.clone()));
                }
                if *duration_seconds > 0 {
                    query.push(("q_duration", duration_seconds.to_string()));
                    query.push(("f_subtitle_length", duration_seconds.to_string()));
                }
            }
            MacroTarget::ById { track_id, .. } => {
                query.push(("track_id", track_id.to_string()));
            }
        }
        let (status, body) = self.api_get("macro.subtitles.get", &query).await?;
        decode_api_response::<MacroResponseBody>(status, &body, "macro", false).and_then(|body| {
            body.ok_or_else(|| MusixmatchError::MalformedResponse("Empty macro body".to_string()))
        })
    }

    async fn fetch_rich_sync_separately(
        &self,
        token: String,
        common_track_id: i64,
        track_length: i64,
    ) -> std::result::Result<Option<String>, MusixmatchError> {
        if common_track_id <= 0 {
            return Ok(None);
        }
        let (status, body) = self
            .api_get(
                "track.richsync.get",
                &[
                    ("format", "json".to_string()),
                    ("subtitle_format", "mxm".to_string()),
                    ("app_id", APP_ID.to_string()),
                    ("richsync_compact_type", "words".to_string()),
                    ("commontrack_id", common_track_id.to_string()),
                    ("f_subtitle_length", track_length.to_string()),
                    ("q_duration", track_length.to_string()),
                    ("usertoken", token),
                ],
            )
            .await?;
        let parsed = decode_api_response::<RichSyncBody>(status, &body, "richsync", true)?;
        Ok(parsed
            .and_then(|richsync_body| richsync_body.richsync)
            .and_then(|richsync| richsync.richsync_body))
    }

    async fn fetch_subtitle_separately(
        &self,
        token: String,
        track_id: i64,
        track_length: i64,
    ) -> std::result::Result<Option<String>, MusixmatchError> {
        if track_id <= 0 {
            return Ok(None);
        }
        let mut query: Vec<(&str, String)> = vec![
            ("format", "json".to_string()),
            ("subtitle_format", "mxm".to_string()),
            ("app_id", APP_ID.to_string()),
            ("track_id", track_id.to_string()),
        ];
        if track_length > 0 {
            query.push(("f_subtitle_length", track_length.to_string()));
        }
        query.push(("usertoken", token));
        let (status, body) = self.api_get("track.subtitle.get", &query).await?;
        let parsed = decode_api_response::<SubtitleBody>(status, &body, "subtitle", true)?;
        Ok(parsed
            .and_then(|subtitle_body| subtitle_body.subtitle)
            .and_then(|subtitle| subtitle.subtitle_body))
    }
}

/// `matchedTrack` (`Musixmatch.kt`).
fn matched_track(
    calls: &Option<MacroCalls>,
    expected_track_id: Option<i64>,
) -> std::result::Result<Track, MusixmatchError> {
    let matcher = calls.as_ref().and_then(|c| c.matcher_track_get.as_ref());
    let status = matcher.map(|m| m.message.header.status_code).unwrap_or(0);
    if status != 200 {
        return Err(MusixmatchError::NoMatch(format!(
            "Matcher status code is {status}"
        )));
    }
    let track = matcher
        .and_then(|m| m.message.body.as_ref())
        .and_then(|body| serde_json::from_value::<MatcherBody>(body.clone()).ok())
        .and_then(|matcher_body| matcher_body.track)
        .ok_or_else(|| MusixmatchError::NoMatch("No track matched".to_string()))?;
    if let Some(expected) = expected_track_id {
        if track.track_id != expected {
            return Err(MusixmatchError::Mismatch(
                "Matcher track ID differs from requested ID".to_string(),
            ));
        }
    }
    Ok(track)
}

/// `decodeApiResponse` / `decodeStandaloneResponse`
/// (`MusixmatchInternal.kt`).
fn decode_api_response<T>(
    status: reqwest::StatusCode,
    body: &str,
    operation: &str,
    lenient: bool,
) -> std::result::Result<Option<T>, MusixmatchError>
where
    T: for<'de> Deserialize<'de>,
{
    if status == reqwest::StatusCode::UNAUTHORIZED {
        return Err(MusixmatchError::TokenInvalid(format!(
            "HTTP 401 on {operation}"
        )));
    }
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        return Err(MusixmatchError::RateLimited(format!(
            "HTTP 429 on {operation}"
        )));
    }
    if !status.is_success() {
        if lenient {
            return Ok(None);
        }
        if status.as_u16() >= 500 {
            return Err(MusixmatchError::ServerError(i64::from(status.as_u16())));
        }
        return Err(MusixmatchError::MalformedResponse(format!(
            "HTTP {} on {operation}",
            status.as_u16()
        )));
    }
    let parsed: ApiResponse = match serde_json::from_str(body) {
        Ok(parsed) => parsed,
        Err(_) => {
            if lenient {
                return Ok(None);
            }
            return Err(MusixmatchError::MalformedResponse(format!(
                "Failed to parse {operation} response"
            )));
        }
    };
    let status_code = parsed
        .message
        .as_ref()
        .map(|m| m.header.status_code)
        .unwrap_or(0);
    if status_code == 401 {
        return Err(MusixmatchError::TokenInvalid(format!(
            "Status code 401 on {operation}"
        )));
    }
    if status_code == 429 {
        return Err(MusixmatchError::RateLimited(format!(
            "Status code 429 on {operation}"
        )));
    }
    if status_code != 200 {
        if lenient {
            return Ok(None);
        }
        if status_code >= 500 {
            return Err(MusixmatchError::ServerError(status_code));
        }
        return Err(MusixmatchError::MalformedResponse(format!(
            "Status code {status_code} on {operation}"
        )));
    }
    match parsed.message.and_then(|m| m.body) {
        Some(body) => match serde_json::from_value::<T>(body) {
            Ok(decoded) => Ok(Some(decoded)),
            Err(_) => {
                if lenient {
                    Ok(None)
                } else {
                    Err(MusixmatchError::MalformedResponse(format!(
                        "Failed to parse {operation} body"
                    )))
                }
            }
        },
        None => {
            if lenient {
                Ok(None)
            } else {
                Err(MusixmatchError::MalformedResponse(format!(
                    "Empty {operation} body"
                )))
            }
        }
    }
}

// ----------------------------------------------------------- search helpers

/// `selectSearchCandidates` (`MusixmatchSearch.kt`).
pub fn select_search_candidates(
    body: &SearchBody,
    input_title: &str,
    duration_seconds: i64,
    limit: usize,
) -> Vec<SearchCandidate> {
    let mut tracks: Vec<Track> = body
        .track_list
        .iter()
        .filter_map(|item| item.track.clone())
        .filter(|track| {
            track.track_id > 0
                && !track.is_instrumental()
                && (duration_seconds <= 0
                    || track.track_length <= 0
                    || (track.track_length - duration_seconds).abs() <= DURATION_TOLERANCE)
        })
        .collect();
    let mut seen: HashSet<i64> = HashSet::new();
    tracks.retain(|track| seen.insert(track.track_id));
    let input_markers = version_markers(input_title);
    let mut candidates: Vec<SearchCandidate> = tracks
        .into_iter()
        .map(|track| {
            let demerit = version_demerit(&track, input_markers);
            SearchCandidate { track, demerit }
        })
        .collect();
    candidates.sort_by(|a, b| {
        a.demerit
            .cmp(&b.demerit)
            .then_with(|| b.track.track_rating.cmp(&a.track.track_rating))
    });
    candidates.truncate(limit);
    candidates
}

fn normalize_string(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// `validateMatch` (`MusixmatchSearch.kt`).
///
/// # Errors
/// Returns `MusixmatchError::NoMatch` when no track is given and
/// `MusixmatchError::Mismatch` when the track's length, title, or
/// artist does not match the input.
pub fn validate_match(
    track: Option<&Track>,
    input_title: &str,
    input_artist: &str,
    input_duration: i64,
) -> std::result::Result<(), MusixmatchError> {
    let Some(track) = track else {
        return Err(MusixmatchError::NoMatch("No track matched".to_string()));
    };
    if input_duration > 0
        && track.track_length > 0
        && (track.track_length - input_duration).abs() > DURATION_TOLERANCE
    {
        return Err(MusixmatchError::Mismatch(format!(
            "Track length {} differs from input {} by > {}",
            track.track_length, input_duration, DURATION_TOLERANCE
        )));
    }
    let norm_track_title = normalize_string(&track.track_name);
    let norm_input_title = normalize_string(input_title);
    let norm_track_artist = normalize_string(&track.artist_name);
    let norm_input_artist = normalize_string(input_artist);
    let title_ok = !norm_track_title.is_empty()
        && !norm_input_title.is_empty()
        && (norm_track_title.contains(&norm_input_title)
            || norm_input_title.contains(&norm_track_title));
    let artist_ok = !norm_track_artist.is_empty()
        && !norm_input_artist.is_empty()
        && (norm_track_artist.contains(&norm_input_artist)
            || norm_input_artist.contains(&norm_track_artist));
    if !title_ok && !artist_ok {
        return Err(MusixmatchError::Mismatch(
            "Track and artist both mismatched".to_string(),
        ));
    }
    Ok(())
}

fn version_markers(text: &str) -> i64 {
    // Rust `regex` has no look-around, so the word-boundary part of
    // Kotlin's `(?<![\p{L}\p{N}])(?:remix|live|…)(?![\p{L}\p{N}])`
    // is checked by hand: the char before/after the match must not
    // be a letter or digit.
    let re = regex::Regex::new(
        r"(?i)(?:remix|live|covers?|instrumental|acoustic|arrangement|tribute|karaoke)",
    )
    .unwrap_or_else(|_| unreachable!());
    let mut markers = 0;
    for m in re.find_iter(text) {
        let before_ok = text
            .get(..m.start())
            .and_then(|before| before.chars().next_back())
            .is_none_or(|c| !c.is_alphanumeric());
        let after_ok = text
            .get(m.end()..)
            .and_then(|after| after.chars().next())
            .is_none_or(|c| !c.is_alphanumeric());
        if !before_ok || !after_ok {
            continue;
        }
        markers |= match m.as_str().to_lowercase().as_str() {
            "remix" => 1,
            "live" => 2,
            "cover" | "covers" => 4,
            "instrumental" => 8,
            "acoustic" => 16,
            "arrangement" => 32,
            "tribute" => 64,
            _ => 128,
        };
    }
    markers
}

fn version_demerit(track: &Track, input_markers: i64) -> i64 {
    let qualifier_re =
        regex::Regex::new(r"\([^)]*\)|\[[^]]*\]| [-–] (.+)$").unwrap_or_else(|_| unreachable!());
    let mut markers = version_markers(&track.album_name) & 4;
    for qualifier in qualifier_re.find_iter(&track.track_name) {
        markers |= version_markers(qualifier.as_str());
    }
    if (markers ^ input_markers) != 0 {
        1
    } else {
        0
    }
}

// ------------------------------------------------------------- LyricsFormat

/// `FormattedRichSync` (`LyricsFormat.kt`).
#[derive(Debug, Clone, PartialEq)]
pub struct FormattedRichSync {
    pub content: String,
    pub quality: i64,
}

/// `RichSyncAnalysis` (`LyricsFormat.kt`).
#[derive(Debug, Clone, PartialEq)]
pub struct RichSyncAnalysis {
    pub non_empty_lines: usize,
    pub timed_lines: usize,
    pub timed_ratio: f64,
    pub word_sync: bool,
}

pub fn analyze_rich_sync(lines: &[RichSyncLine]) -> RichSyncAnalysis {
    let mut non_empty_lines = 0;
    let mut timed_lines = 0;
    for line in lines {
        let non_blank_words: Vec<&RichSyncWord> = line
            .words
            .iter()
            .filter(|word| !word.text.trim().is_empty())
            .collect();
        let has_content = !non_blank_words.is_empty()
            || line.text.as_deref().is_some_and(|t| !t.trim().is_empty());
        if !has_content {
            continue;
        }
        non_empty_lines += 1;
        if non_blank_words.len() >= 2 {
            let min_offset = non_blank_words
                .iter()
                .map(|word| word.offset)
                .fold(f64::INFINITY, f64::min);
            let max_offset = non_blank_words
                .iter()
                .map(|word| word.offset)
                .fold(f64::NEG_INFINITY, f64::max);
            if max_offset - min_offset > 0.05 {
                timed_lines += 1;
            }
        }
    }
    let timed_ratio = if non_empty_lines > 0 {
        timed_lines as f64 / non_empty_lines as f64
    } else {
        0.0
    };
    let word_sync = non_empty_lines > 0 && timed_ratio >= 0.5;
    RichSyncAnalysis {
        non_empty_lines,
        timed_lines,
        timed_ratio,
        word_sync,
    }
}

/// `LyricsFormat.tryTtml`: word-synced RichSync → TTML.
pub fn try_ttml(rich_sync: Option<&str>) -> Option<String> {
    let rich_sync = rich_sync.filter(|s| !s.trim().is_empty())?;
    let lines: Vec<RichSyncLine> = serde_json::from_str(rich_sync).ok()?;
    if lines.is_empty() {
        return None;
    }
    let analysis = analyze_rich_sync(&lines);
    if !analysis.word_sync {
        return None;
    }
    let ttml = convert_rich_sync_to_ttml(&lines);
    if ttml.trim().is_empty() {
        None
    } else {
        Some(ttml)
    }
}

fn lrc_timestamp_regex() -> regex::Regex {
    regex::Regex::new(r"\[\d{1,2}:\d{2}([.:]\d{1,3})?\]").unwrap_or_else(|_| unreachable!())
}

/// `LyricsFormat.tryLrc`: subtitle JSON → LRC, else raw LRC text.
pub fn try_lrc(subtitle_body: Option<&str>) -> Option<String> {
    let subtitle_body = subtitle_body.filter(|s| !s.trim().is_empty())?;
    if let Some(formatted) = format_subtitles_to_lrc(subtitle_body) {
        if !formatted.trim().is_empty() {
            return Some(formatted);
        }
    }
    if lrc_timestamp_regex().is_match(subtitle_body) {
        let trimmed = subtitle_body.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    None
}

/// `LyricsFormat.tryPlain`: strip the license footer.
pub fn try_plain(lyrics_body: Option<&str>) -> Option<String> {
    let lyrics_body = lyrics_body.filter(|s| !s.trim().is_empty())?;
    let cleaned = lyrics_body
        .lines()
        .filter(|line| {
            let lower = line.to_lowercase();
            !lower.contains("this lyrics is not for commercial use")
                && !lower.contains("these lyrics are not for commercial use")
        })
        .collect::<Vec<_>>()
        .join("\n");
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned.to_string())
    }
}

/// `LyricsFormat.formatRichSync`.
pub fn format_rich_sync(
    rich_sync: Option<&str>,
    subtitle_body: Option<&str>,
) -> Option<FormattedRichSync> {
    let rich_sync = rich_sync.filter(|s| !s.trim().is_empty())?;
    let lines: Vec<RichSyncLine> = serde_json::from_str(rich_sync).ok()?;
    if lines.is_empty() {
        return None;
    }
    let analysis = analyze_rich_sync(&lines);
    if analysis.word_sync {
        let ttml = convert_rich_sync_to_ttml(&lines);
        if ttml.trim().is_empty() {
            return None;
        }
        return Some(FormattedRichSync {
            content: ttml,
            quality: 2,
        });
    }
    if compare_with_lrc(&lines, subtitle_body) == LrcMatch::Equivalent {
        if let Some(official) = try_lrc(subtitle_body) {
            if !official.trim().is_empty() {
                return Some(FormattedRichSync {
                    content: official,
                    quality: 1,
                });
            }
        }
    }
    let synth = synthesize_lrc(&lines);
    if !synth.trim().is_empty() {
        return Some(FormattedRichSync {
            content: synth,
            quality: 1,
        });
    }
    if let Some(fallback) = try_lrc(subtitle_body) {
        if !fallback.trim().is_empty() {
            return Some(FormattedRichSync {
                content: fallback,
                quality: 1,
            });
        }
    }
    None
}

/// `LrcMatch` (`LyricsFormat.kt`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LrcMatch {
    Absent,
    Equivalent,
    Mismatch,
}

/// `ParsedLrcLine` (`LyricsFormat.kt`).
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedLrcLine {
    pub seconds: f64,
    pub text: String,
}

/// `LyricsFormat.parseLrc`: subtitle JSON or raw `[mm:ss.xx]` lines.
pub fn parse_lrc(subtitle_body: Option<&str>) -> Option<Vec<ParsedLrcLine>> {
    let subtitle_body = subtitle_body.filter(|s| !s.trim().is_empty())?;
    if let Ok(decoded) = serde_json::from_str::<Vec<SubtitleLine>>(subtitle_body) {
        if !decoded.is_empty() {
            let mut lines: Vec<ParsedLrcLine> = decoded
                .iter()
                .map(|line| ParsedLrcLine {
                    seconds: line.time.as_ref().map(|t| t.total).unwrap_or(0.0),
                    text: line.text.as_deref().unwrap_or("").trim().to_string(),
                })
                .collect();
            lines.sort_by(|a, b| {
                a.seconds
                    .partial_cmp(&b.seconds)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            return Some(lines);
        }
    }
    let token_re = regex::Regex::new(r"\[(\d{1,2}):(\d{2})(?:[.:](\d{1,3}))?\]")
        .unwrap_or_else(|_| unreachable!());
    let mut parsed: Vec<ParsedLrcLine> = Vec::new();
    for raw in subtitle_body.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let matches: Vec<regex::Captures> = token_re.captures_iter(line).collect();
        let first_start = matches.first().and_then(|m| m.get(0)).map(|m| m.start());
        if first_start != Some(0) {
            continue;
        }
        let last_end = matches
            .last()
            .and_then(|m| m.get(0))
            .map(|m| m.end())
            .unwrap_or(0);
        let text = line.get(last_end..).unwrap_or("").trim().to_string();
        for m in &matches {
            let minutes: i64 = m.get(1).and_then(|g| g.as_str().parse().ok()).unwrap_or(0);
            let seconds: i64 = m.get(2).and_then(|g| g.as_str().parse().ok()).unwrap_or(0);
            let frac = m.get(3).map(|g| g.as_str()).unwrap_or("");
            let millis: i64 = match frac.len() {
                0 => 0,
                1 => frac.parse::<i64>().unwrap_or(0) * 100,
                2 => frac.parse::<i64>().unwrap_or(0) * 10,
                _ => frac
                    .get(..3)
                    .and_then(|s| s.parse::<i64>().ok())
                    .unwrap_or(0),
            };
            let total = minutes as f64 * 60.0 + seconds as f64 + millis as f64 / 1000.0;
            parsed.push(ParsedLrcLine {
                seconds: total,
                text: text.clone(),
            });
        }
    }
    if parsed.is_empty() {
        None
    } else {
        parsed.sort_by(|a, b| {
            a.seconds
                .partial_cmp(&b.seconds)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        Some(parsed)
    }
}

fn normalize_line_text(text: &str) -> String {
    // NFKC fold is approximated by whitespace collapsing + trim
    // (full NFKC needs ICU; the comparison only needs stability).
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn extract_rich_sync_text(line: &RichSyncLine) -> String {
    if let Some(text) = line.text.as_deref().filter(|t| !t.trim().is_empty()) {
        return text.to_string();
    }
    line.words
        .iter()
        .filter(|word| !word.text.trim().is_empty())
        .map(|word| word.text.as_str())
        .collect()
}

/// `LyricsFormat.compareWithLrc`.
pub fn compare_with_lrc(lines: &[RichSyncLine], subtitle_body: Option<&str>) -> LrcMatch {
    let Some(lrc_lines) = parse_lrc(subtitle_body) else {
        return LrcMatch::Absent;
    };
    let filtered_lrc: Vec<ParsedLrcLine> = lrc_lines
        .iter()
        .filter_map(|line| {
            let norm = normalize_line_text(&line.text);
            if norm.is_empty() || norm == "♪" {
                None
            } else {
                Some(ParsedLrcLine {
                    seconds: line.seconds,
                    text: norm,
                })
            }
        })
        .collect();
    let filtered_rich: Vec<ParsedLrcLine> = lines
        .iter()
        .filter_map(|line| {
            let norm = normalize_line_text(&extract_rich_sync_text(line));
            if norm.is_empty() || norm == "♪" {
                None
            } else {
                Some(ParsedLrcLine {
                    seconds: line.start_time,
                    text: norm,
                })
            }
        })
        .collect();
    if filtered_rich.is_empty()
        || filtered_lrc.is_empty()
        || filtered_rich.len() != filtered_lrc.len()
    {
        return LrcMatch::Mismatch;
    }
    for (rich, lrc) in filtered_rich.iter().zip(filtered_lrc.iter()) {
        if rich.text != lrc.text {
            return LrcMatch::Mismatch;
        }
        if (rich.seconds - lrc.seconds).abs() > 0.05 {
            return LrcMatch::Mismatch;
        }
    }
    LrcMatch::Equivalent
}

fn format_lrc_timestamp(seconds: f64) -> String {
    let ms = (seconds * 1000.0) as i64;
    let ms = ms.max(0);
    format!(
        "[{:02}:{:02}.{:03}]",
        ms / 60_000,
        (ms % 60_000) / 1_000,
        ms % 1_000
    )
}

/// `LyricsFormat.synthesizeLrc`.
pub fn synthesize_lrc(lines: &[RichSyncLine]) -> String {
    lines
        .iter()
        .filter_map(|line| {
            let text = extract_rich_sync_text(line).trim().to_string();
            if text.is_empty() {
                None
            } else {
                Some(format!(
                    "{} {}",
                    format_lrc_timestamp(line.start_time),
                    text
                ))
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn format_subtitles_to_lrc(subtitles_json: &str) -> Option<String> {
    let lines: Vec<SubtitleLine> = serde_json::from_str(subtitles_json).ok()?;
    if lines.is_empty() {
        return None;
    }
    let text = lines
        .iter()
        .map(|line| {
            let timestamp =
                format_lrc_timestamp(line.time.as_ref().map(|t| t.total).unwrap_or(0.0));
            let text = line.text.as_deref().unwrap_or("").trim();
            let text = if text.is_empty() { "♪" } else { text };
            format!("{timestamp} {text}")
        })
        .collect::<Vec<_>>()
        .join("\n");
    if text.trim().is_empty() {
        None
    } else {
        Some(text)
    }
}

// ------------------------------------------------------------- MusixmatchTtml

/// `MusixmatchTtml.formatTtmlTime`: `%.3fs`.
pub fn format_ttml_time(seconds: f64) -> String {
    format!("{seconds:.3}s")
}

/// `MusixmatchTtml.escapeXml`.
pub fn escape_xml(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

/// `MusixmatchTtml.convertLine`.
pub fn convert_line(line: &RichSyncLine) -> Option<String> {
    let words = &line.words;
    let raw_text = line.text.as_deref().unwrap_or("");
    if words.is_empty() && raw_text.trim().is_empty() {
        return None;
    }
    let line_start = line.start_time;
    let line_end = line.end_time;
    if line_end <= line_start || line_end - line_start < 0.002 {
        return None;
    }
    #[derive(Clone)]
    enum Token {
        Word { text: String, start: f64, end: f64 },
        Gap { text: String },
    }
    let mut tokens: Vec<Token> = Vec::new();
    let mut word_indices: Vec<usize> = Vec::new();
    for item in words {
        if item.text.trim().is_empty() {
            tokens.push(Token::Gap {
                text: item.text.clone(),
            });
        } else {
            let clamped_start = (line_start + item.offset).clamp(line_start, line_end - 0.001);
            tokens.push(Token::Word {
                text: item.text.clone(),
                start: clamped_start,
                end: 0.0,
            });
            word_indices.push(tokens.len() - 1);
        }
    }
    if word_indices.is_empty() {
        let escaped = escape_xml(raw_text);
        return Some(format!(
            "<p begin=\"{}\" end=\"{}\">{}</p>",
            format_ttml_time(line_start),
            format_ttml_time(line_end),
            escaped
        ));
    }
    let mut sorted: Vec<usize> = word_indices.clone();
    sorted.sort_by(|a, b| {
        let start_of = |index: &usize| match tokens.get(*index) {
            Some(Token::Word { start, .. }) => *start,
            _ => 0.0,
        };
        start_of(a)
            .partial_cmp(&start_of(b))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    for (i, idx) in sorted.iter().enumerate() {
        let next_start = if i + 1 < sorted.len() {
            match sorted.get(i + 1).and_then(|next| tokens.get(*next)) {
                Some(Token::Word { start, .. }) => *start,
                _ => line_end,
            }
        } else {
            line_end
        };
        if let Some(Token::Word { start, end, .. }) = tokens.get_mut(*idx) {
            *end = next_start.max(*start + 0.001);
        }
    }
    let mut inner = String::new();
    for token in &tokens {
        match token {
            Token::Word { text, start, end } => {
                inner.push_str(&format!(
                    "<span begin=\"{}\" end=\"{}\">{}</span>",
                    format_ttml_time(*start),
                    format_ttml_time(*end),
                    escape_xml(text)
                ));
            }
            Token::Gap { text } => {
                inner.push_str(&escape_xml(text));
            }
        }
    }
    Some(format!(
        "<p begin=\"{}\" end=\"{}\">{}</p>",
        format_ttml_time(line_start),
        format_ttml_time(line_end),
        inner
    ))
}

/// `MusixmatchTtml.convertRichSyncToTtml`.
pub fn convert_rich_sync_to_ttml(lines: &[RichSyncLine]) -> String {
    let p_tags: Vec<String> = lines.iter().filter_map(convert_line).collect();
    if p_tags.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    out.push_str("<tt xmlns=\"http://www.w3.org/ns/ttml\" xmlns:ttm=\"http://www.w3.org/ns/ttml#metadata\">\n");
    out.push_str("  <body>\n");
    out.push_str("    <div>\n");
    for p in &p_tags {
        out.push_str("      ");
        out.push_str(p);
        out.push('\n');
    }
    out.push_str("    </div>\n");
    out.push_str("  </body>\n");
    out.push_str("</tt>");
    out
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

    fn rich_sync_json() -> &'static str {
        r#"[{"ts":1.0,"te":3.0,"l":[{"c":"Hello","o":0.0},{"c":" ","o":0.5},{"c":"world","o":0.6}],"x":"Hello world"},
            {"ts":3.5,"te":5.0,"l":[{"c":"Second","o":0.0},{"c":" line","o":0.5}],"x":"Second line"}]"#
    }

    #[test]
    fn ttml_conversion_and_format() {
        let lines: Vec<RichSyncLine> = serde_json::from_str(rich_sync_json()).unwrap();
        let analysis = analyze_rich_sync(&lines);
        assert!(analysis.word_sync);
        let ttml = convert_rich_sync_to_ttml(&lines);
        assert!(ttml.contains("<tt xmlns=\"http://www.w3.org/ns/ttml\""));
        assert!(ttml.contains("<span begin=\"1.000s\" end=\"1.600s\">Hello</span>"));
        assert!(ttml.contains("<span begin=\"1.600s\" end=\"3.000s\">world</span>"));
        let formatted = format_rich_sync(Some(rich_sync_json()), None).unwrap();
        assert_eq!(formatted.quality, 2);
        assert_eq!(formatted.content, ttml);
    }

    #[test]
    fn lrc_parsing_and_plain_cleaning() {
        let lrc = "[00:01.00]Hello\n[00:03.50]World";
        let parsed = parse_lrc(Some(lrc)).unwrap();
        assert_eq!(parsed.len(), 2);
        assert!((parsed[0].seconds - 1.0).abs() < 0.001);
        assert_eq!(parsed[0].text, "Hello");
        let plain = "Line one\nThis lyrics is not for commercial use\nLine two";
        assert_eq!(
            try_plain(Some(plain)).as_deref(),
            Some("Line one\nLine two")
        );
        let subtitle_json =
            r#"[{"text":"Hello","time":{"total":1.0}},{"text":"World","time":{"total":3.5}}]"#;
        assert_eq!(
            try_lrc(Some(subtitle_json)).as_deref(),
            Some("[00:01.000] Hello\n[00:03.500] World")
        );
    }

    #[test]
    fn search_candidate_selection() {
        let body = SearchBody {
            track_list: vec![
                SearchTrackItem {
                    track: Some(Track {
                        track_id: 1,
                        common_track_id: 1,
                        track_name: "Bohemian Rhapsody".to_string(),
                        artist_name: "Queen".to_string(),
                        album_name: String::new(),
                        track_rating: 90,
                        track_length: 354,
                        has_richsync: 1,
                        has_subtitles: 1,
                        has_lyrics: 1,
                        has_lyrics_crowd: 0,
                        instrumental: 0,
                    }),
                },
                SearchTrackItem {
                    track: Some(Track {
                        track_id: 2,
                        common_track_id: 2,
                        track_name: "Bohemian Rhapsody (Live)".to_string(),
                        artist_name: "Queen".to_string(),
                        album_name: String::new(),
                        track_rating: 95,
                        track_length: 354,
                        has_richsync: 0,
                        has_subtitles: 1,
                        has_lyrics: 1,
                        has_lyrics_crowd: 0,
                        instrumental: 0,
                    }),
                },
            ],
        };
        let candidates = select_search_candidates(&body, "Bohemian Rhapsody", 355, 4);
        assert_eq!(candidates.len(), 2);
        assert_eq!(candidates[0].track.track_id, 1);
        assert_eq!(candidates[0].demerit, 0);
        assert_eq!(candidates[1].demerit, 1);
    }

    #[test]
    fn validate_match_rules() {
        let track = Track {
            track_id: 1,
            common_track_id: 1,
            track_name: "Bohemian Rhapsody".to_string(),
            artist_name: "Queen".to_string(),
            album_name: String::new(),
            track_rating: 90,
            track_length: 354,
            has_richsync: 1,
            has_subtitles: 1,
            has_lyrics: 1,
            has_lyrics_crowd: 0,
            instrumental: 0,
        };
        assert!(validate_match(Some(&track), "Bohemian Rhapsody", "Queen", 355).is_ok());
        assert!(validate_match(Some(&track), "Bohemian Rhapsody", "Queen", 400).is_err());
        assert!(validate_match(Some(&track), "Other", "Someone", 355).is_err());
        assert!(validate_match(None, "Bohemian Rhapsody", "Queen", 355).is_err());
    }
}
