//! Room schema inventory — port of `app/.../db/MusicDatabase.kt` +
//! `app/.../db/entities/` + the exported schema JSONs
//! (`fixtures/room/*.json`, copied from
//! `app/schemas/moe.rukamori.archivetune.db.InternalDatabase/`).
//!
//! Version facts (verified 2026-11-19):
//! - `CURRENT_VERSION` in `MusicDatabase.kt` is **41**; the last exported
//!   schema JSON is **v33** (27 files: 1–22, 25, 27, 29, 32, 33).
//!   Versions 34–41 have no JSON export — the entity sources at HEAD are
//!   the only record of them.
//! - Upgrades use a `UniversalMigration` (reconcile any old DB against an
//!   in-memory DB built from the current entities) plus
//!   `fallbackToDestructiveMigration()` — so there is no per-version
//!   SQL migration chain to port; the v41 table inventory below IS the
//!   migration target.
//! - 22 entities, 4 views at HEAD. 33.json has 19 entities / 3 views;
//!   the delta is documented in `entities.rs`.
//!
//! `Column` is (name, affinity, not_null). Affinities follow the JSON
//! `affinity` fields where present; new columns (post-v33) follow the
//! Kotlin field types (Boolean/Int/Long → INTEGER, Double → REAL).

pub const EXPORTED_SCHEMA_VERSIONS: &[u32] = &[
    1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 25, 27, 29, 32,
    33,
];

/// Last version with an exported schema JSON.
pub const LATEST_EXPORTED_VERSION: u32 = 33;

/// `MusicDatabase.CURRENT_VERSION` at HEAD.
pub const CURRENT_VERSION: u32 = 41;

/// Kept for the old test name; prefer `CURRENT_VERSION`.
pub const LATEST_SCHEMA_VERSION: u32 = CURRENT_VERSION;

/// Kept for the old test name; prefer `EXPORTED_SCHEMA_VERSIONS`.
pub const SCHEMA_VERSIONS: &[u32] = EXPORTED_SCHEMA_VERSIONS;

pub struct Column {
    pub name: &'static str,
    pub affinity: &'static str,
    pub not_null: bool,
}

pub struct TableDef {
    pub name: &'static str,
    pub columns: &'static [Column],
    pub primary_key: &'static [&'static str],
}

const fn col(name: &'static str, affinity: &'static str, not_null: bool) -> Column {
    Column {
        name,
        affinity,
        not_null,
    }
}

