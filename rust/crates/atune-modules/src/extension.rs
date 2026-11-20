//! Port of `ModuleExtensionReader` (`modules/ModuleExtensionReader.kt`).
//!
//! Reads an extension package (a zip with `index.js`, or an `.arch`
//! package whose runtime is `"extension"`): validates the extension
//! manifest, its permissions and signed-session config, its icon, and
//! its settings, then wraps the script in the
//! `__moduleCreateExtension` call the QuickJS host evaluates.
//!
//! Error diagnostics follow Kotlin's `EXT_*` codes. Two codes are
//! best-effort (the Kotlin source's exact code was not recoverable
//! from the reading, the failure class matches): `EXT_SCRIPT_EMPTY`
//! for a blank script and `EXT_SIGNED_SESSION` for a malformed
//! signed-session config.

use crate::error::{ModuleError, ModuleFailure, ModuleLoadStage, ModuleResult};
use crate::json::{
    equivalent_json_value, get_string, json_value, opt_string, parse_manifest_object, quote,
    utf8_strict,
};
use crate::manifest::{ModuleManifest, KNOWN_CAPABILITIES};
use crate::reader::normalize_settings;
use std::collections::HashMap;
use std::sync::OnceLock;

/// Runtime features an extension may declare.
pub const EXTENSION_RUNTIME_FEATURES: [&str; 4] = [
    "signedSession@3",
    "sessionGrant@1",
    "downloadSegments@1",
    "preparedContext@1",
];

const MAX_MANIFEST_BYTES: usize = 128 * 1024;
const MAX_SCRIPT_BYTES: usize = 3 * 1024 * 1024;
const MAX_SOURCE_BYTES: usize = 4 * 1024 * 1024;
const MAX_ICON_BASE64_CHARS: usize = 349_528;

/// The validated extension: its metadata (embedded in the source) and
/// the wrapped source the QuickJS runtime evaluates.
#[derive(Debug, Clone)]
pub struct ExtensionPackage {
    pub metadata: serde_json::Value,
    pub source: String,
}

fn invalid(code: &str) -> ModuleError {
    ModuleError::full(
        ModuleFailure::InvalidDocument,
        ModuleLoadStage::Manifest,
        code,
    )
}

fn unsupported(code: &str) -> ModuleError {
    ModuleError::full(ModuleFailure::Unsupported, ModuleLoadStage::Provider, code)
}

fn domain_regex() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"^(?:\*\.)?[A-Za-z0-9](?:[A-Za-z0-9.-]*[A-Za-z0-9])?$")
            .unwrap_or_else(|_| unreachable!())
    })
}

fn id_regex() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"^[a-z0-9][a-z0-9._-]{0,127}$").unwrap_or_else(|_| unreachable!())
    })
}

fn namespace_regex() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$").unwrap_or_else(|_| unreachable!())
    })
}

fn header_prefix_regex() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"^[A-Za-z0-9-]+$").unwrap_or_else(|_| unreachable!()))
}

/// `isManifest`: name and version are strings, and the object has
/// permissions or a `type` entry ending in `_provider`.
#[must_use]
pub fn is_manifest(value: &serde_json::Value) -> bool {
    if !value.get("name").is_some_and(|v| v.is_string())
        || !value.get("version").is_some_and(|v| v.is_string())
    {
        return false;
    }
    if value.get("permissions").is_some() {
        return true;
    }
    string_list(value.get("type"))
        .iter()
        .any(|entry| entry.ends_with("_provider"))
}

/// `stringList`: a string or an array of strings (Kotlin
/// `ModuleModels.stringList`).
fn string_list(value: Option<&serde_json::Value>) -> Vec<String> {
    match value {
        Some(serde_json::Value::String(s)) => vec![s.clone()],
        Some(serde_json::Value::Array(items)) => items
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect(),
        _ => Vec::new(),
    }
}

