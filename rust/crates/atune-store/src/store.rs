//! Open a real Room database and migrate it — port of
//! `InternalDatabase.newInstance`, `SchemaTools` (`reconcileDatabase`,
//! `ensureTableSchema`, `repairDatabaseFile`), `MIGRATION_1_2`, and
//! `DatabaseCallback.onOpen` in `app/.../db/MusicDatabase.kt`.
//!
//! Behaviour, mirroring Kotlin:
//! - DB file `song.db`, `CURRENT_VERSION` = 41 (`schema::CURRENT_VERSION`).
//! - Fresh/empty file: create all v41 tables, indices, views.
//! - Version 1: `MIGRATION_1_2` (artist/playlist IDs are regenerated as
//!   `LA`/`LP` + 8 letters; song `totalPlayTime`/`downloadState` reset
//!   to 0, exactly like Kotlin), then reconcile to v41.
//! - Versions 2..=41: reconcile to v41 (the `UniversalMigration`:
//!   missing tables are created, mismatched tables are rebuilt via
//!   rename + `INSERT ... SELECT` preserving shared columns).
//! - Downgrade (version > 41), unknown version 0 with existing tables,
//!   or any migration failure: destructive recreate
//!   (`fallbackToDestructiveMigration[OnDowngrade]`).
//! - On open: duplicate-playlist cleanup + `index_playlist_browseId`
//!   (best effort, like Kotlin's try/catch).
//! - Same pragmas as Kotlin: WAL, `busy_timeout = 60000`,
//!   `synchronous = NORMAL`, `cache_size = -16000`,
//!   `temp_store = MEMORY`, `mmap_size = 268435456`.
//!
//! Known limits (documented, not silently papered over):
//! - `room_master_table` is never written. Room's identity hash cannot
//!   be reproduced without reimplementing Room's schema-hash algorithm;
//!   a DB created here and later opened by Kotlin goes through Kotlin's
//!   own `shouldResetDb` → `repairDatabaseFile` path, which recomputes
//!   and stores the hash. A Kotlin-created DB opened here keeps its
//!   hash untouched.
//! - Deliberate deviation, fixing a latent Kotlin bug: the table-rebuild
//!   path sets `PRAGMA legacy_alter_table = ON` around the rename, so
//!   foreign keys in other tables keep pointing at the original table
//!   name instead of being rewritten to `_old_<name>` (which would make
//!   every later FK-checked write fail with "no such table").
//! - No per-version AutoMigration specs are replayed: the reconcile
//!   reaches the same end state directly, which is exactly what
//!   `UniversalMigration` does in Kotlin.

use crate::schema::CURRENT_VERSION;
use crate::schema_sql::{
    ColumnDef, EXPECTED_COLUMNS, EXPECTED_INDICES, EXPECTED_TABLES, EXPECTED_VIEWS,
};
use atune_core::{AtuneError, Result};
use rusqlite::{params, Connection};
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const IGNORED_TABLES: &[&str] = &["android_metadata", "room_master_table", "sqlite_sequence"];

fn db_err(e: rusqlite::Error) -> AtuneError {
    AtuneError::Database(e.to_string())
}

pub struct Store {
    conn: Connection,
}

/// One column as SQLite reports it via `PRAGMA table_info`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ActualColumn {
    cid: i64,
    name: String,
    affinity: String,
    not_null: bool,
    default: Option<String>,
}

fn normalize_type(ty: &str) -> String {
    ty.trim()
        .to_uppercase()
        .split(' ')
        .next()
        .unwrap_or("")
        .to_string()
}

fn default_literal(ty: &str) -> &'static str {
    let t = normalize_type(ty);
    if t.contains("INT") {
        "0"
    } else if t.contains("CHAR") || t.contains("CLOB") || t.contains("TEXT") {
        "''"
    } else if t.contains("BLOB") {
        "X''"
    } else if t.contains("REAL") || t.contains("FLOA") || t.contains("DOUB") {
        "0.0"
    } else {
        "NULL"
    }
}

