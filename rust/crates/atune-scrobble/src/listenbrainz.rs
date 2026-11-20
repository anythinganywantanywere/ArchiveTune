//! ListenBrainz client — port of
//! `app/.../ui/screens/settings/ListenBrainzManager.kt` (216 lines).
//!
//! One endpoint, two calls, both `POST
//! https://api.listenbrainz.org/1/submit-listens` with
//! `Authorization: Token <token>`:
//!
//! * `submitPlayingNow` → `{"listen_type":"playing_now", …}` with
//!   `additional_info: {duration_ms, position_ms, submission_client}`.
//! * `submitFinished` → `{"listen_type":"single", …}` with
//!   `listened_at` = end/1000 and `additional_info: {duration_ms,
//!   start_ms, end_ms, submission_client}`; a start before
//!   `MIN_LISTEN_TIMESTAMP` (2002-10-01) is replaced by "now".
//!
//! The token is per-call runtime config (DataStore
//! `listenbrainz_token`); it is never hardcoded. Kotlin's
//! `extractArtistName` reflection hack exists only because the
//! Android `Song.artists` model hides the name behind getters —
//! this port takes plain artist-name strings instead. Kotlin builds
//! the JSON by string concatenation with a hand-rolled escaper;
//! this port builds the same payload with `serde_json`, which
//! escapes identically on the wire. Kotlin also computes a
//! `listenedAt` in `submitPlayingNow` that is never sent; it is not
//! ported. The MusicService gating (enabled flag, non-blank token,
//! history not paused, not a podcast) stays in the Kotlin shell.

use std::time::Duration;

use atune_core::{AtuneError, Result};
use serde_json::{json, Value};

pub const SUBMIT_LISTENS_URL: &str = "https://api.listenbrainz.org/1/submit-listens";
/// The client name reported to ListenBrainz in `additional_info`.
/// This is the app's own identity, so it carries the M10 rebrand name
/// (ADR 0001) rather than the upstream app name.
pub const SUBMISSION_CLIENT: &str = "anythinganywantanywere";
/// Kotlin's `MIN_LISTEN_TS` — listens before this are nonsense.
pub const MIN_LISTEN_TIMESTAMP_SECS: i64 = 1_033_430_400;

/// One track to submit, as Kotlin's `Song` contributes it:
/// artist names (joined with `" & "`), title, optional album
/// title, duration in seconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListenBrainzTrack {
    pub artists: Vec<String>,
    pub title: String,
    pub album: Option<String>,
    pub duration_secs: i64,
}

impl ListenBrainzTrack {
    /// Kotlin joins `Song.artists` with `" & "`; a blank album is
    /// sent as no `release_name` at all.
    fn track_metadata(&self, extra: &[(&str, i64)]) -> Value {
        let mut metadata = serde_json::Map::new();
        metadata.insert(
            "artist_name".to_string(),
            Value::String(self.artists.join(" & ")),
        );
        metadata.insert("track_name".to_string(), Value::String(self.title.clone()));
        if let Some(album) = self.album.as_deref() {
            if !album.trim().is_empty() {
                metadata.insert("release_name".to_string(), Value::String(album.to_string()));
            }
        }
        let mut additional = serde_json::Map::new();
        additional.insert(
            "duration_ms".to_string(),
            Value::from(self.duration_secs * 1000),
        );
        for (key, value) in extra {
            additional.insert((*key).to_string(), Value::from(*value));
        }
        additional.insert(
            "submission_client".to_string(),
            Value::String(SUBMISSION_CLIENT.to_string()),
        );
        metadata.insert("additional_info".to_string(), Value::Object(additional));
        Value::Object(metadata)
    }
}

/// `submitPlayingNow` request body (pure — no I/O).
pub fn playing_now_payload(track: &ListenBrainzTrack, position_ms: i64) -> Value {
    json!({
        "listen_type": "playing_now",
        "payload": [{
            "track_metadata": track.track_metadata(&[("position_ms", position_ms)]),
        }],
    })
}

/// `submitFinished` request body (pure — no I/O). `now_secs` is the
/// current epoch seconds, used only when the start predates
/// `MIN_LISTEN_TIMESTAMP_SECS`.
pub fn single_payload(
    track: &ListenBrainzTrack,
    start_ms: i64,
    end_ms: i64,
    now_secs: i64,
) -> Value {
    let mut listened_at = start_ms / 1000;
    if listened_at < MIN_LISTEN_TIMESTAMP_SECS {
        listened_at = now_secs;
    }
    json!({
        "listen_type": "single",
        "payload": [{
            "listened_at": listened_at,
            "track_metadata": track.track_metadata(&[
                ("start_ms", start_ms),
                ("end_ms", end_ms),
            ]),
        }],
    })
}

