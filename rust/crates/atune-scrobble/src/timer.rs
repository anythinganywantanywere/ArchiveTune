//! Scrobble timing + metadata normalization — port of
//! `app/.../utils/ScrobbleManager.kt` (timer + `normalizeScrobbleMetadata`).
//!
//! The timer is a pure state machine over wall-clock milliseconds (the
//! Kotlin version uses coroutine `delay` + a `Job`); the caller drives it
//! with `tick(now_ms)` and fires the scrobble when `is_due(now_ms)`.

use std::sync::OnceLock;

use crate::client::{
    DEFAULT_SCROBBLE_DELAY_PERCENT, DEFAULT_SCROBBLE_DELAY_SECONDS,
    DEFAULT_SCROBBLE_MIN_SONG_DURATION,
};

/// When a song becomes scrobbleable: `min(duration * percent, delay cap)`,
/// in milliseconds. Songs at or below `min_song_duration` never scrobble.
pub fn scrobble_delay_ms(
    duration_secs: i64,
    min_song_duration: i64,
    delay_percent: f32,
    delay_seconds: i64,
) -> Option<i64> {
    if duration_secs <= min_song_duration {
        return None;
    }
    // Kotlin: `resolvedDuration * 1000L * scrobbleDelayPercent` — Long *
    // Float is Float, then `.toLong()` truncates.
    let threshold = (duration_secs * 1000) as f32 * delay_percent;
    Some((threshold as i64).min(delay_seconds * 1000))
}

pub fn default_scrobble_delay_ms(duration_secs: i64) -> Option<i64> {
    scrobble_delay_ms(
        duration_secs,
        DEFAULT_SCROBBLE_MIN_SONG_DURATION,
        DEFAULT_SCROBBLE_DELAY_PERCENT,
        DEFAULT_SCROBBLE_DELAY_SECONDS,
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScrobbleTimer {
    /// Milliseconds still to wait before the scrobble fires.
    pub remaining_ms: i64,
    /// `Some(started_at_ms)` while the timer is running.
    pub started_at_ms: Option<i64>,
    pub active: bool,
}

impl ScrobbleTimer {
    pub fn new() -> Self {
        Self {
            remaining_ms: 0,
            started_at_ms: None,
            active: false,
        }
    }

    /// `startScrobbleTimer`: returns `true` when the scrobble is due
    /// immediately (remaining ≤ 0).
    pub fn start(&mut self, duration_secs: i64, now_ms: i64) -> bool {
        self.stop();
        let Some(remaining) = default_scrobble_delay_ms(duration_secs) else {
            return false;
        };
        self.remaining_ms = remaining;
        if self.remaining_ms <= 0 {
            return true;
        }
        self.started_at_ms = Some(now_ms);
        self.active = true;
        false
    }

    /// `pauseScrobbleTimer`: bank the elapsed time into `remaining_ms`.
    pub fn pause(&mut self, now_ms: i64) {
        if let Some(started) = self.started_at_ms.take() {
            self.remaining_ms = (self.remaining_ms - (now_ms - started)).max(0);
        }
        self.active = false;
    }

    /// `resumeScrobbleTimer`.
    pub fn resume(&mut self, now_ms: i64) {
        if self.remaining_ms <= 0 {
            return;
        }
        self.started_at_ms = Some(now_ms);
        self.active = true;
    }

    pub fn stop(&mut self) {
        self.remaining_ms = 0;
        self.started_at_ms = None;
        self.active = false;
    }

    pub fn is_due(&self, now_ms: i64) -> bool {
        self.active
            && self
                .started_at_ms
                .is_some_and(|started| now_ms - started >= self.remaining_ms)
    }
}

impl Default for ScrobbleTimer {
    fn default() -> Self {
        Self::new()
    }
}

// Static patterns, covered by the tests below.
#[allow(clippy::expect_used)]
fn feat_brackets_regex() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"(?i)\s*[\(\[]\s*(?:feat\.?|ft\.?|featuring|with)\s+([^\)\]]+)[\)\]]")
            .expect("static FEAT_BRACKETS_REGEX is valid")
    })
}

#[allow(clippy::expect_used)]
fn feat_suffix_regex() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"(?i)\s*(?:-\s*)?(?:feat\.?|ft\.?|featuring)\s+(.+)$")
            .expect("static FEAT_SUFFIX_REGEX is valid")
    })
}

#[allow(clippy::expect_used)]
fn artist_split_regex() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"(?i)\s*(?:,|&|/|\band\b)\s*")
            .expect("static ARTIST_SPLIT_REGEX is valid")
    })
}

fn split_artists(raw: &str) -> Vec<String> {
    artist_split_regex()
        .split(raw)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// `normalizeScrobbleMetadata`: pull `feat.` artists out of the title
/// (brackets first, else trailing suffix) and append them to the artist
/// list, de-duplicated case-insensitively. Returns `(clean_title, artist)`.
pub fn normalize_scrobble_metadata(title: &str, artists: &[String]) -> (String, String) {
    let mut clean_title = title.to_string();
    let mut featured: Vec<String> = Vec::new();
    if let Some(m) = feat_brackets_regex().find(title) {
        let raw = feat_brackets_regex()
            .captures(title)
            .and_then(|c| c.get(1))
            .map_or("", |g| g.as_str());
        featured = split_artists(raw);
        clean_title = format!("{}{}", &title[..m.start()], &title[m.end()..])
            .trim()
            .to_string();
    } else if let Some(m) = feat_suffix_regex().find(title) {
        let raw = feat_suffix_regex()
            .captures(title)
            .and_then(|c| c.get(1))
            .map_or("", |g| g.as_str());
        featured = split_artists(raw);
        clean_title = format!("{}{}", &title[..m.start()], &title[m.end()..])
            .trim()
            .to_string();
    }
    if clean_title.trim().is_empty() {
        clean_title = title.to_string();
    }
    let mut merged: Vec<String> = artists
        .iter()
        .map(|a| a.trim().to_string())
        .filter(|a| !a.is_empty())
        .collect();
    for feat in featured {
        if !merged.iter().any(|a| a.eq_ignore_ascii_case(&feat)) {
            merged.push(feat);
        }
    }
    let final_artist = if merged.is_empty() {
        artists.join(", ")
    } else {
        merged.join(", ")
    };
    (clean_title, final_artist)
}
