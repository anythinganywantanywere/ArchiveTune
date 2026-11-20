//! `player` endpoint response model — port of
//! `PlayerResponse.kt` (`core/.../innertube/models/response/`).
//!
//! Only parsing is ported. Stream *resolution* (choosing a format,
//! deciphering `signatureCipher`/`cipher`, the `n` parameter,
//! poToken) is the NewPipeExtractor path and waits for the Q3
//! decision. What this module proves today:
//!
//! - an anonymous WEB_REMIX `player` POST returns `UNPLAYABLE` with
//!   no `streamingData` and no `audioConfig` (fixture
//!   `fixtures/innertube/player-fJ9rUzIMcZQ.raw.json`, HTTP 200) —
//!   the same for WEB, and ANDROID/IOS are rejected with HTTP 400;
//!   playable streams need the poToken/signature machinery;
//! - `videoDetails` still parses (title, length, author);
//! - when YouTube *does* return `playerConfig.audioConfig`, the
//!   loudness fields parse exactly as Kotlin reads them, and feed
//!   `atune-audio::normalization_factor` (see `docs/PARITY.md` M7).

use atune_core::{AtuneError, Result};
use serde::Deserialize;

/// A JSON number that may arrive as a string (`"359"`, `"12345"`).
/// YouTube sends `lengthSeconds` and `contentLength` as strings.
fn de_string_or_i64<'de, D>(deserializer: D) -> std::result::Result<Option<i64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum StringOrInt {
        Int(i64),
        Str(String),
    }
    let value = Option::<StringOrInt>::deserialize(deserializer)?;
    Ok(match value {
        None => None,
        Some(StringOrInt::Int(n)) => Some(n),
        Some(StringOrInt::Str(s)) => s.parse().ok(),
    })
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawPlayerResponse {
    pub playability_status: Option<RawPlayabilityStatus>,
    pub player_config: Option<RawPlayerConfig>,
    pub streaming_data: Option<RawStreamingData>,
    pub video_details: Option<RawVideoDetails>,
    pub playback_tracking: Option<RawPlaybackTracking>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawPlayabilityStatus {
    pub status: Option<String>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawPlayerConfig {
    pub audio_config: Option<RawAudioConfig>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawAudioConfig {
    pub loudness_db: Option<f64>,
    pub perceptual_loudness_db: Option<f64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawStreamingData {
    pub formats: Option<Vec<RawFormat>>,
    pub adaptive_formats: Vec<RawFormat>,
    pub expires_in_seconds: Option<i64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawFormat {
    pub itag: i64,
    pub url: Option<String>,
    pub mime_type: Option<String>,
    pub bitrate: Option<i64>,
    pub width: Option<i64>,
    pub height: Option<i64>,
    #[serde(deserialize_with = "de_string_or_i64")]
    pub content_length: Option<i64>,
    pub quality: Option<String>,
    pub fps: Option<i64>,
    pub quality_label: Option<String>,
    pub average_bitrate: Option<i64>,
    pub audio_quality: Option<String>,
    #[serde(deserialize_with = "de_string_or_i64")]
    pub approx_duration_ms: Option<i64>,
    pub audio_sample_rate: Option<i64>,
    pub audio_channels: Option<i64>,
    pub loudness_db: Option<f64>,
    pub signature_cipher: Option<String>,
    pub cipher: Option<String>,
}

impl RawFormat {
    /// Kotlin `Format.isAudio`: `width == null`.
    pub fn is_audio(&self) -> bool {
        self.width.is_none()
    }

    /// Needs the NewPipe signature decipher before `url` is usable.
    pub fn needs_decipher(&self) -> bool {
        self.url.is_none() && (self.signature_cipher.is_some() || self.cipher.is_some())
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawVideoDetails {
    pub video_id: Option<String>,
    pub title: Option<String>,
    pub author: Option<String>,
    pub channel_id: Option<String>,
    #[serde(deserialize_with = "de_string_or_i64")]
    pub length_seconds: Option<i64>,
    pub music_video_type: Option<String>,
    pub view_count: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawPlaybackTracking {
    pub videostats_playback_url: Option<RawTrackingUrl>,
    pub videostats_watchtime_url: Option<RawTrackingUrl>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawTrackingUrl {
    pub base_url: Option<String>,
}

/// Parsed player response, reduced to what the Rust core consumes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlayerSummary {
    pub playability: Option<String>,
    pub reason: Option<String>,
    pub video_id: Option<String>,
    pub title: Option<String>,
    pub author: Option<String>,
    pub length_seconds: Option<i64>,
    pub loudness_db: Option<f64>,
    pub perceptual_loudness_db: Option<f64>,
    pub audio_formats: Vec<FormatSummary>,
    pub video_formats: Vec<FormatSummary>,
    pub playback_tracking_url: Option<String>,
}

impl PlayerSummary {
    /// `playabilityStatus.status == "OK"`.
    pub fn playable(&self) -> bool {
        self.playability.as_deref() == Some("OK")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FormatSummary {
    pub itag: i64,
    pub mime_type: Option<String>,
    pub bitrate: Option<i64>,
    pub audio_quality: Option<String>,
    pub has_url: bool,
    pub needs_decipher: bool,
    pub loudness_db: Option<f64>,
}

impl From<&RawFormat> for FormatSummary {
    fn from(f: &RawFormat) -> Self {
        Self {
            itag: f.itag,
            mime_type: f.mime_type.clone(),
            bitrate: f.bitrate,
            audio_quality: f.audio_quality.clone(),
            has_url: f.url.is_some(),
            needs_decipher: f.needs_decipher(),
            loudness_db: f.loudness_db,
        }
    }
}

/// Parse a `youtubei/v1/player` response body.
///
/// # Errors
///
/// Returns `AtuneError::Parse` when the body is not valid JSON or not
/// a player response.
pub fn parse_player_response(json: &str) -> Result<PlayerSummary> {
    let raw: RawPlayerResponse = serde_json::from_str(json).map_err(|e| AtuneError::Parse {
        context: "player-response",
        message: e.to_string(),
    })?;
    let mut audio_formats = Vec::new();
    let mut video_formats = Vec::new();
    if let Some(streaming) = &raw.streaming_data {
        let mut all: Vec<&RawFormat> = Vec::new();
        if let Some(formats) = &streaming.formats {
            all.extend(formats.iter());
        }
        all.extend(streaming.adaptive_formats.iter());
        for format in all {
            if format.is_audio() {
                audio_formats.push(FormatSummary::from(format));
            } else {
                video_formats.push(FormatSummary::from(format));
            }
        }
    }
    Ok(PlayerSummary {
        playability: raw
            .playability_status
            .as_ref()
            .and_then(|s| s.status.clone()),
        reason: raw
            .playability_status
            .as_ref()
            .and_then(|s| s.reason.clone()),
        video_id: raw.video_details.as_ref().and_then(|d| d.video_id.clone()),
        title: raw.video_details.as_ref().and_then(|d| d.title.clone()),
        author: raw.video_details.as_ref().and_then(|d| d.author.clone()),
        length_seconds: raw.video_details.as_ref().and_then(|d| d.length_seconds),
        loudness_db: raw
            .player_config
            .as_ref()
            .and_then(|c| c.audio_config.as_ref())
            .and_then(|a| a.loudness_db),
        perceptual_loudness_db: raw
            .player_config
            .as_ref()
            .and_then(|c| c.audio_config.as_ref())
            .and_then(|a| a.perceptual_loudness_db),
        audio_formats,
        video_formats,
        playback_tracking_url: raw
            .playback_tracking
            .as_ref()
            .and_then(|t| t.videostats_playback_url.as_ref())
            .and_then(|u| u.base_url.clone()),
    })
}
