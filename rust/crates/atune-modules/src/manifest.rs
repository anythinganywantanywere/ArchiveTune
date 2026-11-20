//! `.arch` package manifest — port of the Manifest + Settings contract in
//! `MODULES.md` (§Manifest, §Settings). The example manifest in that doc
//! is the reference input for the tests.
//!
//! Validation mirrors the installer: unknown `formatVersion`/`apiVersion`
//! and a wrong `entry` are rejected before any JavaScript runs; the
//! checksum detects script/manifest mismatches and damaged transfers —
//! it is NOT a publisher signature (MODULES.md says so explicitly).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use atune_core::{AtuneError, Result};
use serde::{Deserialize, Serialize};

pub const MODULE_FORMAT: &str = "archivetune.module";
pub const MODULE_FORMAT_VERSION: i64 = 1;
pub const MODULE_API_VERSION: i64 = 1;
pub const MODULE_ENTRY: &str = "provider.js";
pub const MODULE_ICON: &str = "icon.png";

pub const KNOWN_CAPABILITIES: [&str; 5] = [
    "searchTracks",
    "getTrackStreamUrl",
    "getAlbum",
    "getArtist",
    "getPlaylist",
];

pub const KNOWN_RUNTIME_FEATURES: [&str; 5] = [
    "fetch@1",
    "settings@1",
    "streamResolution@1",
    "packagedIcon@1",
    "qualityOptions@1",
];

fn invalid(msg: &str) -> AtuneError {
    AtuneError::InvalidArgument(msg.to_string())
}

fn is_hex64(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

#[allow(clippy::expect_used)]
fn id_regex() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"^[a-z0-9][a-z0-9._-]{0,127}$").expect("static module id regex is valid")
    })
}

#[allow(clippy::expect_used)]
fn min_app_version_regex() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"^\d{1,6}\.\d{1,6}\.\d{1,6}$")
            .expect("static minAppVersion regex is valid")
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingOption {
    pub label: String,
    pub value: serde_json::Value,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingDecl {
    /// Canonical type: text, password, number, integer, boolean, select.
    /// Aliases (string/url, switch/toggle/checkbox, selector/dropdown)
    /// are normalized on parse.
    #[serde(rename = "type")]
    pub setting_type: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub default_value: Option<serde_json::Value>,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub secret: bool,
    #[serde(default)]
    pub options: Option<Vec<SettingOption>>,
    #[serde(default)]
    pub min: Option<f64>,
    #[serde(default)]
    pub max: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QualityOption {
    pub id: serde_json::Value,
    pub label: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
}

fn de_string_or_array<'de, D>(deserializer: D) -> std::result::Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct StringOrArray;
    impl<'de> serde::de::Visitor<'de> for StringOrArray {
        type Value = Vec<String>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a string or an array of strings")
        }
        fn visit_str<E: serde::de::Error>(self, v: &str) -> std::result::Result<Vec<String>, E> {
            Ok(vec![v.to_string()])
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(
            self,
            mut seq: A,
        ) -> std::result::Result<Vec<String>, A::Error> {
            let mut out = Vec::new();
            while let Some(v) = seq.next_element::<String>()? {
                out.push(v);
            }
            Ok(out)
        }
    }
    deserializer.deserialize_any(StringOrArray)
}

fn de_settings<'de, D>(
    deserializer: D,
) -> std::result::Result<BTreeMap<String, SettingDecl>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct SettingsVisitor;
    impl<'de> serde::de::Visitor<'de> for SettingsVisitor {
        type Value = BTreeMap<String, SettingDecl>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a settings object or an array of declarations with keys")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut map: A,
        ) -> std::result::Result<BTreeMap<String, SettingDecl>, A::Error> {
            let mut out = BTreeMap::new();
            while let Some((k, v)) = map.next_entry::<String, SettingDecl>()? {
                out.insert(k, v);
            }
            Ok(out)
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(
            self,
            mut seq: A,
        ) -> std::result::Result<BTreeMap<String, SettingDecl>, A::Error> {
            #[derive(Deserialize)]
            struct Keyed {
                key: String,
                #[serde(flatten)]
                decl: SettingDecl,
            }
            let mut out = BTreeMap::new();
            while let Some(item) = seq.next_element::<Keyed>()? {
                out.insert(item.key, item.decl);
            }
            Ok(out)
        }
    }
    deserializer.deserialize_any(SettingsVisitor)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub homepage: Option<String>,
    #[serde(default)]
    pub repository: Option<String>,
    #[serde(default)]
    pub license: Option<String>,
    #[serde(default, deserialize_with = "de_string_or_array")]
    pub r#type: Vec<String>,
    #[serde(default)]
    pub min_app_version: Option<String>,
    #[serde(default, deserialize_with = "de_string_or_array")]
    pub required_runtime_features: Vec<String>,
    #[serde(default)]
    pub labels: Vec<String>,
    /// `tags` is accepted and merged with `labels`.
    #[serde(default)]
    pub tags: Vec<String>,
    pub capabilities: Vec<String>,
    #[serde(default, deserialize_with = "de_settings")]
    pub settings: BTreeMap<String, SettingDecl>,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub quality_options: Vec<QualityOption>,
    #[serde(default)]
    pub default_quality: Option<serde_json::Value>,
    #[serde(default)]
    pub quality_label: Option<String>,
}