/// Read and validate an extension package.
///
/// `files` maps entry names to bytes (from the package ZIP).
/// `supplied` is a caller-supplied manifest JSON (catalog installs);
/// `arch` marks an `.arch` package with runtime `"extension"`.
/// `app_version` is the host app's version for the compatibility check.
///
/// # Errors
/// `INVALID_DOCUMENT` (`EXT_MANIFEST`, `EXT_SETTINGS`, `EXT_ENTRY`,
/// `EXT_SCRIPT_EMPTY`, …) or `UNSUPPORTED` (`EXT_PLAYBACK_PROVIDER`,
/// `EXT_RUNTIME_FEATURE_*`, `EXT_SETTING_TYPE`, …) on any violation.
pub fn read(
    files: &HashMap<String, Vec<u8>>,
    supplied: Option<&str>,
    arch: bool,
    app_version: &str,
) -> ModuleResult<ExtensionPackage> {
    if !arch && files.contains_key("provider.js") {
        return Err(unsupported("EXT_ENTRY"));
    }
    let mut metadata = match supplied {
        Some(text) => {
            if text.len() > MAX_MANIFEST_BYTES {
                return Err(invalid("EXT_MANIFEST"));
            }
            let parsed =
                parse_manifest_object(text.as_bytes()).map_err(|_| invalid("EXT_MANIFEST"))?;
            if parsed.get("iconBase64").is_some() {
                return Err(invalid("EXT_MANIFEST"));
            }
            parsed
        }
        None => {
            let bytes = files
                .get("manifest.json")
                .ok_or_else(|| invalid("EXT_MANIFEST"))?;
            if bytes.len() > MAX_MANIFEST_BYTES {
                return Err(invalid("EXT_MANIFEST"));
            }
            parse_manifest_object(bytes).map_err(|_| invalid("EXT_MANIFEST"))?
        }
    };
    let name = get_string(&metadata, "name").map_err(|_| invalid("EXT_MANIFEST"))?;
    let _version = get_string(&metadata, "version").map_err(|_| invalid("EXT_MANIFEST"))?;
    if !arch {
        let types = string_list(metadata.get("type"));
        if !types.iter().any(|entry| entry == "download_provider") {
            return Err(unsupported("EXT_PLAYBACK_PROVIDER"));
        }
    }
    let id = if arch {
        get_string(&metadata, "id").map_err(|_| invalid("EXT_MANIFEST"))?
    } else {
        format!("extension.{name}")
    };
    if !id_regex().is_match(&id) {
        return Err(invalid("EXT_MANIFEST"));
    }
    let required_features = string_list(metadata.get("requiredRuntimeFeatures"));
    if required_features.len() > 32 {
        return Err(unsupported("EXT_RUNTIME_FEATURES"));
    }
    for feature in &required_features {
        if !EXTENSION_RUNTIME_FEATURES.contains(&feature.as_str()) {
            let sanitized: String = feature
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                .collect();
            return Err(unsupported(&format!("EXT_RUNTIME_FEATURE_{sanitized}")));
        }
    }
    let permissions = metadata
        .get("permissions")
        .filter(|v| v.is_object())
        .cloned()
        .ok_or_else(|| invalid("EXT_MANIFEST"))?;
    validate_permissions(&permissions)?;
    if let Some(signed) = metadata.get("signedSession") {
        validate_signed_session(signed, &permissions)?;
    }
    validate_icon(files, &mut metadata)?;
    // Settings: copied to extensionSettings, then normalized (array →
    // object, qualityOptions → synthesized `quality` field).
    if let Some(settings) = metadata.get("settings").cloned() {
        crate::json::set_field(&mut metadata, "extensionSettings", settings);
    }
    normalize_settings(&mut metadata)?;
    validate_settings(&metadata)?;
    if arch {
        let declared = metadata
            .get("capabilities")
            .and_then(|v| v.as_array())
            .map(|items| {
                items
                    .iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect::<Vec<String>>()
            })
            .unwrap_or_default();
        let mut distinct = declared.clone();
        distinct.sort_unstable();
        distinct.dedup();
        if distinct.len() != declared.len()
            || !declared
                .iter()
                .all(|cap| KNOWN_CAPABILITIES.contains(&cap.as_str()))
            || !declared.iter().any(|cap| cap == "searchTracks")
            || !declared.iter().any(|cap| cap == "getTrackStreamUrl")
        {
            return Err(unsupported("EXT_CAPABILITIES"));
        }
        crate::json::set_field(
            &mut metadata,
            "declaredCapabilities",
            serde_json::Value::Array(
                declared
                    .into_iter()
                    .map(serde_json::Value::String)
                    .collect(),
            ),
        );
    }
    crate::json::set_field(&mut metadata, "id", serde_json::Value::String(id));
    crate::json::set_field(
        &mut metadata,
        "capabilities",
        serde_json::json!(["searchTracks", "getTrackStreamUrl"]),
    );
    if !arch {
        let min_app = opt_string(&metadata, "minAppVersion");
        crate::json::set_field(
            &mut metadata,
            "extensionMinAppVersion",
            serde_json::Value::String(min_app),
        );
        crate::json::set_field(
            &mut metadata,
            "minAppVersion",
            serde_json::Value::String(String::new()),
        );
    }
    crate::json::set_field(
        &mut metadata,
        "extensionRuntimeFeatures",
        serde_json::Value::Array(
            required_features
                .into_iter()
                .map(serde_json::Value::String)
                .collect(),
        ),
    );
    crate::json::set_field(
        &mut metadata,
        "requiredRuntimeFeatures",
        serde_json::Value::Array(Vec::new()),
    );
    parse_metadata(&metadata)?;
    if arch {
        require_compatible(&metadata, app_version)?;
    }
    let script_name = if arch { "provider.js" } else { "index.js" };
    let script_bytes = files
        .get(script_name)
        .ok_or_else(|| invalid("EXT_SCRIPT_EMPTY"))?;
    if script_bytes.len() > MAX_SCRIPT_BYTES {
        return Err(invalid("EXT_SCRIPT_EMPTY"));
    }
    let mut script = utf8_strict(script_bytes).map_err(|_| invalid("EXT_SCRIPT_EMPTY"))?;
    if script.starts_with('\u{feff}') {
        script.remove(0);
    }
    if script.trim().is_empty() {
        return Err(invalid("EXT_SCRIPT_EMPTY"));
    }
    let source = format!(
        "return __moduleCreateExtension(JSON.parse({}), function(environment) {{ (function(http,storage,utils,session,file,fetch,matching,log,gobackend,ffmpeg,registerExtension) {{ {script} }}).call(globalThis, environment.http, environment.storage, environment.utils, environment.session, environment.file, environment.fetch, environment.matching, environment.log, environment.gobackend, environment.ffmpeg, environment.registerExtension); }});",
        quote(&metadata.to_string())
    );
    if source.len() > MAX_SOURCE_BYTES {
        return Err(unsupported("EXT_SIZE"));
    }
    Ok(ExtensionPackage { metadata, source })
}

