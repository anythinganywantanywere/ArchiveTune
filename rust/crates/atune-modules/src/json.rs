//! `org.json` semantics over `serde_json::Value`.
//!
//! The Kotlin modules code uses `JSONObject`/`JSONArray` everywhere, with
//! lenient accessors (`optString` coerces numbers to strings, missing keys
//! yield defaults) and strict ones (`getString` throws). This module
//! reproduces those exact semantics so the ported logic reads the same way
//! as the Kotlin originals. Deviations from `org.json` are noted inline.

use crate::error::{ModuleError, ModuleFailure, ModuleResult};

/// `JSONObject.text(key)` in `ModuleRuntime.kt`: a string or number renders
/// as its text, anything else (missing, null, object, array, bool) is `""`.
#[must_use]
pub fn text(value: &serde_json::Value, key: &str) -> String {
    match value.get(key) {
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(serde_json::Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// `JSONObject.optString(key)` / `optString(key, default)`: string values
/// pass through; numbers coerce; everything else yields the default.
#[must_use]
pub fn opt_string(value: &serde_json::Value, key: &str) -> String {
    opt_string_or(value, key, "")
}

/// `JSONObject.optString(key, fallback)`.
#[must_use]
pub fn opt_string_or(value: &serde_json::Value, key: &str, fallback: &str) -> String {
    match value.get(key) {
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(serde_json::Value::Number(n)) => n.to_string(),
        _ => fallback.to_string(),
    }
}

/// Set a field on a JSON object value. `serde_json::Value`'s
/// `IndexMut` panics on a non-object, so this is a no-op there
/// instead; every call site here passes an object.
pub fn set_field(value: &mut serde_json::Value, key: &str, field: serde_json::Value) {
    if let serde_json::Value::Object(map) = value {
        map.insert(key.to_string(), field);
    }
}

/// `JSONObject.getString(key)`: required string; `org.json` throws
/// `JSONException` for a missing key or a non-string value.
///
/// # Errors
/// `INVALID_DOCUMENT` when the key is missing or the value is not a
/// string.
pub fn get_string(value: &serde_json::Value, key: &str) -> ModuleResult<String> {
    match value.get(key) {
        Some(serde_json::Value::String(s)) => Ok(s.clone()),
        _ => Err(ModuleError::new(ModuleFailure::InvalidDocument)),
    }
}

/// `JSONObject.optLong(key, default)`: integer values pass through; a
/// floating value truncates toward zero like `Number.longValue()`; a
/// numeric string parses; anything else yields the default.
#[must_use]
pub fn opt_long(value: &serde_json::Value, key: &str, default: i64) -> i64 {
    match value.get(key) {
        Some(serde_json::Value::Number(n)) => {
            if let Some(i) = n.as_i64() {
                i
            } else if let Some(u) = n.as_u64() {
                i64::try_from(u).unwrap_or(i64::MAX)
            } else {
                n.as_f64().map_or(default, |f| {
                    if f.is_finite() {
                        f.trunc().clamp(i64::MIN as f64, i64::MAX as f64) as i64
                    } else {
                        default
                    }
                })
            }
        }
        Some(serde_json::Value::String(s)) => s.trim().parse::<i64>().unwrap_or(default),
        _ => default,
    }
}

/// `JSONObject.optInt(key, default)`.
#[must_use]
pub fn opt_int(value: &serde_json::Value, key: &str, default: i64) -> i64 {
    opt_long(value, key, default)
}

/// `JSONObject.optDouble(key, default)`: numbers pass through; numeric
/// strings parse; anything else yields the default. Non-finite values are
/// kept here (callers filter them, as Kotlin does with `isFinite()`).
#[must_use]
pub fn opt_double(value: &serde_json::Value, key: &str, default: f64) -> f64 {
    match value.get(key) {
        Some(serde_json::Value::Number(n)) => n.as_f64().unwrap_or(default),
        Some(serde_json::Value::String(s)) => s.trim().parse::<f64>().unwrap_or(default),
        _ => default,
    }
}

/// `JSONObject.optBoolean(key, default)`.
#[must_use]
pub fn opt_bool(value: &serde_json::Value, key: &str, default: bool) -> bool {
    match value.get(key) {
        Some(serde_json::Value::Bool(b)) => *b,
        Some(serde_json::Value::String(s)) => s.eq_ignore_ascii_case("true"),
        _ => default,
    }
}

/// `JSONObject.optJSONObject(key)`: object values only.
#[must_use]
pub fn opt_object<'v>(value: &'v serde_json::Value, key: &str) -> Option<&'v serde_json::Value> {
    value.get(key).filter(|v| v.is_object())
}

/// `JSONObject.optJSONArray(key)`: array values only.
#[must_use]
pub fn opt_array<'v>(
    value: &'v serde_json::Value,
    key: &str,
) -> Option<&'v Vec<serde_json::Value>> {
    value.get(key).and_then(|v| v.as_array())
}

