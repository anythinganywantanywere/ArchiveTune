//! The seven `RecapDao` queries — port of `RecapDao.kt`.
//!
//! The SQL is copied verbatim from Kotlin (only `:start`/`:end` become
//! rusqlite `?1`/`?2`), with one mechanical difference: in `songs` and
//! `albums` the `subtitle` and `artwork` columns are swapped in the
//! SELECT list, because Room maps by column name while the row mapping
//! here is positional (`id, title, subtitle, artwork, ms, plays`).
//! The returned rows are identical.
//!
//! - `EligibleMusic`: `s.isPodcast = 0 AND e.playTime > 0 AND NOT EXISTS
//!   (blocked artist via `song_artist_map`)`.
//! - `RecapPeriod`: `e.timestamp >= :start AND e.timestamp < :end AND
//!   EligibleMusic` — the window is **start-inclusive, end-exclusive**,
//!   in epoch millis.
//!
//! `strftime(..., 'unixepoch')` buckets days/hours/months in **UTC**.
//! `songs`/`artists`/`albums` order by `milliseconds DESC, plays DESC,
//! id ASC` and take the top 5; `monthlyArtists` is ordered by month
//! first, then the same ranking — the use case takes the first row per
//! month (`distinctBy { it.month }`).

use crate::models::{RecapDayHourRow, RecapMonthlyArtistRow, RecapRankedRow, RecapTotalsRow};
use atune_core::{AtuneError, Result};
use rusqlite::{params, Connection};

fn db_err(e: rusqlite::Error) -> AtuneError {
    AtuneError::Database(e.to_string())
}

const ELIGIBLE_MUSIC: &str = "s.isPodcast = 0 AND e.playTime > 0
    AND NOT EXISTS (
        SELECT 1 FROM song_artist_map blocked
        JOIN artist ON artist.id = blocked.artistId
        WHERE blocked.songId = s.id AND artist.blockedAt IS NOT NULL
    )";

/// `RecapDao.firstTimestamp`: earliest eligible event, or `None`.
/// # Errors
/// Returns `AtuneError::Database` when the query fails.
pub fn first_timestamp(conn: &Connection) -> Result<Option<i64>> {
    let sql = format!(
        "SELECT MIN(e.timestamp) FROM event e JOIN song s ON s.id = e.songId WHERE {ELIGIBLE_MUSIC}"
    );
    conn.query_row(&sql, [], |row| row.get::<_, Option<i64>>(0))
        .map_err(db_err)
}

/// `RecapDao.totals`: summed play time, play count, distinct tracks.
/// # Errors
/// Returns `AtuneError::Database` when the query fails.
pub fn totals(conn: &Connection, start: i64, end: i64) -> Result<RecapTotalsRow> {
    let sql = format!(
        "SELECT COALESCE(SUM(e.playTime), 0) AS milliseconds,
               COUNT(*) AS plays, COUNT(DISTINCT s.id) AS tracks
        FROM event e JOIN song s ON s.id = e.songId WHERE
        e.timestamp >= ?1 AND e.timestamp < ?2 AND {ELIGIBLE_MUSIC}"
    );
    conn.query_row(&sql, params![start, end], |row| {
        Ok(RecapTotalsRow {
            milliseconds: row.get(0)?,
            plays: row.get(1)?,
            tracks: row.get(2)?,
        })
    })
    .map_err(db_err)
}

fn ranked_rows(conn: &Connection, sql: &str, start: i64, end: i64) -> Result<Vec<RecapRankedRow>> {
    let mut stmt = conn.prepare(sql).map_err(db_err)?;
    let rows = stmt
        .query_map(params![start, end], |row| {
            Ok(RecapRankedRow {
                id: row.get(0)?,
                title: row.get(1)?,
                subtitle: row.get(2)?,
                artwork: row.get(3)?,
                milliseconds: row.get(4)?,
                plays: row.get(5)?,
            })
        })
        .map_err(db_err)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(db_err)?);
    }
    Ok(out)
}

/// `RecapDao.songs`: top 5 songs; subtitle is the `', '`-joined artist
/// names (`GROUP_CONCAT`), `''` when the song has no artists.
/// # Errors
/// Returns `AtuneError::Database` when the query fails.
pub fn songs(conn: &Connection, start: i64, end: i64) -> Result<Vec<RecapRankedRow>> {
    let sql = format!(
        "SELECT s.id, s.title,
               COALESCE((SELECT GROUP_CONCAT(artist.name, ', ')
                         FROM song_artist_map names JOIN artist ON artist.id = names.artistId
                         WHERE names.songId = s.id), '') AS subtitle,
               s.thumbnailUrl AS artwork,
               SUM(e.playTime) AS milliseconds, COUNT(*) AS plays
        FROM event e JOIN song s ON s.id = e.songId WHERE
        e.timestamp >= ?1 AND e.timestamp < ?2 AND {ELIGIBLE_MUSIC}
        GROUP BY s.id ORDER BY milliseconds DESC, plays DESC, s.id ASC LIMIT 5"
    );
    ranked_rows(conn, &sql, start, end)
}