impl ModuleInfo {
    pub fn all_labels(&self) -> Vec<String> {
        let mut out = self.labels.clone();
        for tag in &self.tags {
            if !out.contains(tag) {
                out.push(tag.clone());
            }
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleManifest {
    pub format: String,
    pub format_version: i64,
    pub api_version: i64,
    pub entry: String,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub icon_sha256: Option<String>,
    pub module: ModuleInfo,
}

fn canonical_setting_type(raw: &str) -> Option<&'static str> {
    match raw {
        "text" | "string" | "url" => Some("text"),
        "password" => Some("password"),
        "number" => Some("number"),
        "integer" => Some("integer"),
        "boolean" | "switch" | "toggle" | "checkbox" => Some("boolean"),
        "select" | "selector" | "dropdown" => Some("select"),
        _ => None,
    }
}

fn default_matches_type(decl: &SettingDecl, value: &serde_json::Value) -> bool {
    let canonical = canonical_setting_type(&decl.setting_type).unwrap_or("");
    match canonical {
        "text" | "password" => value.is_string(),
        "number" => value.as_f64().is_some_and(f64::is_finite),
        "integer" => value
            .as_f64()
            .is_some_and(|v| v.is_finite() && v.fract() == 0.0),
        "boolean" => value.is_boolean(),
        "select" => decl
            .options
            .as_ref()
            .is_some_and(|opts| opts.iter().any(|o| o.value == *value)),
        _ => false,
    }
}

impl ModuleManifest {
    /// Parse JSON and run the full installer validation.
    ///
    /// # Errors
    /// Returns `AtuneError::Parse` for malformed JSON and
    /// `AtuneError::InvalidArgument` for contract violations.
    pub fn parse(json: &str) -> Result<Self> {
        let manifest: Self = serde_json::from_str(json).map_err(|e| AtuneError::Parse {
            context: "module-manifest",
            message: e.to_string(),
        })?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// # Errors
    /// Returns `AtuneError::InvalidArgument` on the first violation.
    pub fn validate(&self) -> Result<()> {
        if self.format != MODULE_FORMAT {
            return Err(invalid("format must be \"archivetune.module\""));
        }
        if self.format_version != MODULE_FORMAT_VERSION {
            return Err(invalid("formatVersion must be 1"));
        }
        if self.api_version != MODULE_API_VERSION {
            return Err(invalid("apiVersion must be 1"));
        }
        if self.entry != MODULE_ENTRY {
            return Err(invalid("entry must be \"provider.js\""));
        }
        if let Some(sha) = &self.sha256 {
            if !is_hex64(sha) {
                return Err(invalid("sha256 must be 64 lowercase hex characters"));
            }
        }
        let m = &self.module;
        if !id_regex().is_match(&m.id) {
            return Err(invalid(
                "module.id does not match [a-z0-9][a-z0-9._-]{0,127}",
            ));
        }
        if m.name.trim().is_empty() || m.name.chars().count() > 256 {
            return Err(invalid(
                "module.name must be nonblank and at most 256 characters",
            ));
        }
        if m.version.trim().is_empty() || m.version.chars().count() > 128 {
            return Err(invalid(
                "module.version must be nonblank and at most 128 characters",
            ));
        }
        if let Some(d) = &m.description {
            if d.chars().count() > 8192 {
                return Err(invalid("module.description is at most 8192 characters"));
            }
        }
        if let Some(d) = &m.display_name {
            if d.chars().count() > 256 {
                return Err(invalid("module.displayName is at most 256 characters"));
            }
        }
        for url in [&m.homepage, &m.repository].into_iter().flatten() {
            // An empty homepage/repository means "none" (Kotlin's
            // parse only validates a non-empty value).
            if url.is_empty() {
                continue;
            }
            if url.chars().count() > 2048
                || !(url.starts_with("http://") || url.starts_with("https://"))
            {
                return Err(invalid("homepage/repository must be absolute HTTP(S) URLs"));
            }
        }
        if let Some(l) = &m.license {
            if l.chars().count() > 256 {
                return Err(invalid("module.license is at most 256 characters"));
            }
        }
        if let Some(v) = &m.min_app_version {
            // An empty minAppVersion means "no minimum" (Kotlin's
            // parse only validates a non-empty value).
            if !v.is_empty() && !min_app_version_regex().is_match(v) {
                return Err(invalid("module.minAppVersion must be major.minor.patch"));
            }
        }
        for f in &m.required_runtime_features {
            if !KNOWN_RUNTIME_FEATURES.contains(&f.as_str()) {
                return Err(invalid(&format!("unknown runtime feature: {f}")));
            }
        }
        let caps: BTreeSet<&str> = m.capabilities.iter().map(String::as_str).collect();
        if caps.len() != m.capabilities.len() {
            return Err(invalid("module.capabilities must be unique"));
        }
        for c in &m.capabilities {
            if !KNOWN_CAPABILITIES.contains(&c.as_str()) {
                return Err(invalid(&format!("unknown capability: {c}")));
            }
        }
        if !caps.contains("searchTracks") || !caps.contains("getTrackStreamUrl") {
            return Err(invalid(
                "module.capabilities must include searchTracks and getTrackStreamUrl",
            ));
        }
        if m.settings.len() > 128 {
            return Err(invalid("at most 128 settings"));
        }
        for (key, decl) in &m.settings {
            if key.trim().is_empty() || key.chars().count() > 128 {
                return Err(invalid(
                    "setting keys must be nonblank and at most 128 characters",
                ));
            }
            if canonical_setting_type(&decl.setting_type).is_none() {
                return Err(invalid(&format!(
                    "unknown setting type: {}",
                    decl.setting_type
                )));
            }
            if let Some(label) = &decl.label {
                if label.chars().count() > 256 {
                    return Err(invalid("setting labels are at most 256 characters"));
                }
            }
            if let Some(options) = &decl.options {
                if options.len() > 256 {
                    return Err(invalid("at most 256 options per setting"));
                }
            }
            if (decl.setting_type == "select"
                || canonical_setting_type(&decl.setting_type) == Some("select"))
                && decl.options.as_ref().is_none_or(Vec::is_empty)
            {
                return Err(invalid("select settings need a nonempty options array"));
            }
            if let (Some(min), Some(max)) = (decl.min, decl.max) {
                if min > max {
                    return Err(invalid("setting min must not exceed max"));
                }
            }
            if let Some(default) = &decl.default_value {
                if !default.is_null() && !default_matches_type(decl, default) {
                    return Err(invalid("setting defaultValue does not match its type"));
                }
            }
        }
        if m.settings.contains_key("quality") && !m.quality_options.is_empty() {
            return Err(invalid(
                "declare quality via settings.quality or qualityOptions, not both",
            ));
        }
        let mut qids: BTreeSet<String> = BTreeSet::new();
        for q in &m.quality_options {
            if q.id.is_null() {
                return Err(invalid("quality option ids must be non-null scalars"));
            }
            if q.label.trim().is_empty() || q.label.chars().count() > 256 {
                return Err(invalid(
                    "quality option labels must be nonblank, at most 256",
                ));
            }
            if let Some(d) = &q.description {
                if d.chars().count() > 2048 {
                    return Err(invalid("quality option descriptions are at most 2048"));
                }
            }
            if let Some(k) = &q.kind {
                if k.chars().count() > 64 {
                    return Err(invalid("quality option kind is at most 64 characters"));
                }
            }
            let key = q.id.to_string();
            if !qids.insert(key) {
                return Err(invalid("quality option ids must be unique"));
            }
        }
        if let Some(default) = &m.default_quality {
            if !m.quality_options.iter().any(|q| q.id == *default) {
                return Err(invalid(
                    "defaultQuality must match a declared quality option",
                ));
            }
        }
        match &m.icon {
            Some(icon) if icon != MODULE_ICON => {
                return Err(invalid("module.icon must be \"icon.png\""));
            }
            Some(_) if self.icon_sha256.as_ref().is_none_or(|s| !is_hex64(s)) => {
                return Err(invalid("iconSha256 is required when an icon is declared"));
            }
            Some(_) => {}
            None => {}
        }
        Ok(())
    }

    /// Verify the packaged `provider.js` bytes against `sha256`.
    ///
    /// # Errors
    /// Returns `AtuneError::InvalidArgument` when the manifest has no
    /// `sha256` or the digest mismatches.
    pub fn verify_script(&self, script: &[u8]) -> Result<()> {
        let Some(expected) = &self.sha256 else {
            return Err(invalid("packaged manifest must carry sha256"));
        };
        let actual = sha256_hex(script);
        if actual != *expected {
            return Err(invalid("provider.js sha256 mismatch"));
        }
        Ok(())
    }
}