/// `JSONArray?.strings()` in `ModuleModels.kt`: non-blank strings only.
#[must_use]
pub fn strings(value: Option<&serde_json::Value>) -> Vec<String> {
    match value {
        Some(serde_json::Value::Array(items)) => items
            .iter()
            .filter_map(|item| match item {
                serde_json::Value::String(s) if !s.trim().is_empty() => Some(s.clone()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// `jsonValue(value)` in `ModuleModels.kt`: `null` → `"null"`, strings are
/// JSON-quoted, everything else renders as compact JSON.
#[must_use]
pub fn json_value(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Null => "null".to_string(),
        serde_json::Value::String(s) => quote(s),
        other => serde_json::to_string(other).unwrap_or_else(|_| "null".to_string()),
    }
}

/// `JSONObject.quote(value)`: a JSON string literal, with escaping.
#[must_use]
pub fn quote(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_string())
}

/// `parseJsonValue(value)` in `ModuleModels.kt`: parses exactly one JSON
/// value (the `[$value]` trick); trailing content after the value is an
/// error. `org.json` is stricter than `serde_json` about some literals
/// (e.g. it rejects `NaN`); `serde_json` rejects those too.
///
/// # Errors
/// `INVALID_DOCUMENT` when the input is not exactly one JSON value.
pub fn parse_json_value(input: &str) -> ModuleResult<serde_json::Value> {
    let wrapped = format!("[{input}]");
    let parsed: serde_json::Value = serde_json::from_str(&wrapped)
        .map_err(|_| ModuleError::new(ModuleFailure::InvalidDocument))?;
    match parsed.as_array() {
        Some(items) if items.len() == 1 => items
            .first()
            .cloned()
            .ok_or_else(|| ModuleError::new(ModuleFailure::InvalidDocument)),
        _ => Err(ModuleError::new(ModuleFailure::InvalidDocument)),
    }
}

/// `equivalentJsonValue(first, second)` in `ModuleModels.kt`: deep equality
/// with numeric coercion (1 == 1.0), objects compared key-by-key ignoring
/// order, arrays compared in order.
#[must_use]
pub fn equivalent_json_value(first: &str, second: &str) -> bool {
    let left = parse_json_value(first);
    let right = parse_json_value(second);
    match (left, right) {
        (Ok(l), Ok(r)) => json_equal(&l, &r),
        _ => false,
    }
}

fn json_equal(left: &serde_json::Value, right: &serde_json::Value) -> bool {
    match (left, right) {
        (serde_json::Value::Number(a), serde_json::Value::Number(b)) => a.as_f64() == b.as_f64(),
        (serde_json::Value::Object(a), serde_json::Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(k, v)| b.get(k).is_some_and(|other| json_equal(v, other)))
        }
        (serde_json::Value::Array(a), serde_json::Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| json_equal(x, y))
        }
        _ => left == right,
    }
}

/// `ModulePackageReader.manifest(bytes)`: strict JSON parse of a manifest
/// document. The text must be a single JSON object, at most 32 levels
/// deep; anything else is `INVALID_DOCUMENT`.
///
/// # Errors
/// `INVALID_DOCUMENT` when the bytes are not UTF-8, not a JSON
/// object, or deeper than 32 levels.
pub fn parse_manifest_object(bytes: &[u8]) -> ModuleResult<serde_json::Value> {
    let text = utf8_strict(bytes)?;
    let value: serde_json::Value = serde_json::from_str(&text)
        .map_err(|_| ModuleError::new(ModuleFailure::InvalidDocument))?;
    if !value.is_object() || json_depth(&value) > 32 {
        return Err(ModuleError::new(ModuleFailure::InvalidDocument));
    }
    Ok(value)
}

fn json_depth(value: &serde_json::Value) -> usize {
    match value {
        serde_json::Value::Object(map) => 1 + map.values().map(json_depth).max().unwrap_or(0),
        serde_json::Value::Array(items) => 1 + items.iter().map(json_depth).max().unwrap_or(0),
        _ => 0,
    }
}

/// `InputStream.readModuleBytes(maximum)` (`ModuleInput.kt`): read a
/// stream fully, failing with `INVALID_DOCUMENT` once the cap is exceeded.
///
/// # Errors
/// `INVALID_DOCUMENT` when the stream errors or exceeds the cap.
pub fn read_capped(reader: &mut impl std::io::Read, maximum: usize) -> ModuleResult<Vec<u8>> {
    let mut out = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        let size = reader
            .read(&mut buffer)
            .map_err(|_| ModuleError::new(ModuleFailure::InvalidDocument))?;
        if size == 0 {
            break;
        }
        if out.len() + size > maximum {
            return Err(ModuleError::new(ModuleFailure::InvalidDocument));
        }
        out.extend_from_slice(buffer.get(..size).unwrap_or(&[]));
    }
    Ok(out)
}

/// Strict UTF-8 decoding (`ModulePackageReader.utf8`): malformed input is
/// `INVALID_DOCUMENT`, not lossy replacement.
///
/// # Errors
/// `INVALID_DOCUMENT` when the bytes are not valid UTF-8.
pub fn utf8_strict(bytes: &[u8]) -> ModuleResult<String> {
    std::str::from_utf8(bytes)
        .map(str::to_string)
        .map_err(|_| ModuleError::new(ModuleFailure::InvalidDocument))
}

/// SHA-256 hex digest (used by `ModuleRuntimeStorage.hash` and the
/// decoder's key derivation).
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    let digest = sha2::Sha256::digest(bytes);
    digest.iter().fold(String::with_capacity(64), |mut out, b| {
        out.push_str(&format!("{b:02x}"));
        out
    })
}

/// SHA-256 raw digest.
#[must_use]
pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    use sha2::Digest as _;
    let digest = sha2::Sha256::digest(bytes);
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}