/// All 22 entity tables at HEAD (v41), in `InternalDatabase.entities` order.
pub const TABLES: &[TableDef] = &[
    TableDef {
        name: "song",
        columns: &[
            col("id", "TEXT", true),
            col("title", "TEXT", true),
            col("titleOverride", "INTEGER", true),
            col("duration", "INTEGER", true),
            col("thumbnailUrl", "TEXT", false),
            col("albumId", "TEXT", false),
            col("albumName", "TEXT", false),
            col("albumArtist", "TEXT", false),
            col("trackNumber", "INTEGER", false),
            col("discNumber", "INTEGER", false),
            col("explicit", "INTEGER", true),
            col("year", "INTEGER", false),
            col("date", "INTEGER", false),
            col("dateModified", "INTEGER", false),
            col("liked", "INTEGER", true),
            col("likedDate", "INTEGER", false),
            col("totalPlayTime", "INTEGER", true),
            col("inLibrary", "INTEGER", false),
            col("dateDownload", "INTEGER", false),
            col("isMusicVideo", "INTEGER", true),
            col("isPodcast", "INTEGER", true),
            col("isLocal", "INTEGER", true),
        ],
        primary_key: &["id"],
    },
    TableDef {
        name: "artist",
        columns: &[
            col("id", "TEXT", true),
            col("name", "TEXT", true),
            col("thumbnailUrl", "TEXT", false),
            col("channelId", "TEXT", false),
            col("lastUpdateTime", "INTEGER", true),
            col("bookmarkedAt", "INTEGER", false),
            col("blockedAt", "INTEGER", false),
            col("isLocal", "INTEGER", true),
        ],
        primary_key: &["id"],
    },
    TableDef {
        name: "album",
        columns: &[
            col("id", "TEXT", true),
            col("playlistId", "TEXT", false),
            col("title", "TEXT", true),
            col("year", "INTEGER", false),
            col("thumbnailUrl", "TEXT", false),
            col("themeColor", "INTEGER", false),
            col("songCount", "INTEGER", true),
            col("duration", "INTEGER", true),
            col("explicit", "INTEGER", true),
            col("lastUpdateTime", "INTEGER", true),
            col("bookmarkedAt", "INTEGER", false),
            col("likedDate", "INTEGER", false),
            col("inLibrary", "INTEGER", false),
            col("isLocal", "INTEGER", true),
        ],
        primary_key: &["id"],
    },
    TableDef {
        name: "playlist",
        columns: &[
            col("id", "TEXT", true),
            col("name", "TEXT", true),
            col("browseId", "TEXT", false),
            col("createdAt", "INTEGER", false),
            col("lastUpdateTime", "INTEGER", false),
            col("isEditable", "INTEGER", true),
            col("bookmarkedAt", "INTEGER", false),
            col("remoteSongCount", "INTEGER", false),
            col("playEndpointParams", "TEXT", false),
            col("thumbnailUrl", "TEXT", false),
            col("shuffleEndpointParams", "TEXT", false),
            col("radioEndpointParams", "TEXT", false),
            col("customOrder", "INTEGER", false),
            col("isLocal", "INTEGER", true),
            col("isAutoSync", "INTEGER", true),
            col("songSortType", "TEXT", false),
            col("songSortDescending", "INTEGER", false),
            col("isHidden", "INTEGER", true),
        ],
        primary_key: &["id"],
    },
    TableDef {
        name: "podcast",
        columns: &[
            col("browseId", "TEXT", true),
            col("playlistId", "TEXT", false),
            col("title", "TEXT", true),
            col("authorName", "TEXT", false),
            col("authorId", "TEXT", false),
            col("thumbnailUrl", "TEXT", false),
            col("localSavedAt", "INTEGER", false),
            col("remoteSavedAt", "INTEGER", false),
            col("lastUpdateTime", "INTEGER", true),
        ],
        primary_key: &["browseId"],
    },
    TableDef {
        name: "song_artist_map",
        columns: &[
            col("songId", "TEXT", true),
            col("artistId", "TEXT", true),
            col("position", "INTEGER", true),
        ],
        primary_key: &["songId", "artistId"],
    },
    TableDef {
        name: "song_album_map",
        columns: &[
            col("songId", "TEXT", true),
            col("albumId", "TEXT", true),
            col("index", "INTEGER", true),
        ],
        primary_key: &["songId", "albumId"],
    },
    TableDef {
        name: "album_artist_map",
        columns: &[
            col("albumId", "TEXT", true),
            col("artistId", "TEXT", true),
            col("order", "INTEGER", true),
        ],
        primary_key: &["albumId", "artistId"],
    },
    TableDef {
        name: "playlist_song_map",
        columns: &[
            col("id", "INTEGER", true),
            col("playlistId", "TEXT", true),
            col("songId", "TEXT", true),
            col("position", "INTEGER", true),
            col("setVideoId", "TEXT", false),
        ],
        primary_key: &["id"],
    },
    TableDef {
        name: "search_history",
        columns: &[col("id", "INTEGER", true), col("query", "TEXT", true)],
        primary_key: &["id"],
    },
    TableDef {
        name: "format",
        columns: &[
            col("id", "TEXT", true),
            col("itag", "INTEGER", true),
            col("mimeType", "TEXT", true),
            col("codecs", "TEXT", true),
            col("bitrate", "INTEGER", true),
            col("sampleRate", "INTEGER", false),
            col("contentLength", "INTEGER", true),
            col("loudnessDb", "REAL", false),
            col("perceptualLoudnessDb", "REAL", false),
            col("playbackUrl", "TEXT", false),
            col("sourceName", "TEXT", false),
            col("sourceId", "TEXT", false),
            col("streamVariant", "TEXT", false),
        ],
        primary_key: &["id"],
    },
    TableDef {
        name: "lyrics",
        columns: &[
            col("id", "TEXT", true),
            col("lyrics", "TEXT", true),
            col("source", "TEXT", true),
            col("updatedAt", "INTEGER", true),
            col("provider", "TEXT", false),
            col("providerUrl", "TEXT", false),
            col("providerAuthor", "TEXT", false),
            col("providerAuthorUrl", "TEXT", false),
        ],
        primary_key: &["id"],
    },
    TableDef {
        name: "local_music_alias",
        columns: &[
            col("sourceId", "TEXT", true),
            col("targetId", "TEXT", true),
            col("kind", "TEXT", true),
        ],
        primary_key: &["sourceId", "kind"],
    },
    TableDef {
        name: "event",
        columns: &[
            col("id", "INTEGER", true),
            col("songId", "TEXT", true),
            col("timestamp", "INTEGER", true),
            col("playTime", "INTEGER", true),
        ],
        primary_key: &["id"],
    },
    TableDef {
        name: "related_song_map",
        columns: &[
            col("id", "INTEGER", true),
            col("songId", "TEXT", true),
            col("relatedSongId", "TEXT", true),
        ],
        primary_key: &["id"],
    },
    TableDef {
        name: "set_video_id",
        columns: &[
            col("videoId", "TEXT", true),
            col("setVideoId", "TEXT", false),
        ],
        primary_key: &["videoId"],
    },
    TableDef {
        name: "playCount",
        columns: &[
            col("song", "TEXT", true),
            col("year", "INTEGER", true),
            col("month", "INTEGER", true),
            col("count", "INTEGER", true),
        ],
        primary_key: &["song", "year", "month"],
    },
    TableDef {
        name: "tag",
        columns: &[
            col("id", "TEXT", true),
            col("name", "TEXT", true),
            col("color", "TEXT", true),
            col("createdAt", "INTEGER", true),
        ],
        primary_key: &["id"],
    },
    TableDef {
        name: "playlist_tag_map",
        columns: &[
            col("playlistId", "TEXT", true),
            col("tagId", "TEXT", true),
            col("createdAt", "INTEGER", true),
        ],
        primary_key: &["playlistId", "tagId"],
    },
    TableDef {
        name: "library_top_mix",
        columns: &[
            col("id", "TEXT", true),
            col("title", "TEXT", true),
            col("description", "TEXT", true),
            col("position", "INTEGER", true),
            col("createdAt", "INTEGER", true),
        ],
        primary_key: &["id"],
    },
    TableDef {
        name: "library_top_mix_song_map",
        columns: &[
            col("mixId", "TEXT", true),
            col("songId", "TEXT", true),
            col("position", "INTEGER", true),
        ],
        primary_key: &["mixId", "position"],
    },
    TableDef {
        name: "lyrics_sync_offset",
        columns: &[
            col("songId", "TEXT", true),
            col("offsetMs", "INTEGER", true),
        ],
        primary_key: &["songId"],
    },
];

