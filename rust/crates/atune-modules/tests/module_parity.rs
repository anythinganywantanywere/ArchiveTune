//! M6 parity tests: `.arch` manifest contract + package verification.
//! Fixtures in `fixtures/modules/` were built by the test author from
//! the MODULES.md example manifest (not a real provider).
#![allow(clippy::expect_used, clippy::indexing_slicing, clippy::panic)]
// Tests may expect/index/panic; production code must not (AGENT.md §6).
use atune_modules::manifest::ModuleManifest;
use atune_modules::read_package;

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../fixtures/modules")
            .join(name),
    )
    .expect("fixture present")
}

#[test]
fn valid_package_verifies() {
    let pkg = read_package(&fixture("valid.arch")).expect("valid package");
    assert_eq!(pkg.manifest.module.id, "org.example.my-provider");
    assert_eq!(pkg.manifest.module.name, "My Provider");
    assert!(pkg.script.starts_with(b"module.exports"));
    assert!(pkg.icon.is_some());
    assert_eq!(pkg.manifest.module.all_labels().len(), 0);
}

#[test]
fn stored_package_verifies() {
    let pkg = read_package(&fixture("valid-noicon.arch")).expect("stored package");
    assert!(pkg.icon.is_none());
    assert_eq!(pkg.manifest.module.settings.len(), 2);
    assert!(pkg.manifest.module.settings.contains_key("apiToken"));
    let quality = &pkg.manifest.module.settings["quality"];
    assert_eq!(quality.setting_type, "select");
    assert_eq!(quality.options.as_ref().map(|o| o.len()), Some(2));
}

#[test]
fn bad_script_sha_is_rejected() {
    assert!(read_package(&fixture("bad-sha.arch")).is_err());
}

#[test]
fn bad_format_version_is_rejected() {
    assert!(read_package(&fixture("bad-version.arch")).is_err());
}

#[test]
fn manifest_validation_cases() {
    let base = r#"{
        "format": "archivetune.module", "formatVersion": 1, "apiVersion": 1,
        "entry": "provider.js",
        "module": {"id": "org.example.x", "name": "X", "version": "1.0.0",
                   "capabilities": ["searchTracks", "getTrackStreamUrl"]}
    }"#;
    assert!(ModuleManifest::parse(base).is_ok());
    // Wrong format.
    assert!(ModuleManifest::parse(&base.replace("archivetune.module", "other")).is_err());
    // Wrong entry.
    assert!(ModuleManifest::parse(&base.replace("provider.js", "main.js")).is_err());
    // Bad id (uppercase).
    assert!(ModuleManifest::parse(&base.replace("org.example.x", "Org.Example")).is_err());
    // Missing getTrackStreamUrl.
    assert!(ModuleManifest::parse(&base.replace(
        r#""capabilities": ["searchTracks", "getTrackStreamUrl"]"#,
        r#""capabilities": ["searchTracks"]"#
    ))
    .is_err());
    // Unknown capability.
    assert!(ModuleManifest::parse(&base.replace("getTrackStreamUrl", "doAnything")).is_err());
    // Unknown runtime feature.
    assert!(ModuleManifest::parse(
        &base.replace(
            r#""capabilities": ["searchTracks", "getTrackStreamUrl"]"#,
            r#""capabilities": ["searchTracks", "getTrackStreamUrl"], "requiredRuntimeFeatures": ["teleport@1"]"#
        )
    )
    .is_err());
    // qualityOptions + settings.quality conflict.
    let with_both = base.replace(
        r#""capabilities": ["searchTracks", "getTrackStreamUrl"]"#,
        r#""capabilities": ["searchTracks", "getTrackStreamUrl"],
           "settings": {"quality": {"type": "select", "options": [{"label": "L", "value": "lossless"}]}},
           "qualityOptions": [{"id": "LOSSLESS", "label": "Lossless"}]"#,
    );
    assert!(ModuleManifest::parse(&with_both).is_err());
    // defaultQuality must match an option.
    let bad_default = base.replace(
        r#""capabilities": ["searchTracks", "getTrackStreamUrl"]"#,
        r#""capabilities": ["searchTracks", "getTrackStreamUrl"],
           "defaultQuality": "MISSING",
           "qualityOptions": [{"id": "LOSSLESS", "label": "Lossless"}]"#,
    );
    assert!(ModuleManifest::parse(&bad_default).is_err());
    // Select setting without options.
    let bad_select = base.replace(
        r#""capabilities": ["searchTracks", "getTrackStreamUrl"]"#,
        r#""capabilities": ["searchTracks", "getTrackStreamUrl"],
           "settings": {"quality": {"type": "select"}}"#,
    );
    assert!(ModuleManifest::parse(&bad_select).is_err());
    // Settings as an array with keys.
    let array_settings = base.replace(
        r#""capabilities": ["searchTracks", "getTrackStreamUrl"]"#,
        r#""capabilities": ["searchTracks", "getTrackStreamUrl"],
           "settings": [{"key": "token", "type": "password", "label": "Token"}]"#,
    );
    let parsed = ModuleManifest::parse(&array_settings).expect("array settings parse");
    assert!(parsed.module.settings.contains_key("token"));
}

#[test]
fn corrupted_archive_is_rejected() {
    let mut bytes = fixture("valid-noicon.arch");
    let len = bytes.len();
    bytes[len / 2] ^= 0xFF;
    assert!(read_package(&bytes).is_err());
}

#[test]
fn truncated_archive_is_rejected() {
    let bytes = fixture("valid-noicon.arch");
    assert!(read_package(&bytes[..bytes.len() / 2]).is_err());
    assert!(read_package(&[]).is_err());
}