fn validate_permissions(permissions: &serde_json::Value) -> ModuleResult<()> {
    if let Some(network) = permissions.get("network") {
        let Some(items) = network.as_array() else {
            return Err(invalid("EXT_MANIFEST"));
        };
        if items.len() > 128 {
            return Err(invalid("EXT_MANIFEST"));
        }
        for item in items {
            let Some(domain) = item.as_str() else {
                return Err(invalid("EXT_MANIFEST"));
            };
            if domain.len() > 253 || !domain_regex().is_match(domain) {
                return Err(invalid("EXT_MANIFEST"));
            }
        }
    }
    for key in ["storage", "file"] {
        if let Some(value) = permissions.get(key) {
            if !value.is_boolean() {
                return Err(invalid("EXT_MANIFEST"));
            }
        }
    }
    Ok(())
}

fn validate_signed_session(
    signed: &serde_json::Value,
    permissions: &serde_json::Value,
) -> ModuleResult<()> {
    let invalid_session = || invalid("EXT_SIGNED_SESSION");
    if !signed.is_object() {
        return Err(invalid_session());
    }
    let base_url = get_string(signed, "baseUrl").map_err(|_| invalid_session())?;
    let parsed = url::Url::parse(&base_url).map_err(|_| invalid_session())?;
    if parsed.scheme() != "https" || parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(invalid_session());
    }
    // The base host must pass the network permissions.
    let domains: Vec<String> = permissions
        .get("network")
        .and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|v| v.as_str().map(str::to_lowercase))
                .collect()
        })
        .unwrap_or_default();
    crate::http::ModuleNetworkPermissions::new(domains)
        .require_allowed(&base_url)
        .map_err(|_| invalid_session())?;
    if let Some(namespace) = signed.get("namespace").and_then(|v| v.as_str()) {
        if !namespace.is_empty() && !namespace_regex().is_match(namespace) {
            return Err(invalid_session());
        }
    }
    if let Some(window) = signed.get("timeWindowSeconds") {
        let value = window.as_f64().ok_or_else(invalid_session)?;
        if value.fract() != 0.0 || !(1.0..=86400.0).contains(&value) {
            return Err(invalid_session());
        }
    }
    let base = format!("{}/", base_url.trim_end_matches('/'));
    if let Some(endpoints) = signed.get("endpoints").and_then(|v| v.as_object()) {
        for (key, value) in endpoints {
            let Some(text) = value.as_str() else {
                return Err(invalid_session());
            };
            if text.len() > 2048 {
                return Err(invalid_session());
            }
            if text.is_empty() && key != "refresh" {
                return Err(invalid_session());
            }
            if !text.is_empty() {
                let resolved =
                    crate::http::ModuleHttpClient::resolve_url(text.trim_start_matches('/'), &base)
                        .map_err(|_| invalid_session())?;
                let target = url::Url::parse(&resolved).map_err(|_| invalid_session())?;
                if target.scheme() != "https"
                    || target.host_str() != parsed.host_str()
                    || target.port_or_known_default() != parsed.port_or_known_default()
                {
                    return Err(invalid_session());
                }
            }
        }
    }
    // schemeLabel is required; appVersion/platform/schemeLabel/
    // headerPrefix must be printable ASCII, 1..256 chars.
    let scheme_label = get_string(signed, "schemeLabel").map_err(|_| invalid_session())?;
    if !is_printable_ascii(&scheme_label, 1, 256) {
        return Err(invalid_session());
    }
    for key in ["appVersion", "platform", "headerPrefix"] {
        if let Some(text) = signed.get(key).and_then(|v| v.as_str()) {
            if !is_printable_ascii(text, 1, 256) {
                return Err(invalid_session());
            }
        }
    }
    if let Some(prefix) = signed.get("headerPrefix").and_then(|v| v.as_str()) {
        if !header_prefix_regex().is_match(prefix) {
            return Err(invalid_session());
        }
    }
    Ok(())
}

