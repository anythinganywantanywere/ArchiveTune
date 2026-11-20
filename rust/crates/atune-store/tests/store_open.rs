//! M3 acceptance tests: open real Room databases (built from the exported
//! schema JSONs in `fixtures/room/`) and migrate them to v41 without
//! data loss. Fixtures are the exact `createSql` Room exported.
#![allow(clippy::expect_used, clippy::indexing_slicing, clippy::panic)]
// Tests may expect/panic; production code must not (AGENT.md §6).
use atune_store::schema::{CURRENT_VERSION, EXPORTED_SCHEMA_VERSIONS, TABLES};
use atune_store::Store;
use rusqlite::Connection;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn tmp_path(tag: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "atune-store-test-{tag}-{n}-{}.db",
        std::process::id()
    ))
}

fn fixture_path(version: u32) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../fixtures/room")
        .join(format!("{version}.json"))
}

/// Build a legacy DB file from the exported schema JSON of `version`,
/// exactly as Room created it (tables + indices + views + room_master_table).
fn build_legacy_db(version: u32, path: &std::path::Path) {
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(fixture_path(version)).expect("fixture"))
            .expect("fixture json");
    let db = json["database"].clone();
    let conn = Connection::open(path).expect("open legacy db");
    conn.execute_batch("PRAGMA foreign_keys = OFF")
        .expect("pragmas");
    for setup in db["setupQueries"].as_array().expect("setupQueries") {
        conn.execute_batch(setup.as_str().expect("setup sql"))
            .expect("setup");
    }
    for entity in db["entities"].as_array().expect("entities") {
        let name = entity["tableName"].as_str().expect("tableName");
        let sql = entity["createSql"]
            .as_str()
            .expect("createSql")
            .replace("${TABLE_NAME}", name);
        conn.execute_batch(&sql).expect("create table");
        for index in entity
            .get("indices")
            .and_then(|v| v.as_array())
            .unwrap_or(&vec![])
        {
            let sql = index["createSql"]
                .as_str()
                .expect("index sql")
                .replace("${TABLE_NAME}", name);
            conn.execute_batch(&sql).expect("create index");
        }
    }
    for view in db["views"].as_array().expect("views") {
        let name = view["viewName"].as_str().expect("viewName");
        let sql = view["createSql"]
            .as_str()
            .expect("view sql")
            .replace("${VIEW_NAME}", name);
        conn.execute_batch(&sql).expect("create view");
    }
    conn.execute_batch(&format!("PRAGMA user_version = {version}"))
        .expect("set version");
}

fn query_string(conn: &Connection, sql: &str) -> String {
    conn.query_row(sql, [], |row| row.get::<_, String>(0))
        .expect("query string")
}

fn query_i64(conn: &Connection, sql: &str) -> i64 {
    conn.query_row(sql, [], |row| row.get::<_, i64>(0))
        .expect("query i64")
}

fn view_names(conn: &Connection) -> Vec<String> {
    let mut stmt = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'view' ORDER BY name")
        .expect("prepare views");
    stmt.query_map([], |row| row.get::<_, String>(0))
        .expect("query views")
        .map(|r| r.expect("view row"))
        .collect()
}

fn index_exists(conn: &Connection, name: &str) -> bool {
    conn.query_row(
        "SELECT 1 FROM sqlite_master WHERE type = 'index' AND name = ?1",
        [name],
        |_| Ok(true),
    )
    .unwrap_or(false)
}

#[test]
fn fresh_db_creates_v41_schema() {
    let store = Store::open_in_memory().expect("open fresh");
    assert_eq!(store.user_version().expect("version"), CURRENT_VERSION);
    let mut names = store.table_names().expect("tables");
    names.sort();
    let mut expected: Vec<String> = TABLES.iter().map(|t| t.name.to_string()).collect();
    expected.sort();
    assert_eq!(names, expected);
    let views = view_names(store.conn());
    assert_eq!(views.len(), 4);
    assert!(views.contains(&"library_song_artist_map".to_string()));
    assert!(index_exists(store.conn(), "index_song_artist_map_songId"));
    assert!(index_exists(
        store.conn(),
        "index_local_music_alias_targetId"
    ));
    assert!(index_exists(store.conn(), "index_podcast_playlistId"));
    // No room_master_table: Room creates/verifies it on its own open.
    assert!(!index_exists(store.conn(), "room_master_table"));
    // Round-trip a song through the real connection.
    store
        .conn()
        .execute(
            "INSERT INTO song (id, title, duration, liked, totalPlayTime, isMusicVideo, isLocal) \
             VALUES ('s1', 'Bohemian Rhapsody', 355, 1, 0, 0, 0)",
            [],
        )
        .expect("insert song");
    assert_eq!(
        query_string(store.conn(), "SELECT title FROM song WHERE id = 's1'"),
        "Bohemian Rhapsody"
    );
    assert_eq!(
        query_i64(
            store.conn(),
            "SELECT titleOverride FROM song WHERE id = 's1'"
        ),
        0
    );
}

