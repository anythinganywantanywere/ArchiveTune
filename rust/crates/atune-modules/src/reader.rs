//! Port of `ModulePackageReader` (`modules/ModulePackageReader.kt`)
//! plus `ModuleInput.readModuleBytes` (`ModuleInput.kt`).
//!
//! Reads a `.arch` package (ZIP) into the wrapped provider source the
//! QuickJS runtime evaluates: entry-size limits, manifest validation,
//! script/icon checksums, and the plain-provider source wrapper. An
//! `index.js` package, or an `.arch` package whose runtime is
//! `"extension"`, is delegated to the extension reader.
//!
//! Error diagnostics follow Kotlin's `ARCH_*` codes. `ARCH_UTF8`,
//! `ARCH_MANIFEST_DEPTH`, `ARCH_ICON`, and `ARCH_CAPABILITIES` are
//! best-effort (the Kotlin source's exact code for those checks was
//! not recoverable from the reading; the failure class matches).

use crate::error::{ModuleError, ModuleFailure, ModuleLoadStage, ModuleResult};
use crate::extension::require_compatible;
use crate::json::{equivalent_json_value, get_string, json_value, opt_string, quote, utf8_strict};
use crate::manifest::{ModuleManifest, KNOWN_CAPABILITIES};
use atune_core::zip::ZipArchive;
use std::collections::HashMap;

const MAX_PACKAGE_BYTES: usize = 4 * 1024 * 1024;
const MAX_MANIFEST_BYTES: usize = 128 * 1024;
const MAX_SCRIPT_BYTES: usize = 3 * 1024 * 1024;
const MAX_ICON_BYTES: usize = 256 * 1024;
const MAX_LICENSE_BYTES: usize = 128 * 1024;
const MAX_SOURCE_BYTES: usize = 4 * 1024 * 1024;

/// `isPackage`: ZIP magic (`PK\x03\x04` or `PK\x05\x06`).
#[must_use]
pub fn is_package(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x50, 0x4b, 0x03, 0x04]) || bytes.starts_with(&[0x50, 0x4b, 0x05, 0x06])
}

/// `invalid(code)` = `INVALID_DOCUMENT` / `DECODE` / `ARCH_<code>`.
fn invalid(code: &str) -> ModuleError {
    ModuleError::full(
        ModuleFailure::InvalidDocument,
        ModuleLoadStage::Decode,
        &format!("ARCH_{code}"),
    )
}

fn unsupported(code: &str) -> ModuleError {
    ModuleError::full(
        ModuleFailure::Unsupported,
        ModuleLoadStage::Provider,
        &format!("ARCH_{code}"),
    )
}

fn integrity(code: &str) -> ModuleError {
    ModuleError::full(
        ModuleFailure::Integrity,
        ModuleLoadStage::Decode,
        &format!("ARCH_{code}"),
    )
}

/// `checksum(bytes, expected, code)`: the expected digest must be 64
/// lowercase hex, else `INVALID_DOCUMENT` / `ARCH_<code>`; a mismatch
/// is `INTEGRITY` / `ARCH_<code>`.
fn checksum(bytes: &[u8], expected: &str, code: &str) -> ModuleResult<()> {
    let valid = expected.len() == 64
        && expected
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase());
    if !valid {
        return Err(invalid(code));
    }
    if crate::json::sha256_hex(bytes) != expected {
        return Err(integrity(code));
    }
    Ok(())
}