fn is_printable_ascii(text: &str, min: usize, max: usize) -> bool {
    text.len() >= min && text.len() <= max && text.bytes().all(|b| (0x20..=0x7e).contains(&b))
}

/// Icon: `metadata.icon` must be one of the packaged names; the file
/// must exist; PNG passes through, JPEG is re-encoded to PNG; the
/// result is stored as `iconBase64` after the `moduleIcon` checks.
fn validate_icon(
    files: &HashMap<String, Vec<u8>>,
    metadata: &mut serde_json::Value,
) -> ModuleResult<()> {
    let Some(icon_name) = metadata
        .get("icon")
        .and_then(|v| v.as_str())
        .map(str::to_string)
    else {
        return Ok(());
    };
    if !matches!(icon_name.as_str(), "icon.png" | "icon.jpg" | "icon.jpeg") {
        return Err(invalid("EXT_MANIFEST"));
    }
    let bytes = files
        .get(&icon_name)
        .ok_or_else(|| invalid("EXT_MANIFEST"))?;
    let image = image::load_from_memory(bytes).map_err(|_| invalid("EXT_MANIFEST"))?;
    if image.width() == 0 || image.height() == 0 || image.width() > 1024 || image.height() > 1024 {
        return Err(invalid("EXT_MANIFEST"));
    }
    let png_bytes = if bytes.starts_with(&[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]) {
        bytes.clone()
    } else {
        let mut cursor = std::io::Cursor::new(Vec::new());
        image
            .write_to(&mut cursor, image::ImageFormat::Png)
            .map_err(|_| invalid("EXT_MANIFEST"))?;
        cursor.into_inner()
    };
    if png_bytes.len() < 24 || png_bytes.len() > 256 * 1024 {
        return Err(invalid("EXT_MANIFEST"));
    }
    let encoded = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &png_bytes);
    if encoded.len() > MAX_ICON_BASE64_CHARS {
        return Err(invalid("EXT_MANIFEST"));
    }
    metadata["iconBase64"] = serde_json::Value::String(encoded);
    Ok(())
}

