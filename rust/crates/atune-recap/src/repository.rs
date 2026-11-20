//! `RecapRepository` — port of `RecapRepository.kt` minus everything
//! that touches the player.
//!
//! Ported: `load(start, end)` (all seven DAO calls in one transaction)
//! and the `song`/`artist`/`album` lookups the actions use.
//! Not ported: `attach`/`detach`/`releaseMute`/`toggleMute`/`playback`
//! /`play`/`startSoundtrack` (they drive `PlayerConnection` / Media3)
//! and `changes()` (the Room invalidation `Flow` — the shell re-runs
//! [`crate::observe::compute_recap`] when the data changes).
//!
//! `load` keeps Kotlin's end rule verbatim (`RecapRepository.kt:88`):
//! `until = end.toInstant(UTC).toEpochMilli() + (if end.nano % 1_000_000
//! == 0 then 0 else 1)` — an end with sub-millisecond nanos is rounded
//! *up* to the next millisecond, so an event stamped exactly at `now`
//! (millisecond precision) is still inside the window.

use crate::dao;
use crate::models::RecapSnapshot;
use atune_core::{AtuneError, Result};
use atune_store::entities::{AlbumEntity, ArtistEntity, SongEntity};
use atune_store::Store;
use chrono::{NaiveDateTime, Timelike};
use rusqlite::{params, OptionalExtension};

fn db_err(e: rusqlite::Error) -> AtuneError {
    AtuneError::Database(e.to_string())
}

fn bool_col(row: &rusqlite::Row<'_>, name: &str) -> rusqlite::Result<bool> {
    row.get::<_, i64>(name).map(|v| v != 0)
}

fn song_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<SongEntity> {
    Ok(SongEntity {
        id: row.get("id")?,
        title: row.get("title")?,
        title_override: bool_col(row, "titleOverride")?,
        duration: row.get("duration")?,
        thumbnail_url: row.get("thumbnailUrl")?,
        album_id: row.get("albumId")?,
        album_name: row.get("albumName")?,
        album_artist: row.get("albumArtist")?,
        track_number: row.get("trackNumber")?,
        disc_number: row.get("discNumber")?,
        explicit: bool_col(row, "explicit")?,
        year: row.get("year")?,
        date: row.get("date")?,
        date_modified: row.get("dateModified")?,
        liked: bool_col(row, "liked")?,
        liked_date: row.get("likedDate")?,
        total_play_time: row.get("totalPlayTime")?,
        in_library: row.get("inLibrary")?,
        date_download: row.get("dateDownload")?,
        is_music_video: bool_col(row, "isMusicVideo")?,
        is_podcast: bool_col(row, "isPodcast")?,
        is_local: bool_col(row, "isLocal")?,
    })
}

fn artist_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ArtistEntity> {
    Ok(ArtistEntity {
        id: row.get("id")?,
        name: row.get("name")?,
        thumbnail_url: row.get("thumbnailUrl")?,
        channel_id: row.get("channelId")?,
        last_update_time: row.get("lastUpdateTime")?,
        bookmarked_at: row.get("bookmarkedAt")?,
        blocked_at: row.get("blockedAt")?,
        is_local: bool_col(row, "isLocal")?,
    })
}

fn album_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<AlbumEntity> {
    Ok(AlbumEntity {
        id: row.get("id")?,
        playlist_id: row.get("playlistId")?,
        title: row.get("title")?,
        year: row.get("year")?,
        thumbnail_url: row.get("thumbnailUrl")?,
        theme_color: row.get("themeColor")?,
        song_count: row.get("songCount")?,
        duration: row.get("duration")?,
        explicit: bool_col(row, "explicit")?,
        last_update_time: row.get("lastUpdateTime")?,
        bookmarked_at: row.get("bookmarkedAt")?,
        liked_date: row.get("likedDate")?,
        in_library: row.get("inLibrary")?,
        is_local: bool_col(row, "isLocal")?,
    })
}

pub struct RecapRepository<'a> {
    store: &'a Store,
}

impl<'a> RecapRepository<'a> {
    pub fn new(store: &'a Store) -> Self {
        Self { store }
    }