/// `SchemaTools.schemaMismatch`: same column names, same normalized
/// type, same NOT NULL, same (trimmed) default. Primary keys and
/// foreign keys are deliberately NOT compared.
fn schema_mismatch(expected: &[ColumnDef], actual: &[ActualColumn]) -> bool {
    if expected.len() != actual.len() {
        return true;
    }
    let actual_map: HashMap<&str, &ActualColumn> =
        actual.iter().map(|c| (c.name.as_str(), c)).collect();
    for e in expected {
        let Some(a) = actual_map.get(e.name) else {
            return true;
        };
        if normalize_type(e.affinity) != normalize_type(&a.affinity) {
            return true;
        }
        if e.not_null != a.not_null {
            return true;
        }
        let ed = e.default.map(str::trim);
        let ad = a.default.as_deref().map(str::trim);
        if ed != ad {
            return true;
        }
    }
    false
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// `ArtistEntity.generateArtistId` / `PlaylistEntity.generatePlaylistId`:
/// `LA`/`LP` + 8 letters (`RandomStringUtils.next(8, true, false)`).
/// xorshift64* seeded from wall time + pid + a counter.
static ID_COUNTER: AtomicU64 = AtomicU64::new(0);

fn generate_id(prefix: &str) -> String {
    const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut state = (now_ms() as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (std::process::id() as u64).wrapping_mul(0x2545_F491_4F6C_DD1D)
        ^ ID_COUNTER.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
    if state == 0 {
        state = 0x2545_F491_4F6C_DD1D;
    }
    let mut out = String::with_capacity(prefix.len() + 8);
    out.push_str(prefix);
    for _ in 0..8 {
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        let v = state.wrapping_mul(0x2545_F491_4F6C_DD1D);
        let idx = (v % LETTERS.len() as u64) as usize;
        out.push(LETTERS.get(idx).copied().unwrap_or(b'a') as char);
    }
    out
}

/// v2 DDL from `MIGRATION_1_2` (exact SQL, `MusicDatabase.kt`).
const MIGRATION_1_2_DDL: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS `song` (`id` TEXT NOT NULL, `title` TEXT NOT NULL, `duration` INTEGER NOT NULL, `thumbnailUrl` TEXT, `albumId` TEXT, `albumName` TEXT, `liked` INTEGER NOT NULL, `totalPlayTime` INTEGER NOT NULL, `isTrash` INTEGER NOT NULL, `download_state` INTEGER NOT NULL, `create_date` INTEGER NOT NULL, `modify_date` INTEGER NOT NULL, PRIMARY KEY(`id`))",
    "CREATE TABLE IF NOT EXISTS `artist` (`id` TEXT NOT NULL, `name` TEXT NOT NULL, `thumbnailUrl` TEXT, `bannerUrl` TEXT, `description` TEXT, `createDate` INTEGER NOT NULL, `lastUpdateTime` INTEGER NOT NULL, PRIMARY KEY(`id`))",
    "CREATE TABLE IF NOT EXISTS `album` (`id` TEXT NOT NULL, `title` TEXT NOT NULL, `year` INTEGER, `thumbnailUrl` TEXT, `songCount` INTEGER NOT NULL, `duration` INTEGER NOT NULL, `createDate` INTEGER NOT NULL, `lastUpdateTime` INTEGER NOT NULL, PRIMARY KEY(`id`))",
    "CREATE TABLE IF NOT EXISTS `playlist` (`id` TEXT NOT NULL, `name` TEXT NOT NULL, `author` TEXT, `authorId` TEXT, `year` INTEGER, `thumbnailUrl` TEXT, `createDate` INTEGER NOT NULL, `lastUpdateTime` INTEGER NOT NULL, PRIMARY KEY(`id`))",
    "CREATE TABLE IF NOT EXISTS `song_artist_map` (`songId` TEXT NOT NULL, `artistId` TEXT NOT NULL, `position` INTEGER NOT NULL, PRIMARY KEY(`songId`, `artistId`), FOREIGN KEY(`songId`) REFERENCES `song`(`id`) ON UPDATE NO ACTION ON DELETE CASCADE, FOREIGN KEY(`artistId`) REFERENCES `artist`(`id`) ON UPDATE NO ACTION ON DELETE CASCADE)",
    "CREATE INDEX IF NOT EXISTS `index_song_artist_map_songId` ON `song_artist_map` (`songId`)",
    "CREATE INDEX IF NOT EXISTS `index_song_artist_map_artistId` ON `song_artist_map` (`artistId`)",
    "CREATE TABLE IF NOT EXISTS `song_album_map` (`songId` TEXT NOT NULL, `albumId` TEXT NOT NULL, `index` INTEGER, PRIMARY KEY(`songId`, `albumId`), FOREIGN KEY(`songId`) REFERENCES `song`(`id`) ON UPDATE NO ACTION ON DELETE CASCADE, FOREIGN KEY(`albumId`) REFERENCES `album`(`id`) ON UPDATE NO ACTION ON DELETE CASCADE)",
    "CREATE INDEX IF NOT EXISTS `index_song_album_map_songId` ON `song_album_map` (`songId`)",
    "CREATE INDEX IF NOT EXISTS `index_song_album_map_albumId` ON `song_album_map` (`albumId`)",
    "CREATE TABLE IF NOT EXISTS `album_artist_map` (`albumId` TEXT NOT NULL, `artistId` TEXT NOT NULL, `order` INTEGER NOT NULL, PRIMARY KEY(`albumId`, `artistId`), FOREIGN KEY(`albumId`) REFERENCES `album`(`id`) ON UPDATE NO ACTION ON DELETE CASCADE, FOREIGN KEY(`artistId`) REFERENCES `artist`(`id`) ON UPDATE NO ACTION ON DELETE CASCADE)",
    "CREATE INDEX IF NOT EXISTS `index_album_artist_map_albumId` ON `album_artist_map` (`albumId`)",
    "CREATE INDEX IF NOT EXISTS `index_album_artist_map_artistId` ON `album_artist_map` (`artistId`)",
    "CREATE TABLE IF NOT EXISTS `playlist_song_map` (`id` INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL, `playlistId` TEXT NOT NULL, `songId` TEXT NOT NULL, `position` INTEGER NOT NULL, FOREIGN KEY(`playlistId`) REFERENCES `playlist`(`id`) ON UPDATE NO ACTION ON DELETE CASCADE, FOREIGN KEY(`songId`) REFERENCES `song`(`id`) ON UPDATE NO ACTION ON DELETE CASCADE)",
    "CREATE INDEX IF NOT EXISTS `index_playlist_song_map_playlistId` ON `playlist_song_map` (`playlistId`)",
    "CREATE INDEX IF NOT EXISTS `index_playlist_song_map_songId` ON `playlist_song_map` (`songId`)",
    "CREATE TABLE IF NOT EXISTS `download` (`id` INTEGER NOT NULL, `songId` TEXT NOT NULL, PRIMARY KEY(`id`))",
    "CREATE TABLE IF NOT EXISTS `search_history` (`id` INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL, `query` TEXT NOT NULL)",
    "CREATE UNIQUE INDEX IF NOT EXISTS `index_search_history_query` ON `search_history` (`query`)",
    "CREATE VIEW `sorted_song_artist_map` AS SELECT * FROM song_artist_map ORDER BY position",
    "CREATE VIEW `playlist_song_map_preview` AS SELECT * FROM playlist_song_map WHERE position <= 3 ORDER BY position",
];

/// `DatabaseCallback`: duplicate-playlist cleanup (both DELETEs).
const CLEANUP_PLAYLIST_SONG_MAP: &str = "DELETE FROM playlist_song_map WHERE playlistId IN (
    SELECT p1.id FROM playlist p1
    WHERE p1.browseId IS NOT NULL
    AND EXISTS (
        SELECT 1 FROM playlist p2
        WHERE p2.browseId = p1.browseId
        AND p2.id != p1.id
        AND (
            (SELECT COUNT(*) FROM playlist_song_map WHERE playlistId = p2.id) >
            (SELECT COUNT(*) FROM playlist_song_map WHERE playlistId = p1.id)
            OR (
                (SELECT COUNT(*) FROM playlist_song_map WHERE playlistId = p2.id) =
                (SELECT COUNT(*) FROM playlist_song_map WHERE playlistId = p1.id)
                AND p2.rowid < p1.rowid
            )
        )
    )
)";