/// `manifest(bytes)`: strict UTF-8 (BOM stripped), strict JSON object,
/// nesting depth ≤ 32.
fn manifest(bytes: &[u8]) -> ModuleResult<serde_json::Value> {
    let mut text = utf8_strict(bytes).map_err(|_| invalid("UTF8"))?;
    if text.starts_with('\u{feff}') {
        text.remove(0);
    }
    let value: serde_json::Value = serde_json::from_str(&text).map_err(|_| invalid("MANIFEST"))?;
    if !value.is_object() {
        return Err(invalid("MANIFEST"));
    }
    if json_depth(&value) > 32 {
        return Err(invalid("MANIFEST_DEPTH"));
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

/// `utf8(bytes)`: strict UTF-8, BOM stripped.
fn utf8(bytes: &[u8]) -> ModuleResult<String> {
    let mut text = utf8_strict(bytes).map_err(|_| invalid("UTF8"))?;
    if text.starts_with('\u{feff}') {
        text.remove(0);
    }
    Ok(text)
}

/// `read(bytes, app_version)`: a `.arch` package's bytes → the wrapped
/// provider source the runtime evaluates.
///
/// # Errors
/// `INVALID_DOCUMENT` / `ARCH_*` on a malformed package,
/// `UNSUPPORTED` / `ARCH_*` on an incompatible one, `INTEGRITY` /
/// `ARCH_CHECKSUM` / `ARCH_ICON` on a checksum mismatch.
pub fn read(bytes: &[u8], app_version: &str) -> ModuleResult<String> {
    if bytes.len() > MAX_PACKAGE_BYTES {
        return Err(invalid("SIZE"));
    }
    let archive = ZipArchive::open(bytes).map_err(|_| invalid("ZIP"))?;
    let mut files: HashMap<String, Vec<u8>> = HashMap::new();
    for entry in &archive.entries {
        if entry.name.ends_with('/') {
            return Err(invalid("ENTRY"));
        }
        let limit = match entry.name.as_str() {
            "manifest.json" => MAX_MANIFEST_BYTES,
            "provider.js" | "index.js" => MAX_SCRIPT_BYTES,
            "icon.png" | "icon.jpg" | "icon.jpeg" => MAX_ICON_BYTES,
            "LICENSE" | "COPYING" | "NOTICE" => MAX_LICENSE_BYTES,
            _ => return Err(invalid("ENTRY")),
        };
        if entry.uncompressed_size > limit as u64 {
            return Err(invalid("ENTRY"));
        }
        if files.contains_key(&entry.name) {
            return Err(invalid("ENTRY"));
        }
        let content = archive.read(&entry.name).map_err(|_| invalid("ZIP"))?;
        files.insert(entry.name.clone(), content);
    }
    if files.contains_key("index.js") {
        let manifest_text = files
            .get("manifest.json")
            .map(|bytes| utf8(bytes))
            .transpose()?;
        let package = crate::extension::read(&files, manifest_text.as_deref(), false, app_version)?;
        return Ok(package.source);
    }
    let manifest_bytes = files
        .get("manifest.json")
        .ok_or_else(|| invalid("MANIFEST"))?;
    let root = manifest(manifest_bytes)?;
    if opt_string(&root, "format") != "archivetune.module"
        || crate::json::opt_long(&root, "formatVersion", 0) != 1
        || crate::json::opt_long(&root, "apiVersion", 0) != 1
        || opt_string(&root, "entry") != "provider.js"
    {
        return Err(unsupported("VERSION"));
    }
    let script = files.get("provider.js").ok_or_else(|| invalid("ENTRY"))?;
    let expected = get_string(&root, "sha256").map_err(|_| invalid("CHECKSUM"))?;
    checksum(script, &expected, "CHECKSUM")?;
    let mut metadata = root
        .get("module")
        .filter(|v| v.is_object())
        .cloned()
        .ok_or_else(|| invalid("MANIFEST"))?;
    let runtime = opt_string(&root, "runtime");
    if runtime == "extension" {
        // Icon checksum is checked here, then the extension reader
        // takes over (metadata = root.module).
        check_icon_checksum(&root, &mut metadata, &files)?;
        let package =
            crate::extension::read(&files, Some(&metadata.to_string()), true, app_version)?;
        return Ok(package.source);
    }
    if !runtime.is_empty() && runtime != "archivetune" {
        return Err(unsupported("RUNTIME"));
    }
    for key in [
        "signedSession",
        "permissions",
        "serviceHealth",
        "searchBehavior",
        "urlHandler",
    ] {
        if metadata.get(key).is_some() {
            return Err(unsupported(&format!("UNSUPPORTED_{}", key.to_uppercase())));
        }
    }
    for key in ["id", "name", "version"] {
        get_string(&metadata, key).map_err(|_| invalid("MANIFEST"))?;
    }
    for key in [
        "author",
        "description",
        "displayName",
        "homepage",
        "repository",
        "license",
        "minAppVersion",
        "icon",
        "qualityLabel",
    ] {
        if let Some(value) = metadata.get(key) {
            if !value.is_string() {
                return Err(invalid("MANIFEST"));
            }
        }
    }
    if metadata.get("iconBase64").is_some() {
        return Err(invalid("ICON"));
    }
    check_icon_checksum(&root, &mut metadata, &files)?;
    for key in ["labels", "tags"] {
        if let Some(items) = metadata.get(key).and_then(|v| v.as_array()) {
            if items.iter().any(|v| !v.is_string()) {
                return Err(invalid("MANIFEST"));
            }
        } else if metadata.get(key).is_some() {
            return Err(invalid("MANIFEST"));
        }
    }
    normalize_settings(&mut metadata)?;
    validate_settings(&metadata)?;
    let parsed = {
        let wrapped = serde_json::json!({
            "format": "archivetune.module",
            "formatVersion": 1,
            "apiVersion": 1,
            "entry": "provider.js",
            "module": metadata,
        });
        ModuleManifest::parse(&wrapped.to_string()).map_err(|_| invalid("MANIFEST"))?
    };
    require_compatible(&metadata, app_version)?;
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
        || declared.len() != parsed.module.capabilities.len()
        || !declared
            .iter()
            .all(|cap| parsed.module.capabilities.contains(cap))
    {
        return Err(invalid("CAPABILITIES"));
    }
    let script_text = utf8(script)?;
    if script_text.trim().is_empty() {
        return Err(invalid("SCRIPT_EMPTY"));
    }
    let source = wrap_provider_source(&script_text, &metadata);
    if source.len() > MAX_SOURCE_BYTES {
        return Err(invalid("SIZE"));
    }
    Ok(source)
}

/// Icon rules shared by the plain and extension `.arch` paths:
/// `metadata.icon` must be `icon.png`, the file must exist, and its
/// SHA-256 must match root `iconSha256`; then `iconBase64` is set.
fn check_icon_checksum(
    root: &serde_json::Value,
    metadata: &mut serde_json::Value,
    files: &HashMap<String, Vec<u8>>,
) -> ModuleResult<()> {
    let Some(icon) = metadata.get("icon").and_then(|v| v.as_str()) else {
        return Ok(());
    };
    if icon != "icon.png" {
        return Err(invalid("ICON"));
    }
    let bytes = files.get("icon.png").ok_or_else(|| invalid("ICON"))?;
    let expected = get_string(root, "iconSha256").map_err(|_| invalid("ICON"))?;
    checksum(bytes, &expected, "ICON")?;
    metadata["iconBase64"] = serde_json::Value::String(base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD,
        bytes,
    ));
    Ok(())
}

/// Settings checks with the `.arch` diagnostics: unknown types →
/// `UNSUPPORTED` / `ARCH_SETTING_TYPE`, everything else →
/// `INVALID_DOCUMENT` / `ARCH_SETTINGS`.
fn validate_settings(metadata: &serde_json::Value) -> ModuleResult<()> {
    let Some(settings) = metadata.get("settings").and_then(|v| v.as_object()) else {
        return Ok(());
    };
    for (key, field) in settings {
        if key.trim().is_empty() {
            return Err(invalid("SETTINGS"));
        }
        let Some(object) = field.as_object() else {
            return Err(invalid("SETTINGS"));
        };
        for flag in ["required", "secret"] {
            if let Some(value) = object.get(flag) {
                if !value.is_boolean() {
                    return Err(invalid("SETTINGS"));
                }
            }
        }
        for bound in ["min", "max"] {
            if let Some(value) = object.get(bound) {
                if !value.as_f64().is_some_and(f64::is_finite) {
                    return Err(invalid("SETTINGS"));
                }
            }
        }
        match opt_string(field, "type").as_str() {
            "text" | "string" | "url" | "password" | "number" | "integer" | "boolean"
            | "switch" | "toggle" | "checkbox" | "select" | "selector" | "dropdown" => {}
            _ => {
                return Err(ModuleError::full(
                    ModuleFailure::Unsupported,
                    ModuleLoadStage::Provider,
                    "ARCH_SETTING_TYPE",
                ));
            }
        }
        let default = object
            .get("defaultValue")
            .or_else(|| object.get("value"))
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        if !crate::extension::accepts_value(field, &default) {
            return Err(invalid("SETTINGS"));
        }
        if let (Some(min), Some(max)) = (object.get("min"), object.get("max")) {
            if min.as_f64().unwrap_or(f64::MIN) > max.as_f64().unwrap_or(f64::MAX) {
                return Err(invalid("SETTINGS"));
            }
        }
        if matches!(
            opt_string(field, "type").as_str(),
            "select" | "selector" | "dropdown"
        ) {
            let Some(options) = object.get("options").and_then(|v| v.as_array()) else {
                return Err(invalid("SETTINGS"));
            };
            if options.is_empty() {
                return Err(invalid("SETTINGS"));
            }
            for option in options {
                let Some(option) = option.as_object() else {
                    return Err(invalid("SETTINGS"));
                };
                if option
                    .get("label")
                    .and_then(|v| v.as_str())
                    .is_some_and(|label| label.chars().count() > 256)
                    || option
                        .get("description")
                        .and_then(|v| v.as_str())
                        .is_some_and(|description| description.chars().count() > 2048)
                    || option
                        .get("kind")
                        .and_then(|v| v.as_str())
                        .is_some_and(|kind| kind.chars().count() > 64)
                {
                    return Err(invalid("SETTINGS"));
                }
            }
        }
    }
    Ok(())
}

/// The plain-provider source wrapper (`ModulePackageReader.kt`).
fn wrap_provider_source(script: &str, metadata: &serde_json::Value) -> String {
    format!(
        "return (function() {{ const module = {{exports:{{}}}}; const exports = module.exports; (function(){{ {script} }})(); const provider = module.exports; const metadata = JSON.parse({}); const known = [\"searchTracks\",\"getTrackStreamUrl\",\"getAlbum\",\"getArtist\",\"getPlaylist\"]; if (typeof provider !== \"object\" || provider === null || Array.isArray(provider)) throw new TypeError('Invalid provider export'); const actual = known.filter((name) => typeof provider[name] === \"function\"); const expected = metadata.capabilities || []; if (actual.length !== expected.length || !actual.every((name) => expected.includes(name))) throw new TypeError('Provider capability mismatch'); return Object.assign(provider, {{id: metadata.id || \"\", name: metadata.name || \"\", version: metadata.version || \"\", author: metadata.author || \"\", description: metadata.description || \"\", labels: metadata.labels || [], tags: metadata.tags || [], settings: metadata.settings || {{}}, displayName: metadata.displayName || \"\", homepage: metadata.homepage || \"\", repository: metadata.repository || \"\", license: metadata.license || \"\", type: metadata.type || [], minAppVersion: metadata.minAppVersion || \"\", requiredRuntimeFeatures: metadata.requiredRuntimeFeatures || [], iconBase64: metadata.iconBase64 || \"\"}}); }})();",
        quote(&metadata.to_string())
    )
}

/// `normalizeSettings` (`ModulePackageReader.kt`): a settings array
/// becomes an object keyed by each field's `key`; `default` is copied
/// to `defaultValue` when neither is present; `qualityOptions`
/// synthesizes a `quality` SELECT field.
///
/// # Errors
/// `ARCH_QUALITY_OPTIONS` / `ARCH_SETTINGS` when the settings
/// shape is invalid (see the per-branch errors below).
pub fn normalize_settings(metadata: &mut serde_json::Value) -> ModuleResult<()> {
    let settings = match metadata.get("settings") {
        None => {
            crate::json::set_field(
                metadata,
                "settings",
                serde_json::Value::Object(serde_json::Map::new()),
            );
            return Ok(());
        }
        Some(serde_json::Value::Array(items)) => {
            let mut object = serde_json::Map::new();
            for item in items {
                let Some(field) = item.as_object() else {
                    return Err(invalid("SETTINGS"));
                };
                let key = opt_string(item, "key");
                if key.trim().is_empty() || object.contains_key(&key) {
                    return Err(invalid("SETTINGS"));
                }
                object.insert(key, serde_json::Value::Object(field.clone()));
            }
            serde_json::Value::Object(object)
        }
        Some(serde_json::Value::Object(_)) => metadata["settings"].clone(),
        Some(_) => return Err(invalid("SETTINGS")),
    };
    let mut object = settings.as_object().cloned().unwrap_or_default();
    for (_, field) in object.iter_mut() {
        let Some(field_object) = field.as_object_mut() else {
            continue;
        };
        if field_object.get("default").is_some()
            && field_object.get("defaultValue").is_none()
            && field_object.get("value").is_none()
        {
            let default = field_object["default"].clone();
            field_object.insert("defaultValue".to_string(), default);
        }
        if field_object.get("type").and_then(|v| v.as_str()) == Some("button") {
            // Button fields are removed; a required one is an error.
            let required = field_object
                .get("required")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            if required {
                return Err(ModuleError::full(
                    ModuleFailure::Unsupported,
                    ModuleLoadStage::Provider,
                    "EXT_SETTING_ACTION",
                ));
            }
        }
    }
    object.retain(|_, field| {
        // Keep typeless fields: validation rejects them below; only
        // `button` fields are removed here.
        field
            .get("type")
            .and_then(|v| v.as_str())
            .is_none_or(|t| t != "button")
    });
    let quality_options = metadata
        .get("qualityOptions")
        .and_then(|v| v.as_array())
        .cloned();
    if let Some(options) = quality_options {
        if options.is_empty() || options.len() > 256 {
            return Err(invalid("QUALITY_OPTIONS"));
        }
        if object.contains_key("quality") {
            return Err(invalid("QUALITY_OPTIONS"));
        }
        let mut seen: Vec<String> = Vec::new();
        let mut normalized: Vec<serde_json::Value> = Vec::new();
        for option in &options {
            let Some(option_object) = option.as_object() else {
                return Err(invalid("QUALITY_OPTIONS"));
            };
            let id = option_object
                .get("id")
                .cloned()
                .unwrap_or(serde_json::Value::Null);
            if id.is_null() || (!id.is_string() && !id.is_number() && !id.is_boolean()) {
                return Err(invalid("QUALITY_OPTIONS"));
            }
            let id_json = json_value(&id);
            if seen
                .iter()
                .any(|seen| equivalent_json_value(seen, &id_json))
            {
                return Err(invalid("QUALITY_OPTIONS"));
            }
            seen.push(id_json);
            let label = option_object
                .get("label")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if label.trim().is_empty() || label.chars().count() > 256 {
                return Err(invalid("QUALITY_OPTIONS"));
            }
            if let Some(description) = option_object.get("description").and_then(|v| v.as_str()) {
                if description.chars().count() > 2048 {
                    return Err(invalid("QUALITY_OPTIONS"));
                }
            }
            if let Some(kind) = option_object.get("kind").and_then(|v| v.as_str()) {
                if kind.chars().count() > 64 {
                    return Err(invalid("QUALITY_OPTIONS"));
                }
            }
            normalized.push(serde_json::json!({
                "label": label,
                "value": id,
                "description": option_object.get("description").cloned().unwrap_or(serde_json::Value::Null),
                "kind": option_object.get("kind").cloned().unwrap_or(serde_json::Value::Null),
            }));
        }
        let default = metadata.get("defaultQuality").cloned().unwrap_or_else(|| {
            options
                .first()
                .and_then(|v| v.get("id"))
                .cloned()
                .unwrap_or(serde_json::Value::Null)
        });
        let default_json = json_value(&default);
        if !seen
            .iter()
            .any(|seen| equivalent_json_value(seen, &default_json))
        {
            return Err(invalid("QUALITY_OPTIONS"));
        }
        let quality_label = metadata
            .get("qualityLabel")
            .and_then(|v| v.as_str())
            .unwrap_or("quality");
        if quality_label.trim().is_empty() || quality_label.chars().count() > 256 {
            return Err(invalid("QUALITY_OPTIONS"));
        }
        object.insert(
            "quality".to_string(),
            serde_json::json!({
                "type": "select",
                "label": quality_label,
                "defaultValue": default,
                "options": normalized,
            }),
        );
    } else if metadata.get("defaultQuality").is_some() {
        return Err(invalid("QUALITY_OPTIONS"));
    }
    metadata["settings"] = serde_json::Value::Object(object);
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::panic
    )]
    // Tests may unwrap/index/panic; production code must not (AGENT.md §6).
    use super::*;

    fn build_arch(manifest: serde_json::Value, script: &[u8]) -> Vec<u8> {
        build_zip(&[
            (
                "manifest.json",
                serde_json::to_vec(&manifest).unwrap().as_slice(),
            ),
            ("provider.js", script),
        ])
    }

    /// Build a `.arch` zip for other crates' tests.
    pub(crate) fn build_arch_for_test(manifest: &serde_json::Value, script: &[u8]) -> Vec<u8> {
        build_arch(manifest.clone(), script)
    }

    fn build_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        // Minimal stored-entry ZIP written with Python's zipfile
        // semantics: local headers + central directory + EOCD.
        let mut out: Vec<u8> = Vec::new();
        let mut central: Vec<u8> = Vec::new();
        for (name, content) in entries {
            let offset = out.len() as u32;
            let crc = crc32_ieee(content);
            out.extend_from_slice(&0x04034b50u32.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&(content.len() as u32).to_le_bytes());
            out.extend_from_slice(&(content.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(content);
            central.extend_from_slice(&0x02014b50u32.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&crc.to_le_bytes());
            central.extend_from_slice(&(content.len() as u32).to_le_bytes());
            central.extend_from_slice(&(content.len() as u32).to_le_bytes());
            central.extend_from_slice(&(name.len() as u16).to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(name.as_bytes());
        }
        let central_offset = out.len() as u32;
        out.extend_from_slice(&central);
        let central_size = central.len() as u32;
        out.extend_from_slice(&0x06054b50u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&central_size.to_le_bytes());
        out.extend_from_slice(&central_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    fn crc32_ieee(data: &[u8]) -> u32 {
        let mut crc: u32 = 0xffff_ffff;
        for &b in data {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    0xedb8_8320 ^ (crc >> 1)
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }

    fn plain_manifest() -> serde_json::Value {
        serde_json::json!({
            "format": "archivetune.module",
            "formatVersion": 1,
            "apiVersion": 1,
            "entry": "provider.js",
            "sha256": crate::json::sha256_hex(b"module.exports = { searchTracks: async () => [], getTrackStreamUrl: async () => ({}) };"),
            "module": {
                "id": "demo.plain",
                "name": "Demo",
                "version": "1.0.0",
                "capabilities": ["searchTracks", "getTrackStreamUrl"],
            },
        })
    }

    #[test]
    fn plain_arch_reads() {
        let script = b"module.exports = { searchTracks: async () => [], getTrackStreamUrl: async () => ({}) };";
        let bytes = build_arch(plain_manifest(), script);
        let source = read(&bytes, "16.0.0").unwrap();
        assert!(source.contains("Invalid provider export"));
        assert!(source.contains("Provider capability mismatch"));
        assert!(source.contains("demo.plain"));
    }

    #[test]
    fn bad_checksum_is_integrity() {
        let mut manifest = plain_manifest();
        manifest["sha256"] = serde_json::json!("0".repeat(64));
        let bytes = build_arch(manifest, b"module.exports = {};");
        let error = read(&bytes, "16.0.0").unwrap_err();
        assert_eq!(error.failure, ModuleFailure::Integrity);
        assert_eq!(error.diagnostic.as_deref(), Some("ARCH_CHECKSUM"));
    }

    #[test]
    fn bad_format_version_is_unsupported() {
        let mut manifest = plain_manifest();
        manifest["formatVersion"] = serde_json::json!(2);
        let bytes = build_arch(manifest, b"module.exports = {};");
        let error = read(&bytes, "16.0.0").unwrap_err();
        assert_eq!(error.failure, ModuleFailure::Unsupported);
        assert_eq!(error.diagnostic.as_deref(), Some("ARCH_VERSION"));
    }

    #[test]
    fn forbidden_metadata_key_is_rejected() {
        let mut manifest = plain_manifest();
        manifest["module"]["permissions"] = serde_json::json!({"network": []});
        // The script must match the manifest's checksum: the checksum
        // is verified before the metadata keys are checked.
        let script = b"module.exports = { searchTracks: async () => [], getTrackStreamUrl: async () => ({}) };";
        manifest["sha256"] = serde_json::json!(crate::json::sha256_hex(script));
        let bytes = build_arch(manifest, script);
        let error = read(&bytes, "16.0.0").unwrap_err();
        assert_eq!(
            error.diagnostic.as_deref(),
            Some("ARCH_UNSUPPORTED_PERMISSIONS")
        );
    }

    #[test]
    fn normalize_settings_array_and_quality() {
        let mut metadata = serde_json::json!({
            "settings": [
                {"key": "token", "type": "password", "default": "abc"},
                {"key": "flag", "type": "boolean", "defaultValue": true},
            ],
            "qualityOptions": [
                {"id": "high", "label": "High"},
                {"id": "low", "label": "Low"},
            ],
        });
        normalize_settings(&mut metadata).unwrap();
        let settings = metadata["settings"].as_object().unwrap();
        assert_eq!(settings["token"]["defaultValue"], "abc");
        assert_eq!(settings["flag"]["defaultValue"], true);
        assert_eq!(settings["quality"]["defaultValue"], "high");
        assert_eq!(settings["quality"]["options"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn is_package_detection() {
        assert!(is_package(&[0x50, 0x4b, 0x03, 0x04, 0, 0]));
        assert!(is_package(&[0x50, 0x4b, 0x05, 0x06, 0, 0]));
        assert!(!is_package(b"not a zip"));
    }
}
