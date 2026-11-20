//! Parity tests for the M3 Room inventory port.
//!
//! Fixtures: `fixtures/room/*.json` — the 27 exported Room schema JSONs,
//! copied verbatim from the clone. The Rust inventory (`schema::TABLES`,
//! `schema::VIEWS`, `schema::EVOLUTION`) is checked against them, and the
//! known drift (HEAD is v41, last export v33) is pinned explicitly.
#![allow(clippy::expect_used, clippy::indexing_slicing, clippy::panic)]
// Tests may expect/index/panic; production code must not (AGENT.md §6).
use atune_store::entities::{FormatEntity, SongEntity};
use atune_store::schema::{EVOLUTION, EXPORTED_SCHEMA_VERSIONS, TABLES, VIEWS};
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SchemaJson {
    database: DatabaseJson,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DatabaseJson {
    version: u32,
    entities: Vec<EntityJson>,
    views: Vec<ViewJson>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EntityJson {
    table_name: String,
    fields: Vec<FieldJson>,
    primary_key: Option<PrimaryKeyJson>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FieldJson {
    column_name: String,
    affinity: String,
    // Some fields in early JSONs omit `notNull` (means false).
    #[serde(default)]
    not_null: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PrimaryKeyJson {
    column_names: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ViewJson {
    view_name: String,
}

fn fixture_dir() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../fixtures/room")
}

fn load(version: u32) -> SchemaJson {
    let path = fixture_dir().join(format!("{version}.json"));
    let text = std::fs::read_to_string(&path).expect("schema fixture present");
    serde_json::from_str(&text).expect("schema fixture parses")
}

fn table_map(json: &SchemaJson) -> BTreeMap<&str, &EntityJson> {
    json.database
        .entities
        .iter()
        .map(|e| (e.table_name.as_str(), e))
        .collect()
}

#[test]
fn exported_files_match_version_list() {
    let mut files: Vec<u32> = std::fs::read_dir(fixture_dir())
        .expect("fixture dir present")
        .map(|e| {
            e.expect("dir entry")
                .file_name()
                .to_string_lossy()
                .trim_end_matches(".json")
                .parse()
                .expect("numeric filename")
        })
        .collect();
    files.sort_unstable();
    assert_eq!(files, EXPORTED_SCHEMA_VERSIONS);
    for version in &files {
        let json = load(*version);
        assert_eq!(json.database.version, *version);
    }
}

#[test]
fn v33_json_is_subset_of_v41_inventory() {
    let json = load(33);
    assert_eq!(json.database.entities.len(), 19);
    assert_eq!(json.database.views.len(), 3);
    for entity in &json.database.entities {
        let def = TABLES
            .iter()
            .find(|t| t.name == entity.table_name)
            .expect("v33 table still exists at v41");
        // Every v33 column exists in the v41 table with the same affinity
        // and nullability; v41 may add columns (the documented drift).
        for field in &entity.fields {
            let col = def
                .columns
                .iter()
                .find(|c| c.name == field.column_name)
                .unwrap_or_else(|| {
                    panic!(
                        "v33 column {} missing from v41 table {}",
                        field.column_name, def.name
                    )
                });
            assert_eq!(
                col.affinity, field.affinity,
                "affinity of {}",
                field.column_name
            );
            assert_eq!(
                col.not_null, field.not_null,
                "nullability of {}",
                field.column_name
            );
        }
        let mut json_pk = entity
            .primary_key
            .as_ref()
            .map(|pk| pk.column_names.clone())
            .unwrap_or_default();
        json_pk.sort();
        let mut rust_pk: Vec<&str> = def.primary_key.to_vec();
        rust_pk.sort();
        assert_eq!(json_pk, rust_pk, "primary key of {}", def.name);
    }
    // v33 has no tables outside the v41 inventory.
    for def in TABLES {
        assert!(
            def.columns
                .iter()
                .map(|c| c.name)
                .collect::<Vec<_>>()
                .windows(2)
                .all(|w| w[0] != w[1]),
            "duplicate column in {}",
            def.name
        );
    }
}

#[test]
fn v41_inventory_is_22_tables_4_views() {
    assert_eq!(TABLES.len(), 22);
    assert_eq!(VIEWS.len(), 4);
    let names: Vec<&str> = TABLES.iter().map(|t| t.name).collect();
    for expected in [
        "song",
        "artist",
        "album",
        "playlist",
        "podcast",
        "song_artist_map",
        "song_album_map",
        "album_artist_map",
        "playlist_song_map",
        "search_history",
        "format",
        "lyrics",
        "local_music_alias",
        "event",
        "related_song_map",
        "set_video_id",
        "playCount",
        "tag",
        "playlist_tag_map",
        "library_top_mix",
        "library_top_mix_song_map",
        "lyrics_sync_offset",
    ] {
        assert!(names.contains(&expected), "missing table {expected}");
    }
    // The three post-v33 tables are absent from the v33 export.
    let v33 = load(33);
    let v33_names: Vec<&str> = v33
        .database
        .entities
        .iter()
        .map(|e| e.table_name.as_str())
        .collect();
    for missing in ["local_music_alias", "lyrics_sync_offset", "podcast"] {
        assert!(
            !v33_names.contains(&missing),
            "{missing} must not be in v33"
        );
    }
    // The fourth view is absent from the v33 export too.
    let v33_views: Vec<&str> = v33
        .database
        .views
        .iter()
        .map(|v| v.view_name.as_str())
        .collect();
    assert!(!v33_views.contains(&"library_song_artist_map"));
    assert_eq!(
        VIEWS.iter().map(|v| v.name).collect::<Vec<_>>(),
        vec![
            "library_song_artist_map",
            "sorted_song_artist_map",
            "sorted_song_album_map",
            "playlist_song_map_preview"
        ]
    );
}

#[test]
fn evolution_matches_exported_jsons() {
    let versions = EXPORTED_SCHEMA_VERSIONS;
    for (i, version) in versions.iter().enumerate() {
        if i == 0 {
            continue;
        }
        let prev = load(versions[i - 1]);
        let cur = load(*version);
        let prev_map = table_map(&prev);
        let cur_map = table_map(&cur);
        let mut added: Vec<&str> = cur_map
            .keys()
            .filter(|k| !prev_map.contains_key(*k))
            .copied()
            .collect();
        let mut removed: Vec<&str> = prev_map
            .keys()
            .filter(|k| !cur_map.contains_key(*k))
            .copied()
            .collect();
        let mut changed: Vec<&str> = cur_map
            .iter()
            .filter(|(name, e)| {
                prev_map.get(*name).is_some_and(|p| {
                    p.fields.iter().map(|f| &f.column_name).collect::<Vec<_>>()
                        != e.fields.iter().map(|f| &f.column_name).collect::<Vec<_>>()
                })
            })
            .map(|(name, _)| *name)
            .collect();
        added.sort();
        removed.sort();
        changed.sort();
        let entry = EVOLUTION.iter().find(|e| e.version == *version);
        match entry {
            Some(change) => {
                let (exp_added, exp_removed, exp_changed) =
                    (change.added, change.removed, change.changed);
                // Compare order-insensitively: JSON order is not canonical.
                let mut exp_added = exp_added.to_vec();
                let mut exp_removed = exp_removed.to_vec();
                let mut exp_changed = exp_changed.to_vec();
                exp_added.sort();
                exp_removed.sort();
                exp_changed.sort();
                assert_eq!(
                    added.as_slice(),
                    exp_added.as_slice(),
                    "added tables at v{version}"
                );
                assert_eq!(
                    removed.as_slice(),
                    exp_removed.as_slice(),
                    "removed tables at v{version}"
                );
                assert_eq!(
                    changed.as_slice(),
                    exp_changed.as_slice(),
                    "changed tables at v{version}"
                );
            }
            None => {
                assert!(added.is_empty() && removed.is_empty() && changed.is_empty(),
                    "v{version} has no EVOLUTION entry but the JSONs changed: +{added:?} -{removed:?} ~{changed:?}");
            }
        }
    }
}

#[test]
fn entity_structs_roundtrip_json() {
    let song = SongEntity {
        id: "abc".to_string(),
        title: "Test".to_string(),
        title_override: false,
        duration: 200,
        thumbnail_url: None,
        album_id: None,
        album_name: None,
        album_artist: None,
        track_number: None,
        disc_number: None,
        explicit: false,
        year: None,
        date: None,
        date_modified: None,
        liked: false,
        liked_date: None,
        total_play_time: 0,
        in_library: None,
        date_download: None,
        is_music_video: false,
        is_podcast: false,
        is_local: false,
    };
    let json = serde_json::to_string(&song).expect("song serializes");
    let back: SongEntity = serde_json::from_str(&json).expect("song deserializes");
    assert_eq!(song, back);

    let format = FormatEntity {
        id: "abc".to_string(),
        itag: 140,
        mime_type: "audio/mp4".to_string(),
        codecs: "mp4a.40.2".to_string(),
        bitrate: 128_000,
        sample_rate: Some(44_100),
        content_length: 1_000_000,
        loudness_db: Some(-8.5),
        perceptual_loudness_db: None,
        playback_url: None,
        source_name: None,
        source_id: None,
        stream_variant: None,
    };
    let json = serde_json::to_string(&format).expect("format serializes");
    let back: FormatEntity = serde_json::from_str(&json).expect("format deserializes");
    assert_eq!(format, back);
}
