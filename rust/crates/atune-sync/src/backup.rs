//! Backup archive inspection — the read side of
//! `app/.../backup/BackupArchiveRepository.kt` — plus the database
//! restore side (`PendingDatabaseRestore` +
//! `BackupRestoreViewModel.restore`'s entry filter).
//!
//! A backup is a ZIP: `settings.xml` (Android SharedPreferences XML,
//! present when SETTINGS was selected), `settings.preferences_pb`
//! (DataStore), `modules.json` (present when SETTINGS was selected —
//! `ModuleRepository.BACKUP_ENTRY`), the Room database files (present
//! when LIBRARY was selected), and downloaded files (DOWNLOADS).
//!
//! The database restore is two-phase, like Kotlin: `validate` +
//! `commit` stage the extracted `song.db` as `<live>.restore`
//! (validated: version in range, `quick_check` clean, journal
//! switched to DELETE, fsynced); `install_pending_restore` — run at
//! startup before the store opens — deletes the sidecars and swaps
//! the pending file into place. The staged database is *not*
//! migrated here: the store's own open migrates it to
//! `CURRENT_VERSION` (41) on first use, exactly like Room does.

use std::fs;
use std::path::Path;

use atune_core::zip::ZipArchive;
use atune_core::{AtuneError, Result};

pub const SETTINGS_XML_FILENAME: &str = "settings.xml";
pub const SETTINGS_FILENAME: &str = "settings.preferences_pb";
pub const MODULES_BACKUP_ENTRY: &str = "modules.json";
pub const DATABASE_FILENAME: &str = "song.db";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupCategories {
    pub settings: bool,
    pub modules: bool,
    pub library: bool,
    pub downloads: bool,
}

pub struct BackupArchive {
    pub entries: Vec<String>,
    pub categories: BackupCategories,
}

impl BackupArchive {
    /// Inspect a backup archive's entries.
    ///
    /// # Errors
    /// Returns `AtuneError::Parse` on a malformed archive.
    pub fn inspect(bytes: &[u8]) -> Result<Self> {
        let archive = ZipArchive::open(bytes)?;
        let entries = archive
            .names()
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>();
        let categories = BackupCategories {
            settings: entries.iter().any(|n| n == SETTINGS_XML_FILENAME),
            modules: entries.iter().any(|n| n == MODULES_BACKUP_ENTRY),
            library: entries.iter().any(|n| {
                n.ends_with(".db")
                    || n.ends_with(".db-wal")
                    || n.ends_with(".db-shm")
                    || n == "InternalDatabase"
            }),
            downloads: entries.iter().any(|n| n.starts_with("downloads/")),
        };
        Ok(Self {
            entries,
            categories,
        })
    }

    /// Read the raw `settings.xml` text, if the archive has one.
    ///
    /// # Errors
    /// Returns `AtuneError::Parse` when the entry is absent or not UTF-8.
    pub fn settings_xml(bytes: &[u8]) -> Result<Option<String>> {
        let archive = ZipArchive::open(bytes)?;
        if archive.get(SETTINGS_XML_FILENAME).is_none() {
            return Ok(None);
        }
        let raw = archive.read(SETTINGS_XML_FILENAME)?;
        let text = String::from_utf8(raw).map_err(|e| AtuneError::Parse {
            context: "backup",
            message: e.to_string(),
        })?;
        Ok(Some(text))
    }

    /// Read the raw `modules.json` text, if the archive has one.
    ///
    /// # Errors
    /// Returns `AtuneError::Parse` when the entry is absent or not UTF-8.
    pub fn modules_json(bytes: &[u8]) -> Result<Option<String>> {
        let archive = ZipArchive::open(bytes)?;
        if archive.get(MODULES_BACKUP_ENTRY).is_none() {
            return Ok(None);
        }
        let raw = archive.read(MODULES_BACKUP_ENTRY)?;
        let text = String::from_utf8(raw).map_err(|e| AtuneError::Parse {
            context: "backup",
            message: e.to_string(),
        })?;
        Ok(Some(text))
    }
}