    /// Load the recap snapshot for `[start, end)` — naive datetimes,
    /// interpreted as UTC exactly like Kotlin's
    /// `start.toInstant(ZoneOffset.UTC)` (see the crate docs).
    ///
    /// # Errors
    ///
    /// Returns `AtuneError::Database` when the transaction or any query
    /// fails.
    pub fn load(&self, start: NaiveDateTime, end: NaiveDateTime) -> Result<RecapSnapshot> {
        let from = start.and_utc().timestamp_millis();
        let until = end.and_utc().timestamp_millis()
            + if end.nanosecond().is_multiple_of(1_000_000) {
                0
            } else {
                1
            };
        let conn = self.store.conn();
        conn.execute_batch("BEGIN").map_err(db_err)?;
        let result = (|| {
            Ok(RecapSnapshot {
                first_timestamp: dao::first_timestamp(conn)?,
                totals: dao::totals(conn, from, until)?,
                songs: dao::songs(conn, from, until)?,
                artists: dao::artists(conn, from, until)?,
                albums: dao::albums(conn, from, until)?,
                day_hours: dao::day_hours(conn, from, until)?,
                monthly_artists: dao::monthly_artists(conn, from, until)?,
            })
        })();
        match result {
            Ok(snapshot) => {
                conn.execute_batch("COMMIT").map_err(db_err)?;
                Ok(snapshot)
            }
            Err(e) => {
                let _ = conn.execute_batch("ROLLBACK");
                Err(e)
            }
        }
    }

    /// `RecapRepository.songs`: the songs for `ids`, in the given order,
    /// silently dropping ids that are not in the database (Kotlin's
    /// `mapNotNull { database.song(it).first() }`).
    ///
    /// # Errors
    ///
    /// Returns `AtuneError::Database` when a lookup fails.
    pub fn songs(&self, ids: &[String]) -> Result<Vec<SongEntity>> {
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(song) = self.song(id)? {
                out.push(song);
            }
        }
        Ok(out)
    }

    /// `DatabaseDao.song`: `SELECT * FROM song WHERE id = :songId`.
    ///
    /// # Errors
    ///
    /// Returns `AtuneError::Database` when the lookup fails.
    pub fn song(&self, id: &str) -> Result<Option<SongEntity>> {
        self.store
            .conn()
            .query_row("SELECT * FROM song WHERE id = ?1", params![id], song_row)
            .optional()
            .map_err(db_err)
    }

    /// Whether any artist of this song is blocked (`blockedAt IS NOT
    /// NULL`) — the filter `RecapActionsUseCase.eligibleSongs` applies.
    ///
    /// # Errors
    ///
    /// Returns `AtuneError::Database` when the lookup fails.
    pub fn song_has_blocked_artist(&self, id: &str) -> Result<bool> {
        let blocked: i64 = self
            .store
            .conn()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM song_artist_map m \
                 JOIN artist a ON a.id = m.artistId \
                 WHERE m.songId = ?1 AND a.blockedAt IS NOT NULL)",
                params![id],
                |row| row.get(0),
            )
            .map_err(db_err)?;
        Ok(blocked != 0)
    }

    /// `DatabaseDao.artist`, including the `local_music_alias` resolution
    /// (`COALESCE(targetId, id)` for `kind = 'artist'`).
    ///
    /// # Errors
    ///
    /// Returns `AtuneError::Database` when the lookup fails.
    pub fn artist(&self, id: &str) -> Result<Option<ArtistEntity>> {
        self.store
            .conn()
            .query_row(
                "SELECT * FROM artist WHERE id = COALESCE( \
                 (SELECT targetId FROM local_music_alias \
                  WHERE sourceId = ?1 AND kind = 'artist'), ?1)",
                params![id],
                artist_row,
            )
            .optional()
            .map_err(db_err)
    }

    /// `DatabaseDao.album`, including the `local_music_alias` resolution
    /// (`COALESCE(targetId, id)` for `kind = 'album'`).
    ///
    /// # Errors
    ///
    /// Returns `AtuneError::Database` when the lookup fails.
    pub fn album(&self, id: &str) -> Result<Option<AlbumEntity>> {
        self.store
            .conn()
            .query_row(
                "SELECT * FROM album WHERE id = COALESCE( \
                 (SELECT targetId FROM local_music_alias \
                  WHERE sourceId = ?1 AND kind = 'album'), ?1)",
                params![id],
                album_row,
            )
            .optional()
            .map_err(db_err)
    }
}
