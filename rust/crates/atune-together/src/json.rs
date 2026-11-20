// SPDX-License-Identifier: GPL-3.0-only
//! Wire encoding — the `TogetherJson` configuration
//! (`TogetherJson.kt`): `ignoreUnknownKeys = true`,
//! `explicitNulls = false`, `encodeDefaults = true`,
//! `classDiscriminator = "type"`.
//!
//! The serde attributes on the message/model types implement this
//! (see `messages.rs`); these helpers are the single encode/decode
//! entry points so a future config change has one place to land.

use crate::error::{Result, TogetherError};
use crate::messages::TogetherMessage;

/// Encode a message exactly as Kotlin would send it.
///
/// # Errors
///
/// Returns [`TogetherError::Json`] when serialization fails (cannot
/// happen for the protocol types, which are all serializable).
pub fn encode_message(message: &TogetherMessage) -> Result<String> {
    Ok(serde_json::to_string(message)?)
}

/// Decode a message, ignoring unknown keys like Kotlin
/// (`ignoreUnknownKeys = true`).
///
/// # Errors
///
/// Returns [`TogetherError::Json`] when the text is not a known
/// `TogetherMessage` (bad JSON, unknown `type`, missing required
/// field).
pub fn decode_message(text: &str) -> Result<TogetherMessage> {
    serde_json::from_str(text).map_err(|err| TogetherError::Json(err.to_string()))
}