/// The entry filter from `BackupRestoreViewModel.restore`: which
/// archive entries a restore with the given categories touches.
/// Settings restores `settings.xml`, `settings.preferences_pb`, and
/// `modules.json`; library restores `song.db` and its `-wal` /
/// `-journal` sidecars. Anything else (downloads, unknown entries)
/// is left alone by this filter.
#[must_use]
pub fn select_restore_entries(
    entry_names: &[String],
    include_settings: bool,
    include_library: bool,
) -> Vec<String> {
    entry_names
        .iter()
        .filter(|name| {
            (include_settings
                && (name.as_str() == SETTINGS_XML_FILENAME
                    || name.as_str() == SETTINGS_FILENAME
                    || name.as_str() == MODULES_BACKUP_ENTRY))
                || (include_library
                    && (name.as_str() == DATABASE_FILENAME
                        || name.as_str() == "song.db-wal"
                        || name.as_str() == "song.db-journal"))
        })
        .cloned()
        .collect()
}

fn database_error(message: impl Into<String>) -> AtuneError {
    AtuneError::Database(message.into())
}

/// `PendingDatabaseRestore.prepare`: validate a staged `song.db`
/// before it may replace the live database.
///
/// Checks, in order: the file exists; it opens as SQLite; its
/// `user_version` is in `1..=current_version` (Kotlin's
/// `1..currentVersion` range is inclusive, so a database already at
/// the current version is valid); `PRAGMA quick_check`
/// returns exactly one row, `"ok"`; `PRAGMA journal_mode = DELETE`
/// returns `"delete"`. The staged file is fsynced on success.
///
/// # Errors
/// `AtuneError::Database` on a missing, unreadable, out-of-range,
/// or corrupt database.
pub fn validate_staged_database(staged_db: &Path, current_version: u32) -> Result<()> {
    if !staged_db.is_file() {
        return Err(database_error("restore is missing the database file"));
    }
    let connection = rusqlite::Connection::open(staged_db)
        .map_err(|error| database_error(format!("cannot open staged database: {error}")))?;
    let version: i64 = connection
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(|error| database_error(format!("cannot read database version: {error}")))?;
    if version < 1 || version > i64::from(current_version) {
        return Err(database_error(format!(
            "restore database version {version} is not in 1..={current_version}"
        )));
    }
    let mut statement = connection
        .prepare("PRAGMA quick_check")
        .map_err(|error| database_error(format!("quick_check failed: {error}")))?;
    let rows: Vec<String> = statement
        .query_map([], |row| row.get(0))
        .map_err(|error| database_error(format!("quick_check failed: {error}")))?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|error| database_error(format!("quick_check failed: {error}")))?;
    if rows != ["ok"] {
        return Err(database_error(format!(
            "restore database failed quick_check: {}",
            rows.join(", ")
        )));
    }
    drop(statement);
    let journal_mode: String = connection
        .query_row("PRAGMA journal_mode = DELETE", [], |row| row.get(0))
        .map_err(|error| database_error(format!("cannot set journal mode: {error}")))?;
    if !journal_mode.eq_ignore_ascii_case("delete") {
        return Err(database_error(format!(
            "restore database journal mode is {journal_mode}, not delete"
        )));
    }
    drop(connection);
    fs::OpenOptions::new()
        .append(true)
        .open(staged_db)
        .and_then(|file| file.sync_all())
        .map_err(|error| database_error(format!("cannot sync staged database: {error}")))?;
    Ok(())
}

/// `PendingDatabaseRestore.commit`: atomically stage the validated
/// database as `<live>.restore`, replacing any previous pending
/// restore. The live database is untouched until
/// `install_pending_restore` runs.
///
/// # Errors
/// `AtuneError::Database` when the move fails.
pub fn commit_database_restore(staged_db: &Path, live_db_path: &Path) -> Result<()> {
    let pending = pending_restore_path(live_db_path);
    fs::rename(staged_db, &pending)
        .map_err(|error| database_error(format!("cannot stage database restore: {error}")))?;
    Ok(())
}