const CLEANUP_PLAYLIST: &str = "DELETE FROM playlist WHERE id IN (
    SELECT p1.id FROM playlist p1
    WHERE p1.browseId IS NOT NULL
    AND EXISTS (
        SELECT 1 FROM playlist p2
        WHERE p2.browseId = p1.browseId
        AND p2.id != p1.id
        AND (
            (SELECT COUNT(*) FROM playlist_song_map WHERE playlistId = p2.id) >
            (SELECT COUNT(*) FROM playlist_song_map WHERE playlistId = p1.id)
            OR (
                (SELECT COUNT(*) FROM playlist_song_map WHERE playlistId = p2.id) =
                (SELECT COUNT(*) FROM playlist_song_map WHERE playlistId = p1.id)
                AND p2.rowid < p1.rowid
            )
        )
    )
)";

impl Store {
    /// Open (or create) the database at `path` and migrate it to v41.
    ///
    /// # Errors
    ///
    /// Returns `AtuneError::Database` when the file cannot be opened or
    /// a destructive recreate also fails.
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path).map_err(db_err)?;
        Self::open_inner(conn)
    }

    /// Same as [`Store::open`] for an in-memory database (tests).
    ///
    /// # Errors
    ///
    /// Returns `AtuneError::Database` when the database cannot be opened.
    pub fn open_in_memory() -> Result<Self> {
        Self::open_inner(Connection::open_in_memory().map_err(db_err)?)
    }

    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    /// Current `PRAGMA user_version`.
    ///
    /// # Errors
    ///
    /// Returns `AtuneError::Database` when the pragma cannot be read.
    pub fn user_version(&self) -> Result<u32> {
        self.conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(db_err)
    }

    /// Names of all user tables (excludes `android_metadata`,
    /// `room_master_table`, `sqlite_sequence`).
    ///
    /// # Errors
    ///
    /// Returns `AtuneError::Database` when the schema cannot be read.
    pub fn table_names(&self) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .map_err(db_err)?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(db_err)?;
        let mut out = Vec::new();
        for row in rows {
            let name = row.map_err(db_err)?;
            if !IGNORED_TABLES.contains(&name.as_str()) {
                out.push(name);
            }
        }
        Ok(out)
    }

    fn open_inner(conn: Connection) -> Result<Self> {
        conn.execute_batch(
            "PRAGMA foreign_keys = OFF;
             PRAGMA busy_timeout = 60000;
             PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA cache_size = -16000;
             PRAGMA temp_store = MEMORY;
             PRAGMA mmap_size = 268435456;",
        )
        .map_err(db_err)?;
        let mut store = Self { conn };
        let version = store.user_version()?;
        let has_tables = !store.table_names()?.is_empty();
        let migrated: Result<()> = (|| {
            match (version, has_tables) {
                (0, false) => {
                    let tx = store.conn.transaction().map_err(db_err)?;
                    create_all(&tx)?;
                    set_version(&tx, CURRENT_VERSION)?;
                    tx.commit().map_err(db_err)?;
                    Ok(())
                }
                (0, true) | (42.., _) => {
                    // Unknown version 0 with tables, or downgrade:
                    // destructive recreate, like Room's fallback.
                    let tx = store.conn.transaction().map_err(db_err)?;
                    drop_all_user_objects(&tx)?;
                    create_all(&tx)?;
                    set_version(&tx, CURRENT_VERSION)?;
                    tx.commit().map_err(db_err)?;
                    Ok(())
                }
                (1, _) => {
                    let tx = store.conn.transaction().map_err(db_err)?;
                    migrate_1_2(&tx)?;
                    reconcile(&tx)?;
                    set_version(&tx, CURRENT_VERSION)?;
                    tx.commit().map_err(db_err)?;
                    Ok(())
                }
                (v, _) => {
                    // 2..=41: reconcile when behind, nothing when current.
                    if v < CURRENT_VERSION {
                        let tx = store.conn.transaction().map_err(db_err)?;
                        reconcile(&tx)?;
                        set_version(&tx, CURRENT_VERSION)?;
                        tx.commit().map_err(db_err)?;
                    }
                    Ok(())
                }
            }
        })();
        if let Err(e) = migrated {
            // `fallbackToDestructiveMigration`: one recreate attempt.
            let retry: Result<()> = (|| {
                let tx = store.conn.transaction().map_err(db_err)?;
                drop_all_user_objects(&tx)?;
                create_all(&tx)?;
                set_version(&tx, CURRENT_VERSION)?;
                tx.commit().map_err(db_err)?;
                Ok(())
            })();
            retry.map_err(|_| e)?;
        }
        store
            .conn
            .execute_batch("PRAGMA foreign_keys = ON;")
            .map_err(db_err)?;
        store.on_open_maintenance();
        Ok(store)
    }

    /// `DatabaseCallback.onOpen` maintenance; failures are swallowed
    /// exactly like Kotlin's try/catch around each step.
    fn on_open_maintenance(&self) {
        let _ = self.conn.execute_batch(CLEANUP_PLAYLIST_SONG_MAP);
        let _ = self.conn.execute_batch(CLEANUP_PLAYLIST);
        let _ = self.conn.execute_batch(
            "CREATE UNIQUE INDEX IF NOT EXISTS index_playlist_browseId \
             ON playlist (browseId) WHERE browseId IS NOT NULL",
        );
    }
}

