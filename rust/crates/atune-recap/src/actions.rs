//! The portable half of `RecapActionsUseCase` — port of
//! `RecapActionsUseCase.kt` minus the player.
//!
//! Ported:
//! - `share_chapter`: the chapter the share export uses — the requested
//!   chapter when this is a whole-year recap and the chapter is part of
//!   the story, `Summary` otherwise (`RecapActionsUseCase.kt:25`).
//!   The export itself (bitmap poster) stays in the Kotlin shell.
//! - `eligible_song_ids` + `play_index`: which songs of a recap may be
//!   played (not a podcast, no blocked artist) and where to start — the
//!   actual queueing (`repository.play` / `startSoundtrack`) stays in
//!   the shell.
//! - `menu`: resolve a `RecapEntry` to its song/artist/album.
//!
//! Not ported: `attach`/`detach`/`releaseMute`/`toggleMute`/`playback`
//! (player connection / mute state) and `share` (bitmap export).

use crate::models::{RecapChapter, RecapData, RecapEntry};
use crate::repository::RecapRepository;
use atune_core::{AtuneError, Result};
use atune_store::entities::{AlbumEntity, ArtistEntity, SongEntity};
use atune_store::Store;

/// Which chapter the share export renders for `data` + `chapter`.
pub fn share_chapter(data: &RecapData, chapter: RecapChapter) -> RecapChapter {
    if data.month.is_none() && data.chapters.contains(&chapter) {
        chapter
    } else {
        RecapChapter::Summary
    }
}

/// The playable songs of a recap, in recap order: the ranked song ids,
/// resolved against the database (missing ids dropped, like Kotlin's
/// `mapNotNull`), keeping only songs that are not podcasts and have no
/// blocked artist.
///
/// # Errors
///
/// Returns `AtuneError::InvalidArgument` when no song is eligible
/// (Kotlin's `check(songs.isNotEmpty())`), `AtuneError::Database`
/// when a lookup fails.
pub fn eligible_song_ids(store: &Store, data: &RecapData) -> Result<Vec<String>> {
    let repo = RecapRepository::new(store);
    let ids: Vec<String> = data.songs.iter().map(|entry| entry.id.clone()).collect();
    let mut eligible = Vec::new();
    for song in repo.songs(&ids)? {
        if song.is_podcast {
            continue;
        }
        if repo.song_has_blocked_artist(&song.id)? {
            continue;
        }
        eligible.push(song.id);
    }
    if eligible.is_empty() {
        return Err(AtuneError::InvalidArgument(
            "recap has no eligible songs".to_string(),
        ));
    }
    Ok(eligible)
}

/// Start index for playing `song_id` (`None` = from the top); an
/// unknown id is an error (Kotlin's `check(it >= 0)`).
///
/// # Errors
///
/// Returns `AtuneError::InvalidArgument` when `song_id` is not among
/// the eligible ids.
pub fn play_index(ids: &[String], song_id: Option<&str>) -> Result<usize> {
    match song_id {
        None => Ok(0),
        Some(id) => ids
            .iter()
            .position(|entry| entry == id)
            .ok_or_else(|| AtuneError::InvalidArgument(format!("song not in recap: {id}"))),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecapMenu {
    SongMenu(SongEntity),
    ArtistMenu(ArtistEntity),
    AlbumMenu(AlbumEntity),
}

/// Resolve a recap entry to the entity its menu shows
/// (`RecapActionsUseCase.menu`).
///
/// # Errors
///
/// Returns `AtuneError::InvalidArgument` when the entity is gone
/// (Kotlin's `checkNotNull`), `AtuneError::Database` when a lookup
/// fails.
pub fn menu(store: &Store, entry: &RecapEntry) -> Result<RecapMenu> {
    let repo = RecapRepository::new(store);
    match entry.kind {
        crate::models::RecapEntryKind::Song => repo
            .song(&entry.id)?
            .map(RecapMenu::SongMenu)
            .ok_or_else(|| AtuneError::InvalidArgument(format!("song not found: {}", entry.id))),
        crate::models::RecapEntryKind::Artist => repo
            .artist(&entry.id)?
            .map(RecapMenu::ArtistMenu)
            .ok_or_else(|| AtuneError::InvalidArgument(format!("artist not found: {}", entry.id))),
        crate::models::RecapEntryKind::Album => repo
            .album(&entry.id)?
            .map(RecapMenu::AlbumMenu)
            .ok_or_else(|| AtuneError::InvalidArgument(format!("album not found: {}", entry.id))),
    }
}
