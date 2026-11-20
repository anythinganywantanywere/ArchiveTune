use atune_store::{
    CURRENT_VERSION, EXPORTED_SCHEMA_VERSIONS, LATEST_EXPORTED_VERSION, LATEST_SCHEMA_VERSION,
    SCHEMA_VERSIONS,
};

#[test]
fn schema_versions_match_audit() {
    // 27 exported JSONs, last export v33; code is at v41 (MusicDatabase).
    assert_eq!(SCHEMA_VERSIONS.len(), 27);
    assert_eq!(EXPORTED_SCHEMA_VERSIONS.len(), 27);
    assert_eq!(LATEST_EXPORTED_VERSION, 33);
    assert_eq!(LATEST_SCHEMA_VERSION, 41);
    assert_eq!(CURRENT_VERSION, 41);
    assert!(SCHEMA_VERSIONS.contains(&1));
    assert!(!SCHEMA_VERSIONS.contains(&23));
}