fn set_version(tx: &rusqlite::Transaction<'_>, version: u32) -> Result<()> {
    tx.execute_batch(&format!("PRAGMA user_version = {version}"))
        .map_err(db_err)
}

fn table_exists(tx: &rusqlite::Transaction<'_>, name: &str) -> Result<bool> {
    tx.query_row(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
        params![name],
        |_| Ok(true),
    )
    .map(|_| true)
    .or_else(|e| match e {
        rusqlite::Error::QueryReturnedNoRows => Ok(false),
        other => Err(db_err(other)),
    })
}

fn read_columns(tx: &rusqlite::Transaction<'_>, table: &str) -> Result<Vec<ActualColumn>> {
    let mut stmt = tx
        .prepare(&format!("PRAGMA table_info(`{table}`)"))
        .map_err(db_err)?;
    let rows = stmt
        .query_map([], |row| {
            Ok(ActualColumn {
                cid: row.get(0)?,
                name: row.get(1)?,
                affinity: row.get(2)?,
                not_null: row.get::<_, i64>(3)? == 1,
                default: row.get(4)?,
            })
        })
        .map_err(db_err)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(db_err)?);
    }
    Ok(out)
}

fn expected_columns(table: &str) -> &'static [ColumnDef] {
    EXPECTED_COLUMNS
        .iter()
        .find(|(name, _)| *name == table)
        .map_or(&[], |(_, cols)| cols)
}