/// Settings checks with the extension diagnostics: unknown types →
/// `EXT_SETTING_TYPE`, everything else → `EXT_SETTINGS`. Scalar
/// options are normalized to objects first (Kotlin's parse does the
/// same) so the manifest parse below can deserialize them.
fn validate_settings(metadata: &serde_json::Value) -> ModuleResult<()> {
    let Some(settings) = metadata.get("settings").and_then(|v| v.as_object()) else {
        return Ok(());
    };
    for (key, field) in settings {
        if key.trim().is_empty() {
            return Err(invalid("EXT_SETTINGS"));
        }
        let Some(object) = field.as_object() else {
            return Err(invalid("EXT_SETTINGS"));
        };
        if let Some(required) = object.get("required") {
            if !required.is_boolean() {
                return Err(invalid("EXT_SETTINGS"));
            }
        }
        if let Some(secret) = object.get("secret") {
            if !secret.is_boolean() {
                return Err(invalid("EXT_SETTINGS"));
            }
        }
        for bound in ["min", "max"] {
            if let Some(value) = object.get(bound) {
                if !value.as_f64().is_some_and(f64::is_finite) {
                    return Err(invalid("EXT_SETTINGS"));
                }
            }
        }
        let raw_type = opt_string(field, "type");
        match raw_type.as_str() {
            "button" => {
                // Button fields are removed by normalize_settings;
                // a required one was already rejected there.
                return Err(invalid("EXT_SETTINGS"));
            }
            "text" | "string" | "url" | "password" | "number" | "integer" | "boolean"
            | "switch" | "toggle" | "checkbox" | "select" | "selector" | "dropdown" => {}
            _ => return Err(unsupported("EXT_SETTING_TYPE")),
        }
        let default = object
            .get("defaultValue")
            .or_else(|| object.get("value"))
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        if !accepts_value(field, &default) {
            return Err(invalid("EXT_SETTINGS"));
        }
        if let (Some(min), Some(max)) = (object.get("min"), object.get("max")) {
            if min.as_f64().unwrap_or(f64::MIN) > max.as_f64().unwrap_or(f64::MAX) {
                return Err(invalid("EXT_SETTINGS"));
            }
        }
        if matches!(raw_type.as_str(), "select" | "selector" | "dropdown") {
            let Some(options) = object.get("options").and_then(|v| v.as_array()) else {
                return Err(invalid("EXT_SETTINGS"));
            };
            if options.is_empty() {
                return Err(invalid("EXT_SETTINGS"));
            }
            for option in options {
                let Some(option) = option.as_object() else {
                    return Err(invalid("EXT_SETTINGS"));
                };
                if let Some(label) = option.get("label").and_then(|v| v.as_str()) {
                    if label.chars().count() > 256 {
                        return Err(invalid("EXT_SETTINGS"));
                    }
                }
                if let Some(description) = option.get("description").and_then(|v| v.as_str()) {
                    if description.chars().count() > 2048 {
                        return Err(invalid("EXT_SETTINGS"));
                    }
                }
                if let Some(kind) = option.get("kind").and_then(|v| v.as_str()) {
                    if kind.chars().count() > 64 {
                        return Err(invalid("EXT_SETTINGS"));
                    }
                }
            }
        }
    }
    Ok(())
}