pub struct ViewDef {
    pub name: &'static str,
    pub sql: &'static str,
}

/// All 4 views at HEAD (`InternalDatabase.views` order). 33.json has only
/// the last three; `library_song_artist_map` is missing from the export.
pub const VIEWS: &[ViewDef] = &[
    ViewDef {
        name: "library_song_artist_map",
        sql: "SELECT songId, artistId FROM song_artist_map",
    },
    ViewDef {
        name: "sorted_song_artist_map",
        sql: "SELECT * FROM song_artist_map ORDER BY position",
    },
    ViewDef {
        name: "sorted_song_album_map",
        sql: "SELECT * FROM song_album_map ORDER BY `index`",
    },
    ViewDef {
        name: "playlist_song_map_preview",
        sql: "SELECT * FROM playlist_song_map WHERE position <= 3 ORDER BY position",
    },
];

/// One version step in the table evolution below.
pub struct VersionChange {
    pub version: u32,
    pub added: &'static [&'static str],
    pub removed: &'static [&'static str],
    pub changed: &'static [&'static str],
}

/// Table evolution across the exported versions, from the JSONs
/// (added / removed / column-changed tables per version). Versions with
/// no entry changed nothing. Verified by diffing all 27 JSONs.
pub const EVOLUTION: &[VersionChange] = &[
    VersionChange {
        version: 2,
        added: &[
            "album",
            "song_artist_map",
            "song_album_map",
            "album_artist_map",
            "playlist_song_map",
            "search_history",
        ],
        removed: &["playlist_song"],
        changed: &["song", "artist", "playlist"],
    },
    VersionChange {
        version: 3,
        added: &["format"],
        removed: &[],
        changed: &[],
    },
    VersionChange {
        version: 4,
        added: &["lyrics"],
        removed: &[],
        changed: &[],
    },
    VersionChange {
        version: 6,
        added: &[],
        removed: &[],
        changed: &["song", "playlist"],
    },
    VersionChange {
        version: 7,
        added: &[],
        removed: &[],
        changed: &["song"],
    },
    VersionChange {
        version: 8,
        added: &["event"],
        removed: &[],
        changed: &["song"],
    },
    VersionChange {
        version: 9,
        added: &["related_song_map"],
        removed: &[],
        changed: &[],
    },
    VersionChange {
        version: 10,
        added: &[],
        removed: &["download"],
        changed: &[],
    },
    VersionChange {
        version: 11,
        added: &[],
        removed: &[],
        changed: &["song", "artist"],
    },
    VersionChange {
        version: 12,
        added: &[],
        removed: &[],
        changed: &["album"],
    },
    VersionChange {
        version: 14,
        added: &[],
        removed: &[],
        changed: &["playlist"],
    },
    VersionChange {
        version: 15,
        added: &[],
        removed: &[],
        changed: &["song"],
    },
    VersionChange {
        version: 16,
        added: &["set_video_id"],
        removed: &[],
        changed: &["song", "artist", "album", "playlist", "playlist_song_map"],
    },
    VersionChange {
        version: 17,
        added: &[],
        removed: &[],
        changed: &["song", "album", "playlist", "format"],
    },
    VersionChange {
        version: 18,
        added: &["playCount"],
        removed: &[],
        changed: &[],
    },
    VersionChange {
        version: 19,
        added: &[],
        removed: &[],
        changed: &["song"],
    },
    VersionChange {
        version: 20,
        added: &[],
        removed: &[],
        changed: &["album"],
    },
    VersionChange {
        version: 21,
        added: &[],
        removed: &[],
        changed: &["song", "artist", "album", "playlist"],
    },
    VersionChange {
        version: 22,
        added: &[],
        removed: &[],
        changed: &["playlist"],
    },
    VersionChange {
        version: 25,
        added: &["tag", "playlist_tag_map"],
        removed: &[],
        changed: &["playlist", "format"],
    },
    VersionChange {
        version: 27,
        added: &[],
        removed: &[],
        changed: &["playlist"],
    },
    VersionChange {
        version: 29,
        added: &[],
        removed: &[],
        changed: &["playlist", "lyrics"],
    },
    VersionChange {
        version: 32,
        added: &["library_top_mix", "library_top_mix_song_map"],
        removed: &[],
        changed: &["artist", "playlist"],
    },
    VersionChange {
        version: 33,
        added: &[],
        removed: &[],
        changed: &["song"],
    },
];