/// Table named by a `CREATE [UNIQUE] INDEX ... ON <table> (...)` statement.
fn index_table(sql: &str) -> Option<&str> {
    let after_on = sql.split(" ON `").nth(1)?;
    after_on.split('`').next()
}

fn create_all(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    for (_, sql) in EXPECTED_TABLES {
        tx.execute_batch(sql).map_err(db_err)?;
    }
    for sql in EXPECTED_INDICES {
        tx.execute_batch(sql).map_err(db_err)?;
    }
    for (_, sql) in EXPECTED_VIEWS {
        tx.execute_batch(sql).map_err(db_err)?;
    }
    Ok(())
}

fn drop_all_user_objects(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    let mut stmt = tx
        .prepare("SELECT type, name FROM sqlite_master WHERE sql IS NOT NULL")
        .map_err(db_err)?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(db_err)?;
    let mut objects = Vec::new();
    for row in rows {
        objects.push(row.map_err(db_err)?);
    }
    drop(stmt);
    for (ty, name) in objects {
        // Destructive recreate drops everything Room would drop,
        // including a stale room_master_table (Kotlin recreates it with
        // the current hash on its next open). sqlite_sequence is left
        // alone; AUTOINCREMENT tables recreate it as needed.
        if name == "android_metadata" || name == "sqlite_sequence" {
            continue;
        }
        let sql = match ty.as_str() {
            "table" => format!("DROP TABLE IF EXISTS `{name}`"),
            "view" => format!("DROP VIEW IF EXISTS `{name}`"),
            "trigger" => format!("DROP TRIGGER IF EXISTS `{name}`"),
            "index" => format!("DROP INDEX IF EXISTS `{name}`"),
            _ => continue,
        };
        tx.execute_batch(&sql).map_err(db_err)?;
    }
    Ok(())
}