/// `ModuleSetting.acceptsValue` (`ModuleModels.kt`).
pub(crate) fn accepts_value(field: &serde_json::Value, value: &serde_json::Value) -> bool {
    let required = field
        .get("required")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    if value.is_null() {
        return !required;
    }
    if required && value.as_str().is_some_and(str::is_empty) {
        return false;
    }
    let raw_type = opt_string(field, "type");
    let canonical = match raw_type.as_str() {
        "text" | "string" | "url" => "text",
        "password" => "password",
        "number" | "integer" => "number",
        "boolean" | "switch" | "toggle" | "checkbox" => "boolean",
        "select" | "selector" | "dropdown" => "select",
        _ => return !required,
    };
    match canonical {
        "text" | "password" => value.is_string(),
        "boolean" => value.is_boolean(),
        "number" => {
            let Some(number) = value.as_f64() else {
                return false;
            };
            if !number.is_finite() {
                return false;
            }
            if raw_type == "integer" && number.fract() != 0.0 {
                return false;
            }
            if let Some(min) = field.get("min").and_then(|v| v.as_f64()) {
                if number < min {
                    return false;
                }
            }
            if let Some(max) = field.get("max").and_then(|v| v.as_f64()) {
                if number > max {
                    return false;
                }
            }
            true
        }
        "select" => {
            let Some(options) = field.get("options").and_then(|v| v.as_array()) else {
                return false;
            };
            options.iter().any(|option| {
                option.get("value").is_some_and(|option_value| {
                    equivalent_json_value(&json_value(option_value), &json_value(value))
                })
            })
        }
        _ => !required,
    }
}

/// Run the shared manifest validation over the metadata by wrapping
/// it in a synthetic manifest.json root.
pub(crate) fn parse_metadata(metadata: &serde_json::Value) -> ModuleResult<()> {
    let root = serde_json::json!({
        "format": "archivetune.module",
        "formatVersion": 1,
        "apiVersion": 1,
        "entry": "provider.js",
        "module": metadata,
    });
    ModuleManifest::parse(&root.to_string()).map_err(|_| invalid("EXT_MANIFEST"))?;
    Ok(())
}