pub struct ListenBrainzClient {
    client: reqwest::Client,
}

impl ListenBrainzClient {
    /// Timeouts mirror Kotlin's OkHttp client: connect 10 s, read
    /// 15 s (reqwest's total timeout covers the read).
    ///
    /// # Errors
    /// Returns `AtuneError::Network` if the HTTP client cannot be
    /// built.
    pub fn new() -> Result<Self> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_millis(15_000))
            .connect_timeout(Duration::from_millis(10_000))
            .build()
            .map_err(|e| AtuneError::Network(e.to_string()))?;
        Ok(Self { client })
    }

    async fn post(&self, token: &str, body: &Value) -> Result<bool> {
        if token.trim().is_empty() {
            return Ok(false);
        }
        let response = self
            .client
            .post(SUBMIT_LISTENS_URL)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header(reqwest::header::AUTHORIZATION, format!("Token {token}"))
            .json(body)
            .send()
            .await
            .map_err(|e| AtuneError::Network(e.to_string()))?;
        Ok(response.status().is_success())
    }

    /// `ListenBrainzManager.submitPlayingNow`. Returns `Ok(false)`
    /// on a blank token or a non-2xx response, like Kotlin.
    ///
    /// # Errors
    /// Returns `AtuneError::Network` on transport failure.
    pub async fn submit_playing_now(
        &self,
        token: &str,
        track: &ListenBrainzTrack,
        position_ms: i64,
    ) -> Result<bool> {
        self.post(token, &playing_now_payload(track, position_ms))
            .await
    }

    /// `ListenBrainzManager.submitFinished`. Returns `Ok(false)` on
    /// a blank token or a non-2xx response, like Kotlin.
    ///
    /// # Errors
    /// Returns `AtuneError::Network` on transport failure.
    pub async fn submit_finished(
        &self,
        token: &str,
        track: &ListenBrainzTrack,
        start_ms: i64,
        end_ms: i64,
    ) -> Result<bool> {
        let now_secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
            .unwrap_or(0);
        self.post(token, &single_payload(track, start_ms, end_ms, now_secs))
            .await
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

    fn track() -> ListenBrainzTrack {
        ListenBrainzTrack {
            artists: vec!["Queen".to_string()],
            title: "Bohemian Rhapsody".to_string(),
            album: Some("A Night at the Opera".to_string()),
            duration_secs: 355,
        }
    }

    #[test]
    fn playing_now_payload_shape() {
        let payload = playing_now_payload(&track(), 12_345);
        let expected = json!({
            "listen_type": "playing_now",
            "payload": [{
                "track_metadata": {
                    "artist_name": "Queen",
                    "track_name": "Bohemian Rhapsody",
                    "release_name": "A Night at the Opera",
                    "additional_info": {
                        "duration_ms": 355_000,
                        "position_ms": 12_345,
                        "submission_client": "anythinganywantanywere",
                    },
                },
            }],
        });
        assert_eq!(payload, expected);
    }

    #[test]
    fn artists_joined_with_ampersand_and_blank_album_omitted() {
        let multi = ListenBrainzTrack {
            artists: vec!["A".to_string(), "B".to_string()],
            title: "Duet".to_string(),
            album: Some("   ".to_string()),
            duration_secs: 200,
        };
        let payload = playing_now_payload(&multi, 0);
        let metadata = &payload["payload"][0]["track_metadata"];
        assert_eq!(metadata["artist_name"], "A & B");
        assert!(metadata.get("release_name").is_none());
    }

    #[test]
    fn single_payload_timestamps_and_clamp() {
        // start 2020-01-01, end 2020-01-01 + 355 s.
        let payload = single_payload(
            &track(),
            1_577_836_800_000,
            1_577_837_155_000,
            1_700_000_000,
        );
        let listen = &payload["payload"][0];
        assert_eq!(payload["listen_type"], "single");
        assert_eq!(listen["listened_at"], 1_577_836_800);
        assert_eq!(
            listen["track_metadata"]["additional_info"]["start_ms"],
            1_577_836_800_000_i64
        );
        assert_eq!(
            listen["track_metadata"]["additional_info"]["end_ms"],
            1_577_837_155_000_i64
        );
        // A start before 2002-10-01 is replaced by "now".
        let clamped = single_payload(&track(), 1_000_000, 1_001_000, 1_700_000_000);
        assert_eq!(clamped["payload"][0]["listened_at"], 1_700_000_000);
    }

    #[tokio::test]
    async fn blank_token_is_not_submitted() {
        let client = ListenBrainzClient::new().unwrap();
        assert!(!client.submit_playing_now("", &track(), 0).await.unwrap());
        assert!(!client
            .submit_finished("   ", &track(), 0, 1_000)
            .await
            .unwrap());
    }
}