fn drop_non_table_objects(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    let mut stmt = tx
        .prepare("SELECT type, name FROM sqlite_master WHERE sql IS NOT NULL")
        .map_err(db_err)?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(db_err)?;
    let mut objects = Vec::new();
    for row in rows {
        objects.push(row.map_err(db_err)?);
    }
    drop(stmt);
    for (ty, name) in objects {
        let sql = match ty.as_str() {
            "view" => format!("DROP VIEW IF EXISTS `{name}`"),
            "trigger" => format!("DROP TRIGGER IF EXISTS `{name}`"),
            "index" => format!("DROP INDEX IF EXISTS `{name}`"),
            _ => continue,
        };
        tx.execute_batch(&sql).map_err(db_err)?;
    }
    Ok(())
}

fn create_indices_for(tx: &rusqlite::Transaction<'_>, table: &str) -> Result<()> {
    for sql in EXPECTED_INDICES {
        if index_table(sql) == Some(table) {
            tx.execute_batch(sql).map_err(db_err)?;
        }
    }
    Ok(())
}

fn ensure_table_schema(tx: &rusqlite::Transaction<'_>, name: &str, sql: &str) -> Result<()> {
    let expected = expected_columns(name);
    if expected.is_empty() {
        return Ok(());
    }
    if !table_exists(tx, name)? {
        tx.execute_batch(sql).map_err(db_err)?;
        create_indices_for(tx, name)?;
        return Ok(());
    }
    let actual = read_columns(tx, name)?;
    if !schema_mismatch(expected, &actual) {
        create_indices_for(tx, name)?;
        return Ok(());
    }
    let old_table = format!("_old_{name}");
    // `ALTER TABLE RENAME` rewrites foreign-key references in *other*
    // tables to the new name — after the rebuild they would dangle at
    // `_old_<name>` and every DML with FK enforcement on would fail
    // with "no such table: main._old_<name>". `legacy_alter_table = ON`
    // keeps the references pointing at the original name, so the new
    // table (created right after) is what they resolve to. Kotlin does
    // NOT set this pragma, so its reconcile has the same latent hazard
    // whenever a parent table is rebuilt; the Rust port fixes it.
    tx.execute_batch("PRAGMA legacy_alter_table = ON")
        .map_err(db_err)?;
    tx.execute_batch(&format!("ALTER TABLE `{name}` RENAME TO `{old_table}`"))
        .map_err(db_err)?;
    tx.execute_batch("PRAGMA legacy_alter_table = OFF")
        .map_err(db_err)?;
    tx.execute_batch(sql).map_err(db_err)?;
    let actual_map: HashMap<&str, &ActualColumn> =
        actual.iter().map(|c| (c.name.as_str(), c)).collect();
    let mut insert_cols: Vec<String> = Vec::with_capacity(expected.len());
    let mut select_exprs: Vec<String> = Vec::with_capacity(expected.len());
    for col in expected {
        insert_cols.push(format!("`{}`", col.name));
        if actual_map.contains_key(col.name) {
            select_exprs.push(format!("`{}`", col.name));
        } else if let Some(default) = col.default {
            select_exprs.push(default.to_string());
        } else if col.not_null {
            select_exprs.push(default_literal(col.affinity).to_string());
        } else {
            select_exprs.push("NULL".to_string());
        }
    }
    tx.execute_batch(&format!(
        "INSERT INTO `{name}` ({}) SELECT {} FROM `{old_table}`",
        insert_cols.join(","),
        select_exprs.join(",")
    ))
    .map_err(db_err)?;
    tx.execute_batch(&format!("DROP TABLE `{old_table}`"))
        .map_err(db_err)?;
    create_indices_for(tx, name)?;
    if sql.to_uppercase().contains("AUTOINCREMENT") {
        let id_column = expected
            .iter()
            .find(|c| c.name.eq_ignore_ascii_case("id"))
            .map_or("id", |c| c.name);
        let _ = tx.execute_batch(&format!(
            "DELETE FROM sqlite_sequence WHERE name = '{name}'"
        ));
        let _ = tx.execute_batch(&format!(
            "INSERT INTO sqlite_sequence(name, seq) SELECT '{name}', IFNULL(MAX(`{id_column}`), 0) FROM `{name}`"
        ));
    }
    Ok(())
}