/// `RecapDao.artists`: top 5 artists (one row per artist a song maps to).
/// # Errors
/// Returns `AtuneError::Database` when the query fails.
pub fn artists(conn: &Connection, start: i64, end: i64) -> Result<Vec<RecapRankedRow>> {
    let sql = format!(
        "SELECT a.id, a.name AS title, '' AS subtitle, a.thumbnailUrl AS artwork,
               SUM(e.playTime) AS milliseconds, COUNT(*) AS plays
        FROM event e JOIN song s ON s.id = e.songId
        JOIN song_artist_map map ON map.songId = s.id JOIN artist a ON a.id = map.artistId
        WHERE
        e.timestamp >= ?1 AND e.timestamp < ?2 AND {ELIGIBLE_MUSIC}
        GROUP BY a.id ORDER BY milliseconds DESC, plays DESC, a.id ASC LIMIT 5"
    );
    ranked_rows(conn, &sql, start, end)
}

/// `RecapDao.monthlyArtists`: per (month, artist) ranking, ordered by
/// month then the usual ranking. The use case keeps the first row per
/// month — the month's top artist.
/// # Errors
/// Returns `AtuneError::Database` when the query fails.
pub fn monthly_artists(
    conn: &Connection,
    start: i64,
    end: i64,
) -> Result<Vec<RecapMonthlyArtistRow>> {
    let sql = format!(
        "SELECT CAST(strftime('%m', e.timestamp / 1000, 'unixepoch') AS INTEGER) AS month,
               a.id, a.name AS title, a.thumbnailUrl AS artwork,
               SUM(e.playTime) AS milliseconds, COUNT(*) AS plays
        FROM event e JOIN song s ON s.id = e.songId
        JOIN song_artist_map map ON map.songId = s.id JOIN artist a ON a.id = map.artistId
        WHERE
        e.timestamp >= ?1 AND e.timestamp < ?2 AND {ELIGIBLE_MUSIC}
        GROUP BY month, a.id ORDER BY month, milliseconds DESC, plays DESC, a.id ASC"
    );
    let mut stmt = conn.prepare(&sql).map_err(db_err)?;
    let rows = stmt
        .query_map(params![start, end], |row| {
            Ok(RecapMonthlyArtistRow {
                month: row.get(0)?,
                id: row.get(1)?,
                title: row.get(2)?,
                artwork: row.get(3)?,
                milliseconds: row.get(4)?,
                plays: row.get(5)?,
            })
        })
        .map_err(db_err)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(db_err)?);
    }
    Ok(out)
}

/// `RecapDao.albums`: top 5 albums; albums with a blocked artist are
/// excluded by an extra `NOT EXISTS` (on top of the song-level one).
/// # Errors
/// Returns `AtuneError::Database` when the query fails.
pub fn albums(conn: &Connection, start: i64, end: i64) -> Result<Vec<RecapRankedRow>> {
    let sql = format!(
        "SELECT a.id, a.title,
               COALESCE((SELECT GROUP_CONCAT(artist.name, ', ')
                         FROM album_artist_map names JOIN artist ON artist.id = names.artistId
                         WHERE names.albumId = a.id), '') AS subtitle,
               a.thumbnailUrl AS artwork,
               SUM(e.playTime) AS milliseconds, COUNT(*) AS plays
        FROM event e JOIN song s ON s.id = e.songId
        JOIN song_album_map map ON map.songId = s.id JOIN album a ON a.id = map.albumId
        WHERE
        e.timestamp >= ?1 AND e.timestamp < ?2 AND {ELIGIBLE_MUSIC}
        AND NOT EXISTS (
            SELECT 1 FROM album_artist_map blocked JOIN artist ON artist.id = blocked.artistId
            WHERE blocked.albumId = a.id AND artist.blockedAt IS NOT NULL
        )
        GROUP BY a.id ORDER BY milliseconds DESC, plays DESC, a.id ASC LIMIT 5"
    );
    ranked_rows(conn, &sql, start, end)
}

/// `RecapDao.dayHours`: per (UTC day, hour) summed play time.
/// # Errors
/// Returns `AtuneError::Database` when the query fails.
pub fn day_hours(conn: &Connection, start: i64, end: i64) -> Result<Vec<RecapDayHourRow>> {
    let sql = format!(
        "SELECT strftime('%Y-%m-%d', e.timestamp / 1000, 'unixepoch') AS day,
               CAST(strftime('%H', e.timestamp / 1000, 'unixepoch') AS INTEGER) AS hour,
               SUM(e.playTime) AS milliseconds
        FROM event e JOIN song s ON s.id = e.songId WHERE
        e.timestamp >= ?1 AND e.timestamp < ?2 AND {ELIGIBLE_MUSIC}
        GROUP BY day, hour ORDER BY day, hour"
    );
    let mut stmt = conn.prepare(&sql).map_err(db_err)?;
    let rows = stmt
        .query_map(params![start, end], |row| {
            Ok(RecapDayHourRow {
                day: row.get(0)?,
                hour: row.get(1)?,
                milliseconds: row.get(2)?,
            })
        })
        .map_err(db_err)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(db_err)?);
    }
    Ok(out)
}