/// `PendingDatabaseRestore.install`: swap a pending restore into
/// place. Returns `false` when there is no pending restore. Deletes
/// the live database's `-wal` / `-shm` / `-journal` sidecars first,
/// then atomically moves the pending file over the live path.
///
/// # Errors
/// `AtuneError::Database` when a sidecar cannot be cleared or the
/// move fails.
pub fn install_pending_restore(live_db_path: &Path) -> Result<bool> {
    let pending = pending_restore_path(live_db_path);
    if !pending.exists() {
        return Ok(false);
    }
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut sidecar = live_db_path.as_os_str().to_owned();
        sidecar.push(suffix);
        let sidecar = std::path::PathBuf::from(sidecar);
        if sidecar.exists() && fs::remove_file(&sidecar).is_err() {
            return Err(database_error(format!(
                "failed to clear database sidecar {}",
                sidecar.display()
            )));
        }
    }
    fs::rename(&pending, live_db_path)
        .map_err(|error| database_error(format!("cannot install database restore: {error}")))?;
    Ok(true)
}

fn pending_restore_path(live_db_path: &Path) -> std::path::PathBuf {
    let mut name = live_db_path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| DATABASE_FILENAME.to_string());
    name.push_str(".restore");
    live_db_path.with_file_name(name)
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
    use atune_store::CURRENT_VERSION;

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("atune-restore-test-{name}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn make_db(path: &Path, version: i64) {
        let connection = rusqlite::Connection::open(path).unwrap();
        connection
            .execute_batch(&format!(
                "PRAGMA user_version = {version}; CREATE TABLE song (id TEXT PRIMARY KEY, title TEXT); INSERT INTO song VALUES ('s1', 'Test Song');"
            ))
            .unwrap();
        drop(connection);
    }

    #[test]
    fn select_restore_entries_filters_by_category() {
        let entries = [
            "settings.xml",
            "settings.preferences_pb",
            "modules.json",
            "song.db",
            "song.db-wal",
            "song.db-journal",
            "song.db-shm",
            "downloads/a.mp3",
        ]
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>();
        assert_eq!(
            select_restore_entries(&entries, true, false),
            vec!["settings.xml", "settings.preferences_pb", "modules.json"]
        );
        assert_eq!(
            select_restore_entries(&entries, false, true),
            vec!["song.db", "song.db-wal", "song.db-journal"]
        );
        assert!(select_restore_entries(&entries, false, false).is_empty());
    }

    #[test]
    fn database_restore_round_trip() {
        let dir = temp_dir("round-trip");
        let staged = dir.join("song.db");
        make_db(&staged, 33);
        validate_staged_database(&staged, CURRENT_VERSION).unwrap();
        let live = dir.join("live.db");
        // A live DB exists with sidecars; install must clear them.
        make_db(&live, 41);
        fs::write(dir.join("live.db-wal"), b"stale").unwrap();
        commit_database_restore(&staged, &live).unwrap();
        assert!(!staged.exists());
        assert!(dir.join("live.db.restore").exists());
        assert!(install_pending_restore(&live).unwrap());
        assert!(!dir.join("live.db-wal").exists());
        let connection = rusqlite::Connection::open(&live).unwrap();
        let version: i64 = connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, 33);
        let title: String = connection
            .query_row("SELECT title FROM song WHERE id = 's1'", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(title, "Test Song");
        assert!(!install_pending_restore(&live).unwrap());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn staged_database_validation_rejects_bad_versions() {
        let dir = temp_dir("bad-versions");
        for (name, version) in [("v0", 0), ("v99", 99)] {
            let path = dir.join(format!("{name}.db"));
            make_db(&path, version);
            assert!(
                validate_staged_database(&path, CURRENT_VERSION).is_err(),
                "{name} should be rejected"
            );
        }
        // Kotlin's `1..currentVersion` range is inclusive: a staged
        // database already at the current version is valid.
        let current = dir.join("v41.db");
        make_db(&current, 41);
        assert!(validate_staged_database(&current, CURRENT_VERSION).is_ok());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn staged_database_validation_rejects_garbage() {
        let dir = temp_dir("garbage");
        let path = dir.join("song.db");
        fs::write(&path, b"this is not a sqlite database at all").unwrap();
        assert!(validate_staged_database(&path, CURRENT_VERSION).is_err());
        assert!(validate_staged_database(&dir.join("missing.db"), CURRENT_VERSION).is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
