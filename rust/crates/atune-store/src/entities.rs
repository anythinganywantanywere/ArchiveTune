//! Room entities at HEAD — port of `app/.../db/entities/`.
//!
//! Source of truth is the **entity Kotlin files**, not the exported schema
//! JSONs: `MusicDatabase.CURRENT_VERSION` is 41, but the last exported
//! JSON is v33 (`app/schemas/.../33.json`, commit 6caef1420). Versions
//! 34–41 have no JSON export. Deltas vs 33.json, verified 2026-11-19:
//! - new tables since v33: `local_music_alias`, `lyrics_sync_offset`,
//!   `podcast` (3 tables)
//! - new columns since v33: `song` +5 (`titleOverride`, `albumArtist`,
//!   `trackNumber`, `discNumber`, `isPodcast`), `format` +3
//!   (`sourceName`, `sourceId`, `streamVariant`), `lyrics` +4 (`provider`,
//!   `providerUrl`, `providerAuthor`, `providerAuthorUrl`)
//! - `playCount` is a plain `class`, not a `data class` — easy to miss
//!   when counting entities by annotation.
//!
//! Type mapping (Room `Converters.kt`): Kotlin `LocalDateTime` is stored
//! as INTEGER epoch-millis (UTC) → `i64` here (`Option<i64>` when
//! nullable); Kotlin `Boolean` → INTEGER 0/1 → `bool` here; `Int` → `i32`,
//! `Long` → `i64`, `Double` → `f64`. These structs are the storage shape
//! only — no SQL runs until `rusqlite` lands (see `lib.rs`).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SongEntity {
    pub id: String,
    pub title: String,
    pub title_override: bool,
    pub duration: i32,
    pub thumbnail_url: Option<String>,
    pub album_id: Option<String>,
    pub album_name: Option<String>,
    pub album_artist: Option<String>,
    pub track_number: Option<i32>,
    pub disc_number: Option<i32>,
    pub explicit: bool,
    pub year: Option<i32>,
    pub date: Option<i64>,
    pub date_modified: Option<i64>,
    pub liked: bool,
    pub liked_date: Option<i64>,
    pub total_play_time: i64,
    pub in_library: Option<i64>,
    pub date_download: Option<i64>,
    pub is_music_video: bool,
    pub is_podcast: bool,
    pub is_local: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtistEntity {
    pub id: String,
    pub name: String,
    pub thumbnail_url: Option<String>,
    pub channel_id: Option<String>,
    pub last_update_time: i64,
    pub bookmarked_at: Option<i64>,
    pub blocked_at: Option<i64>,
    pub is_local: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlbumEntity {
    pub id: String,
    pub playlist_id: Option<String>,
    pub title: String,
    pub year: Option<i32>,
    pub thumbnail_url: Option<String>,
    pub theme_color: Option<i32>,
    pub song_count: i32,
    pub duration: i32,
    pub explicit: bool,
    pub last_update_time: i64,
    pub bookmarked_at: Option<i64>,
    pub liked_date: Option<i64>,
    pub in_library: Option<i64>,
    pub is_local: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistEntity {
    pub id: String,
    pub name: String,
    pub browse_id: Option<String>,
    pub created_at: Option<i64>,
    pub last_update_time: Option<i64>,
    pub is_editable: bool,
    pub bookmarked_at: Option<i64>,
    pub remote_song_count: Option<i32>,
    pub play_endpoint_params: Option<String>,
    pub thumbnail_url: Option<String>,
    pub shuffle_endpoint_params: Option<String>,
    pub radio_endpoint_params: Option<String>,
    pub custom_order: Option<i32>,
    pub is_local: bool,
    pub is_auto_sync: bool,
    pub song_sort_type: Option<String>,
    pub song_sort_descending: Option<bool>,
    pub is_hidden: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PodcastEntity {
    pub browse_id: String,
    pub playlist_id: Option<String>,
    pub title: String,
    pub author_name: Option<String>,
    pub author_id: Option<String>,
    pub thumbnail_url: Option<String>,
    pub local_saved_at: Option<i64>,
    pub remote_saved_at: Option<i64>,
    pub last_update_time: i64,
    // `isSaved` is computed in Kotlin (localSavedAt != null ||
    // remoteSavedAt != null) — not a stored column.
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SongArtistMap {
    pub song_id: String,
    pub artist_id: String,
    pub position: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SongAlbumMap {
    pub song_id: String,
    pub album_id: String,
    pub index: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlbumArtistMap {
    pub album_id: String,
    pub artist_id: String,
    pub order: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistSongMap {
    pub id: i32,
    pub playlist_id: String,
    pub song_id: String,
    pub position: i32,
    pub set_video_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchHistory {
    pub id: i64,
    pub query: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FormatEntity {
    pub id: String,
    pub itag: i32,
    pub mime_type: String,
    pub codecs: String,
    pub bitrate: i32,
    pub sample_rate: Option<i32>,
    pub content_length: i64,
    pub loudness_db: Option<f64>,
    pub perceptual_loudness_db: Option<f64>,
    pub playback_url: Option<String>,
    pub source_name: Option<String>,
    pub source_id: Option<String>,
    pub stream_variant: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricsEntity {
    pub id: String,
    pub lyrics: String,
    pub source: String,
    pub updated_at: i64,
    pub provider: Option<String>,
    pub provider_url: Option<String>,
    pub provider_author: Option<String>,
    pub provider_author_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricsSyncOffsetEntity {
    pub song_id: String,
    pub offset_ms: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub id: i64,
    pub song_id: String,
    pub timestamp: i64,
    pub play_time: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelatedSongMap {
    pub id: i64,
    pub song_id: String,
    pub related_song_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetVideoIdEntity {
    pub video_id: String,
    pub set_video_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayCountEntity {
    pub song: String,
    pub year: i32,
    pub month: i32,
    pub count: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagEntity {
    pub id: String,
    pub name: String,
    pub color: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistTagMap {
    pub playlist_id: String,
    pub tag_id: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryTopMixEntity {
    pub id: String,
    pub title: String,
    pub description: String,
    pub position: i32,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryTopMixSongMap {
    pub mix_id: String,
    pub song_id: String,
    pub position: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalMusicAlias {
    pub source_id: String,
    pub target_id: String,
    pub kind: String,
}
