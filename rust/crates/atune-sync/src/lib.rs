//! atune-sync — Spotify import + backup/restore (M6).
//! Kotlin: `spotifycore/` (15 files, 2.750 lines: `Spotify.kt`,
//! `SpotifyAuth.kt`, `SpotifyMapper.kt`, `models/` — Album, Artist,
//! Playlist, Track, Paging, Token, User, ...) + backup code in
//! `app/.../backup/` (8 files, 824 lines).
//!
//! Ported: public REST models + mapper + REST client (caller-supplied
//! bearer token) + backup archive inspection. Not ported:
//! `SpotifyAuth`'s internal web-player token flow (see `spotify.rs`),
//! the GraphQL partner API, or database restore (needs `rusqlite`).
#![forbid(unsafe_code)]
pub mod backup;
pub mod client;
pub mod spotify;
pub use backup::{BackupArchive, BackupCategories, MODULES_BACKUP_ENTRY, SETTINGS_XML_FILENAME};
pub use client::{SpotifyClient, SPOTIFY_API_BASE};
pub use spotify::{
    bigram_similarity, build_search_query, get_playlist_thumbnail, get_track_thumbnail,
    match_score, normalize_title, SpotifyPaging, SpotifyPlaylist, SpotifySimpleAlbum,
    SpotifySimpleArtist, SpotifyToken, SpotifyTrack, SpotifyUser, EARLY_EXIT_THRESHOLD,
};