/// `requireCompatible(appVersion)`: minAppVersion, when present, must
/// not exceed the host app version (component-wise).
pub(crate) fn require_compatible(
    metadata: &serde_json::Value,
    app_version: &str,
) -> ModuleResult<()> {
    let min = opt_string(metadata, "minAppVersion");
    if min.is_empty() {
        return Ok(());
    }
    let parse = |version: &str| -> Option<[u64; 3]> {
        let leading: String = version
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        let parts: Vec<&str> = leading.split('.').collect();
        if parts.len() != 3 {
            return None;
        }
        let mut out = [0u64; 3];
        for (index, part) in parts.iter().enumerate() {
            // `parts.len() == 3` was checked above, so every slot exists.
            let slot = out.get_mut(index)?;
            *slot = part.parse().ok()?;
        }
        Some(out)
    };
    let Some(app) = parse(app_version) else {
        return Err(unsupported("ARCH_APP_VERSION"));
    };
    let Some(minimum) = parse(&min) else {
        return Err(unsupported("ARCH_APP_VERSION"));
    };
    if minimum > app {
        return Err(unsupported("ARCH_APP_VERSION"));
    }
    Ok(())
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

    fn files_with(manifest: serde_json::Value, script: &str) -> HashMap<String, Vec<u8>> {
        let mut files = HashMap::new();
        files.insert(
            "manifest.json".into(),
            serde_json::to_vec(&manifest).unwrap(),
        );
        files.insert("index.js".into(), script.as_bytes().to_vec());
        files
    }

    fn base_manifest() -> serde_json::Value {
        serde_json::json!({
            // The name must derive a valid id: `extension.<name>`
            // has to match [a-z0-9][a-z0-9._-]{0,127}.
            "name": "demo-extension",
            "version": "1.0.0",
            "type": ["download_provider"],
            "permissions": {"network": ["example.com"], "storage": true},
            "settings": {
                "quality": {"type": "select", "options": [{"label": "High", "value": "high"}]},
            },
        })
    }

    #[test]
    fn non_arch_extension_reads() {
        let files = files_with(
            base_manifest(),
            "registerExtension({ searchTracks: async () => [], download: async () => {} });",
        );
        let package = read(&files, None, false, "16.0.0").unwrap();
        assert_eq!(package.metadata["id"], "extension.demo-extension");
        assert_eq!(package.metadata["minAppVersion"], "");
        assert!(package.source.contains("__moduleCreateExtension"));
        assert!(package.source.contains("searchTracks"));
    }

    #[test]
    fn non_arch_requires_download_provider_type() {
        let mut manifest = base_manifest();
        manifest["type"] = serde_json::json!(["other_provider"]);
        let files = files_with(manifest, "x");
        let error = read(&files, None, false, "16.0.0").unwrap_err();
        assert_eq!(error.failure, ModuleFailure::Unsupported);
        assert_eq!(error.diagnostic.as_deref(), Some("EXT_PLAYBACK_PROVIDER"));
    }

    #[test]
    fn provider_js_forbidden_in_non_arch() {
        let mut files = files_with(base_manifest(), "x");
        files.insert("provider.js".into(), b"y".to_vec());
        let error = read(&files, None, false, "16.0.0").unwrap_err();
        assert_eq!(error.diagnostic.as_deref(), Some("EXT_ENTRY"));
    }

    #[test]
    fn bad_runtime_feature_is_named() {
        let mut manifest = base_manifest();
        manifest["requiredRuntimeFeatures"] = serde_json::json!(["bogus@9"]);
        let files = files_with(manifest, "x");
        let error = read(&files, None, false, "16.0.0").unwrap_err();
        assert_eq!(
            error.diagnostic.as_deref(),
            Some("EXT_RUNTIME_FEATURE_bogus_9")
        );
    }

    #[test]
    fn unknown_setting_type_is_ext_setting_type() {
        let mut manifest = base_manifest();
        manifest["settings"] = serde_json::json!({"weird": {"type": "slider"}});
        let files = files_with(manifest, "x");
        let error = read(&files, None, false, "16.0.0").unwrap_err();
        assert_eq!(error.failure, ModuleFailure::Unsupported);
        assert_eq!(error.diagnostic.as_deref(), Some("EXT_SETTING_TYPE"));
    }

    #[test]
    fn arch_extension_reads_and_checks_compat() {
        let mut manifest = base_manifest();
        manifest["id"] = serde_json::json!("demo.ext");
        manifest["capabilities"] = serde_json::json!(["searchTracks", "getTrackStreamUrl"]);
        manifest["minAppVersion"] = serde_json::json!("99.0.0");
        let mut files = files_with(manifest, "module.exports = {};");
        files.remove("index.js");
        files.insert("provider.js".into(), b"module.exports = {};".to_vec());
        let error = read(&files, None, true, "16.0.0").unwrap_err();
        assert_eq!(error.diagnostic.as_deref(), Some("ARCH_APP_VERSION"));
        let mut manifest = base_manifest();
        manifest["id"] = serde_json::json!("demo.ext");
        manifest["capabilities"] = serde_json::json!(["searchTracks", "getTrackStreamUrl"]);
        manifest["minAppVersion"] = serde_json::json!("15.0.0");
        let mut files = files_with(manifest, "module.exports = {};");
        files.remove("index.js");
        files.insert("provider.js".into(), b"module.exports = {};".to_vec());
        let package = read(&files, None, true, "16.0.0").unwrap();
        assert_eq!(
            package.metadata["declaredCapabilities"],
            serde_json::json!(["searchTracks", "getTrackStreamUrl"])
        );
    }

    #[test]
    fn is_manifest_detection() {
        assert!(is_manifest(&base_manifest()));
        assert!(!is_manifest(&serde_json::json!({"name": "x"})));
        assert!(is_manifest(
            &serde_json::json!({"name": "x", "version": "1", "type": "foo_provider"})
        ));
    }
}
