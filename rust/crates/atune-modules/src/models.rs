//! `ModuleTrack` / `ModuleStream` (`ModuleModels.kt`): the normalized
//! search-result track and resolved stream a provider returns.
//!
//! A track keeps the provider's raw fields in `extra` so `stream()`
//! can read `headers`, `mimeType`, `bitrate`, `sampleRate`,
//! `audioQuality`, `formatId`, `format`, `provider`, and `sourceId`
//! from the same object `search()` normalized.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// A normalized search-result track.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleTrack {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub artists: Vec<String>,
    #[serde(default)]
    pub album: Option<String>,
    /// Duration in seconds.
    #[serde(default)]
    pub duration_seconds: Option<f64>,
    #[serde(default)]
    pub explicit: Option<bool>,
    #[serde(default)]
    pub isrc: Option<String>,
    /// The provider's raw fields (kept for `stream()`).
    #[serde(default, flatten)]
    pub extra: HashMap<String, serde_json::Value>,
}

/// A resolved stream.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleStream {
    pub url: String,
    #[serde(default)]
    pub headers: HashMap<String, String>,
    #[serde(default)]
    pub mime_type: String,
    #[serde(default)]
    pub codecs: String,
    #[serde(default)]
    pub bitrate: i64,
    #[serde(default)]
    pub sample_rate: Option<i64>,
    #[serde(default)]
    pub content_length: i64,
    pub expires_at_ms: i64,
    #[serde(default)]
    pub variant: String,
    #[serde(default)]
    pub upstream_provider: String,
    #[serde(default)]
    pub upstream_id: String,
    #[serde(default)]
    pub inline_manifest: Option<String>,
    #[serde(default)]
    pub allowed_domains: Vec<String>,
}