/// `SchemaTools.reconcileDatabase`: bring any old DB to the v41 schema.
fn reconcile(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    drop_non_table_objects(tx)?;
    for (name, sql) in EXPECTED_TABLES {
        ensure_table_schema(tx, name, sql)?;
    }
    for (_, sql) in EXPECTED_VIEWS {
        tx.execute_batch(sql).map_err(db_err)?;
    }
    Ok(())
}

/// `MIGRATION_1_2`: v1 (integer artist/playlist ids) -> v2 shape.
/// Reads the old rows first, drops the old tables, creates the v2
/// schema, then inserts with regenerated `LA`/`LP` ids — same order as
/// Kotlin (foreign keys stay OFF for the whole migration).
fn migrate_1_2(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    let now = now_ms();
    let mut artists: Vec<(i64, String)> = Vec::new();
    if table_exists(tx, "artist")? {
        let mut stmt = tx.prepare("SELECT id, name FROM artist").map_err(db_err)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(db_err)?;
        for row in rows {
            artists.push(row.map_err(db_err)?);
        }
    }
    let mut artist_map: HashMap<i64, String> = HashMap::new();
    for (old_id, _) in &artists {
        artist_map.insert(*old_id, generate_id("LA"));
    }

    let mut playlists: Vec<(i64, String)> = Vec::new();
    if table_exists(tx, "playlist")? {
        let mut stmt = tx
            .prepare("SELECT playlistId, name FROM playlist")
            .map_err(db_err)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(db_err)?;
        for row in rows {
            playlists.push(row.map_err(db_err)?);
        }
    }
    let mut playlist_map: HashMap<i64, String> = HashMap::new();
    for (old_id, _) in &playlists {
        playlist_map.insert(*old_id, generate_id("LP"));
    }

    // v1 song columns: 0 id, 1 title, 2 artistId, 3 duration, 4 liked,
    // 5 artworkType, 6 isTrash, 7 download_state, 8 create_date,
    // 9 modify_date. Kotlin hardcodes totalPlayTime = 0 and
    // downloadState = 0 here.
    let mut songs: Vec<(String, String, i64, i64, i64, i64)> = Vec::new();
    let mut song_artist_maps: Vec<(String, String)> = Vec::new();
    if table_exists(tx, "song")? {
        let mut stmt = tx
            .prepare(
                "SELECT id, title, artistId, duration, liked, create_date, modify_date FROM song",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, i64>(6)?,
                ))
            })
            .map_err(db_err)?;
        for row in rows {
            let (id, title, artist_id, duration, liked, create_date, modify_date) =
                row.map_err(db_err)?;
            songs.push((id.clone(), title, duration, liked, create_date, modify_date));
            if let Some(new_artist) = artist_map.get(&artist_id) {
                song_artist_maps.push((id, new_artist.clone()));
            }
        }
    }

    let mut playlist_song_maps: Vec<(String, String, i64)> = Vec::new();
    if table_exists(tx, "playlist_song")? {
        let mut stmt = tx
            .prepare("SELECT playlistId, songId, idInPlaylist FROM playlist_song")
            .map_err(db_err)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            })
            .map_err(db_err)?;
        for row in rows {
            let (playlist_id, song_id, position) = row.map_err(db_err)?;
            if let Some(new_playlist) = playlist_map.get(&playlist_id) {
                playlist_song_maps.push((new_playlist.clone(), song_id, position));
            }
        }
    }
    playlist_song_maps.sort_by_key(|(_, _, position)| *position);

    tx.execute_batch("DROP TABLE IF EXISTS song")
        .map_err(db_err)?;
    tx.execute_batch("DROP TABLE IF EXISTS artist")
        .map_err(db_err)?;
    tx.execute_batch("DROP TABLE IF EXISTS playlist")
        .map_err(db_err)?;
    tx.execute_batch("DROP TABLE IF EXISTS playlist_song")
        .map_err(db_err)?;
    for sql in MIGRATION_1_2_DDL {
        tx.execute_batch(sql).map_err(db_err)?;
    }

    for (song_id, artist_id) in &song_artist_maps {
        tx.execute(
            "INSERT INTO song_artist_map (songId, artistId, position) VALUES (?1, ?2, 0)",
            params![song_id, artist_id],
        )
        .map_err(db_err)?;
    }
    for (old_id, name) in &playlists {
        let Some(new_id) = playlist_map.get(old_id) else {
            continue;
        };
        tx.execute(
            "INSERT INTO playlist (id, name, createDate, lastUpdateTime) VALUES (?1, ?2, ?3, ?4)",
            params![new_id, name, now, now],
        )
        .map_err(db_err)?;
    }
    for (old_id, name) in &artists {
        let Some(new_id) = artist_map.get(old_id) else {
            continue;
        };
        tx.execute(
            "INSERT INTO artist (id, name, createDate, lastUpdateTime) VALUES (?1, ?2, ?3, ?4)",
            params![new_id, name, now, now],
        )
        .map_err(db_err)?;
    }
    for (id, title, duration, liked, create_date, modify_date) in &songs {
        tx.execute(
            "INSERT INTO song (id, title, duration, liked, totalPlayTime, isTrash, download_state, create_date, modify_date) VALUES (?1, ?2, ?3, ?4, 0, 0, 0, ?5, ?6)",
            params![id, title, duration, liked, create_date, modify_date],
        )
        .map_err(db_err)?;
    }
    for (playlist_id, song_id, position) in &playlist_song_maps {
        tx.execute(
            "INSERT INTO playlist_song_map (playlistId, songId, position) VALUES (?1, ?2, ?3)",
            params![playlist_id, song_id, position],
        )
        .map_err(db_err)?;
    }
    Ok(())
}