#[test]
fn v33_migrates_with_data_preserved() {
    let path = tmp_path("v33");
    build_legacy_db(33, &path);
    {
        let conn = Connection::open(&path).expect("open v33");
        conn.execute(
            "INSERT INTO song (id, title, duration, liked, totalPlayTime, isMusicVideo, isLocal) \
             VALUES ('s1', 'Bohemian Rhapsody', 355, 1, 12345, 0, 0)",
            [],
        )
        .expect("insert song");
        conn.execute(
            "INSERT INTO artist (id, name, lastUpdateTime, isLocal) VALUES ('a1', 'Queen', 0, 0)",
            [],
        )
        .expect("insert artist");
        conn.execute(
            "INSERT INTO playlist (id, name, isLocal) VALUES ('p1', 'Mix', 0)",
            [],
        )
        .expect("insert playlist");
    }
    let store = Store::open(&path).expect("open migrates v33");
    assert_eq!(store.user_version().expect("version"), CURRENT_VERSION);
    assert_eq!(
        query_string(store.conn(), "SELECT title FROM song WHERE id = 's1'"),
        "Bohemian Rhapsody"
    );
    assert_eq!(
        query_i64(
            store.conn(),
            "SELECT totalPlayTime FROM song WHERE id = 's1'"
        ),
        12345
    );
    assert_eq!(
        query_i64(
            store.conn(),
            "SELECT titleOverride FROM song WHERE id = 's1'"
        ),
        0
    );
    assert_eq!(
        query_i64(store.conn(), "SELECT isPodcast FROM song WHERE id = 's1'"),
        0
    );
    assert_eq!(
        query_string(store.conn(), "SELECT name FROM artist WHERE id = 'a1'"),
        "Queen"
    );
    // New tables + view exist; identity hash untouched (reconcile ignores it).
    assert!(store
        .table_names()
        .expect("tables")
        .contains(&"podcast".to_string()));
    assert!(store
        .table_names()
        .expect("tables")
        .contains(&"lyrics_sync_offset".to_string()));
    assert!(view_names(store.conn()).contains(&"library_song_artist_map".to_string()));
    assert_eq!(
        query_string(
            store.conn(),
            "SELECT identity_hash FROM room_master_table WHERE id = 42"
        ),
        "742f2985647ef4a39516e543e0d5ad09"
    );
    // Idempotent second open keeps data and version.
    drop(store);
    let store = Store::open(&path).expect("reopen");
    assert_eq!(store.user_version().expect("version"), CURRENT_VERSION);
    assert_eq!(
        query_string(store.conn(), "SELECT title FROM song WHERE id = 's1'"),
        "Bohemian Rhapsody"
    );
    std::fs::remove_file(&path).ok();
}

#[test]
fn v33_missing_column_is_rebuilt_with_data_preserved() {
    let path = tmp_path("v33-dropcol");
    build_legacy_db(33, &path);
    {
        let conn = Connection::open(&path).expect("open v33");
        conn.execute(
            "INSERT INTO song (id, title, duration, liked, totalPlayTime, isMusicVideo, isLocal) \
             VALUES ('s1', 'Bohemian Rhapsody', 355, 1, 12345, 0, 0)",
            [],
        )
        .expect("insert song");
        conn.execute_batch("ALTER TABLE song DROP COLUMN explicit")
            .expect("drop column");
    }
    let store = Store::open(&path).expect("open rebuilds");
    assert_eq!(store.user_version().expect("version"), CURRENT_VERSION);
    assert_eq!(
        query_string(store.conn(), "SELECT title FROM song WHERE id = 's1'"),
        "Bohemian Rhapsody"
    );
    // Rebuilt column back with its Room default.
    assert_eq!(
        query_i64(store.conn(), "SELECT explicit FROM song WHERE id = 's1'"),
        0
    );
    std::fs::remove_file(&path).ok();
}

#[test]
fn v1_migrates_with_id_remap() {
    let path = tmp_path("v1");
    build_legacy_db(1, &path);
    {
        let conn = Connection::open(&path).expect("open v1");
        conn.execute("INSERT INTO artist (id, name) VALUES (1, 'Queen')", [])
            .expect("insert artist");
        conn.execute(
            "INSERT INTO playlist (playlistId, name) VALUES (1, 'Mix')",
            [],
        )
        .expect("insert playlist");
        conn.execute(
            "INSERT INTO song (id, title, artistId, duration, liked, artworkType, isTrash, \
             download_state, create_date, modify_date) VALUES \
             ('v1song', 'Bohemian Rhapsody', 1, 355, 1, 0, 0, 0, 1700000000000, 1700000000000)",
            [],
        )
        .expect("insert song");
        conn.execute(
            "INSERT INTO playlist_song (id, playlistId, songId, idInPlaylist) VALUES (1, 1, 'v1song', 0)",
            [],
        )
        .expect("insert playlist_song");
    }
    let store = Store::open(&path).expect("open migrates v1");
    assert_eq!(store.user_version().expect("version"), CURRENT_VERSION);
    assert_eq!(
        query_string(store.conn(), "SELECT title FROM song WHERE id = 'v1song'"),
        "Bohemian Rhapsody"
    );
    // Kotlin hardcodes totalPlayTime = 0 in MIGRATION_1_2.
    assert_eq!(
        query_i64(
            store.conn(),
            "SELECT totalPlayTime FROM song WHERE id = 'v1song'"
        ),
        0
    );
    let artist_id = query_string(store.conn(), "SELECT id FROM artist");
    assert!(
        artist_id.starts_with("LA") && artist_id.len() == 10,
        "{artist_id}"
    );
    assert_eq!(
        query_string(store.conn(), "SELECT name FROM artist"),
        "Queen"
    );
    assert_eq!(
        query_string(store.conn(), "SELECT songId FROM song_artist_map"),
        "v1song"
    );
    assert_eq!(
        query_string(store.conn(), "SELECT artistId FROM song_artist_map"),
        artist_id
    );
    let playlist_id = query_string(store.conn(), "SELECT id FROM playlist");
    assert!(
        playlist_id.starts_with("LP") && playlist_id.len() == 10,
        "{playlist_id}"
    );
    assert_eq!(
        query_string(store.conn(), "SELECT playlistId FROM playlist_song_map"),
        playlist_id
    );
    std::fs::remove_file(&path).ok();
}

#[test]
fn downgrade_destroys_and_recreates() {
    let path = tmp_path("downgrade");
    {
        let store = Store::open(&path).expect("open fresh");
        store
            .conn()
            .execute(
                "INSERT INTO song (id, title, duration, liked, totalPlayTime, isMusicVideo, isLocal) \
                 VALUES ('s1', 'Bohemian Rhapsody', 355, 1, 0, 0, 0)",
                [],
            )
            .expect("insert song");
    }
    {
        let conn = Connection::open(&path).expect("open raw");
        conn.execute_batch("PRAGMA user_version = 99")
            .expect("set version 99");
    }
    let store = Store::open(&path).expect("open after downgrade");
    assert_eq!(store.user_version().expect("version"), CURRENT_VERSION);
    assert_eq!(query_i64(store.conn(), "SELECT COUNT(*) FROM song"), 0);
    std::fs::remove_file(&path).ok();
}

#[test]
fn duplicate_playlist_cleanup_on_open() {
    // Duplicates can only exist in a legacy DB: a fresh v41 DB already
    // carries the unique partial index on playlist.browseId (created by
    // onOpen), so the duplicate state is built into a v33 DB first.
    let path = tmp_path("dupes");
    build_legacy_db(33, &path);
    {
        let conn = Connection::open(&path).expect("open v33");
        for (id, title) in [("s1", "One"), ("s2", "Two"), ("s3", "Three")] {
            conn.execute(
                "INSERT INTO song (id, title, duration, liked, totalPlayTime, isMusicVideo, isLocal) \
                 VALUES (?1, ?2, 200, 0, 0, 0, 0)",
                [id, title],
            )
            .expect("insert song");
        }
        conn.execute(
            "INSERT INTO playlist (id, name, browseId) VALUES ('p1', 'Dup', 'B1')",
            [],
        )
        .expect("insert p1");
        conn.execute(
            "INSERT INTO playlist (id, name, browseId) VALUES ('p2', 'Dup', 'B1')",
            [],
        )
        .expect("insert p2");
        // p1 has 1 song, p2 has 2: the cleanup keeps p2.
        conn.execute(
            "INSERT INTO playlist_song_map (playlistId, songId, position) VALUES ('p1', 's1', 0)",
            [],
        )
        .expect("map p1");
        conn.execute(
            "INSERT INTO playlist_song_map (playlistId, songId, position) VALUES ('p2', 's1', 0)",
            [],
        )
        .expect("map p2 s1");
        conn.execute(
            "INSERT INTO playlist_song_map (playlistId, songId, position) VALUES ('p2', 's2', 1)",
            [],
        )
        .expect("map p2 s2");
    }
    let store = Store::open(&path).expect("open migrates + cleans up");
    assert_eq!(query_i64(store.conn(), "SELECT COUNT(*) FROM playlist"), 1);
    assert_eq!(query_string(store.conn(), "SELECT id FROM playlist"), "p2");
    assert_eq!(
        query_i64(store.conn(), "SELECT COUNT(*) FROM playlist_song_map"),
        2
    );
    std::fs::remove_file(&path).ok();
}

#[test]
fn every_exported_version_opens_to_v41() {
    for version in EXPORTED_SCHEMA_VERSIONS {
        let path = tmp_path(&format!("v{version}"));
        build_legacy_db(*version, &path);
        let store = Store::open(&path).unwrap_or_else(|e| panic!("open v{version}: {e}"));
        assert_eq!(
            store.user_version().expect("version"),
            CURRENT_VERSION,
            "v{version} did not reach v41"
        );
        for table in TABLES {
            assert!(
                store
                    .table_names()
                    .expect("tables")
                    .contains(&table.name.to_string()),
                "v{version}: missing table {}",
                table.name
            );
        }
        assert_eq!(view_names(store.conn()).len(), 4, "v{version}: views");
        drop(store);
        std::fs::remove_file(&path).ok();
    }
}
