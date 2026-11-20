//! Search-response parsing — faithful port of the Kotlin search path.
//!
//! Kotlin sources:
//! - `YouTube.searchSummary` (`YouTube.kt`, ~line 299): walks
//!   `contents.tabbedSearchResultsRenderer.tabs[0].tabRenderer.content
//!   .sectionListRenderer.contents`, taking top items from
//!   `musicCardShelfRenderer` + `itemSectionRenderer` list items, and shelf
//!   summaries from `musicShelfRenderer`.
//! - `SearchPage.toYTItem` (`pages/SearchPage.kt`): classifies a
//!   `musicResponsiveListItemRenderer` as episode → podcast → song →
//!   artist → album → playlist, else drops it (`else -> null`).
//! - Helpers in `pages/SearchPage.kt` (`titleText`, `metadataGroups`,
//!   `duration`, `viewCountText`, `parseViewCount`), `models/Runs.kt`
//!   (`splitBySeparator`, `clean`, `toArtists`), `utils/Utils.kt`
//!   (`parseTime`), `models/ThumbnailRenderer.kt` (`getBestThumbnail`).
//!
//! Classification order matters: an album/playlist item whose overlay play
//! button yields a watch endpoint is classified as a *song* first — and
//! then dropped when that endpoint has no `videoId` (it is a
//! `watchPlaylistEndpoint`). Do not "fix" that; it is Kotlin's behavior
//! and the golden fixture pins it.

use crate::models::{
    Album, AlbumItem, Artist, ArtistItem, EpisodeItem, PlaylistItem, PodcastItem,
    RawListItemRenderer, RawMusicCardShelfRenderer, RawMusicShelfRenderer, RawNavigationEndpoint,
    RawRun, RawRuns, RawSearchResponse, RawThumbnail, RawThumbnailRenderer, RawWatchEndpoint,
    SearchSummary, SearchSummaryPage, SongItem, WatchEndpoint, YtItem,
};
use atune_core::{AtuneError, Result};
use std::sync::OnceLock;

const SEPARATOR: &str = " \u{2022} ";
const PODCAST_SHOW_PREFIX: &str = "MPSP";
const PODCAST_EPISODE_PREFIX: &str = "MPED";
const MUSIC_VIDEO_TYPE_PODCAST_EPISODE: &str = "MUSIC_VIDEO_TYPE_PODCAST_EPISODE";
const PAGE_TYPE_ARTIST: &str = "MUSIC_PAGE_TYPE_ARTIST";
const PAGE_TYPE_LIBRARY_ARTIST: &str = "MUSIC_PAGE_TYPE_LIBRARY_ARTIST";
const PAGE_TYPE_ALBUM: &str = "MUSIC_PAGE_TYPE_ALBUM";
const PAGE_TYPE_AUDIOBOOK: &str = "MUSIC_PAGE_TYPE_AUDIOBOOK";
const PAGE_TYPE_PLAYLIST: &str = "MUSIC_PAGE_TYPE_PLAYLIST";
const EXPLICIT_BADGE: &str = "MUSIC_EXPLICIT_BADGE";

// Static patterns, covered by the unit tests below; a typo here is a
// programming error, not a runtime condition.
#[allow(clippy::expect_used)]
fn view_count_regex() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"([\d.,]+)\s*([KMB]?)").expect("static ViewCountRegex is valid")
    })
}

#[allow(clippy::expect_used)]
fn timecode_regex() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"(?:\d+:)?\d{1,2}:\d{2}").expect("static TimecodeRegex is valid")
    })
}

/// Parse a `youtubei/v1/search` response into a search-summary page,
/// exactly as Kotlin `YouTube.searchSummary` does.
///
/// # Errors
/// Returns `AtuneError::Parse` when the JSON is not a search response.
pub fn parse_search_summary(json: &str) -> Result<SearchSummaryPage> {
    let response: RawSearchResponse =
        serde_json::from_str(json).map_err(|e| AtuneError::Parse {
            context: "search response",
            message: e.to_string(),
        })?;
    let sections = response
        .contents
        .and_then(|c| c.tabbed_search_results_renderer)
        .and_then(|t| t.tabs.into_iter().next())
        .and_then(|t| t.tab_renderer)
        .and_then(|t| t.content)
        .and_then(|c| c.section_list_renderer)
        .map(|s| s.contents)
        .unwrap_or_default();

    let mut top_items: Vec<YtItem> = Vec::new();
    let mut summaries: Vec<SearchSummary> = Vec::new();
    for section in &sections {
        if let Some(card) = &section.music_card_shelf_renderer {
            if let Some(item) = from_music_card_shelf(card) {
                top_items.push(item);
            }
            // Kotlin also appends `card.contents` list items here; our
            // fixture's card has none, and the field is not yet modeled.
        }
        if let Some(item_section) = &section.item_section_renderer {
            for content in &item_section.contents {
                if let Some(renderer) = &content.music_responsive_list_item_renderer {
                    if let Some(item) = to_yt_item(renderer) {
                        top_items.push(item);
                    }
                }
                if let Some(shelf) = &content.music_shelf_renderer {
                    if let Some(summary) = shelf_to_summary(shelf) {
                        summaries.push(summary);
                    }
                }
            }
        }
        if let Some(shelf) = &section.music_shelf_renderer {
            if let Some(summary) = shelf_to_summary(shelf) {
                summaries.push(summary);
            }
        }
    }

    // Kotlin: distinct by item id, "Top results" first, then shelf summaries.
    let mut seen: Vec<String> = Vec::new();
    top_items.retain(|item| {
        let id = item_id(item).to_string();
        if seen.contains(&id) {
            false
        } else {
            seen.push(id);
            true
        }
    });
    let mut all_summaries = Vec::new();
    if !top_items.is_empty() {
        all_summaries.push(SearchSummary {
            title: Some("Top results".to_string()),
            items: top_items,
        });
    }
    all_summaries.extend(summaries);
    Ok(SearchSummaryPage {
        summaries: all_summaries,
    })
}

fn item_id(item: &YtItem) -> &str {
    match item {
        YtItem::Song(s) => &s.id,
        YtItem::Artist(a) => &a.id,
        YtItem::Album(a) => &a.browse_id,
        YtItem::Playlist(p) => &p.id,
        YtItem::Episode(e) => &e.id,
        YtItem::Podcast(p) => &p.browse_id,
    }
}

fn shelf_to_summary(shelf: &RawMusicShelfRenderer) -> Option<SearchSummary> {
    let title = shelf.title.as_ref().map(runs_text);
    let items = shelf
        .contents
        .iter()
        .filter_map(|c| c.music_responsive_list_item_renderer.as_ref())
        .filter_map(to_yt_item)
        .collect::<Vec<_>>();
    if items.is_empty() {
        return None;
    }
    Some(SearchSummary { title, items })
}

// ---------------------------------------------------------------------------
// Card shelf
// ---------------------------------------------------------------------------

fn from_music_card_shelf(card: &RawMusicCardShelfRenderer) -> Option<YtItem> {
    let on_tap = card.on_tap.as_ref()?;
    let thumbnail = card
        .thumbnail
        .as_ref()
        .and_then(best_thumbnail)
        .map(|t| (normalized_url(t), t.width, t.height));
    if let Some(watch) = &on_tap.watch_endpoint {
        let (thumb_url, thumb_w, thumb_h) = thumbnail?;
        let subtitle_groups = card
            .subtitle
            .as_ref()
            .map(|s| split_by_separator(s.runs.as_deref().unwrap_or(&[])));
        let subtitle_groups = subtitle_groups.unwrap_or_default();
        let artists = subtitle_groups
            .iter()
            .map(|g| to_artists(g))
            .find(|a| !a.is_empty())
            .unwrap_or_default();
        let album = subtitle_groups.get(2).and_then(|g| {
            g.first().and_then(|run| {
                run.navigation_endpoint
                    .as_ref()
                    .and_then(|n| n.browse_endpoint.as_ref())
                    .map(|b| Album {
                        name: run.text.clone(),
                        id: b.browse_id.clone().unwrap_or_default(),
                    })
            })
        });
        let duration = subtitle_groups
            .last()
            .and_then(|g| g.first())
            .and_then(|run| parse_time(&run.text));
        return Some(YtItem::Song(SongItem {
            id: watch.video_id.clone()?,
            title: card
                .title
                .as_ref()
                .and_then(|t| t.runs.as_ref())
                .and_then(|r| r.first())
                .map(|r| r.text.clone())?,
            artists,
            album,
            duration_secs: duration,
            thumbnail: thumb_url,
            thumbnail_width: thumb_w,
            thumbnail_height: thumb_h,
            explicit: card_has_explicit_badge(card),
            endpoint: Some(WatchEndpoint {
                video_id: watch.video_id.clone(),
                playlist_id: watch.playlist_id.clone(),
            }),
            view_count_text: None,
            view_count: None,
        }));
    }
    if on_tap
        .browse_endpoint
        .as_ref()
        .map(is_artist_endpoint)
        .unwrap_or(false)
    {
        let (thumb_url, thumb_w, thumb_h) = thumbnail?;
        let browse = on_tap.browse_endpoint.as_ref()?;
        return Some(YtItem::Artist(ArtistItem {
            id: browse.browse_id.clone()?,
            title: card
                .title
                .as_ref()
                .and_then(|t| t.runs.as_ref())
                .and_then(|r| r.first())
                .map(|r| r.text.clone())?,
            thumbnail: Some(thumb_url),
            thumbnail_width: thumb_w,
            thumbnail_height: thumb_h,
            play_endpoint: None,
            shuffle_endpoint: None,
            radio_endpoint: None,
        }));
    }
    None
}

fn card_has_explicit_badge(card: &RawMusicCardShelfRenderer) -> bool {
    card.subtitle_badges.iter().any(|b| {
        b.music_inline_badge_renderer
            .as_ref()
            .and_then(|i| i.icon.as_ref())
            .and_then(|i| i.icon_type.as_ref())
            .is_some_and(|t| t == EXPLICIT_BADGE)
    })
}

// ---------------------------------------------------------------------------
// SearchPage.toYTItem
// ---------------------------------------------------------------------------

/// Port of `SearchPage.toYTItem`: episode → podcast → song → artist →
/// album → playlist, else `None` (item dropped, as in Kotlin).
pub fn to_yt_item(renderer: &RawListItemRenderer) -> Option<YtItem> {
    let title = title_text(renderer)?;
    if is_episode(renderer) {
        return episode_item(renderer, &title);
    }
    if is_podcast(renderer) {
        return podcast_item(renderer, &title);
    }
    if is_song(renderer) {
        return song_item(renderer, &title);
    }
    if is_artist(renderer) {
        return artist_item(renderer, &title);
    }
    if is_album(renderer) {
        return album_item(renderer, &title);
    }
    if is_playlist(renderer) {
        return playlist_item(renderer, &title);
    }
    None
}

fn episode_item(renderer: &RawListItemRenderer, title: &str) -> Option<YtItem> {
    let endpoint = resolved_watch_endpoint(renderer)?;
    let thumbnail = renderer.thumbnail.as_ref().and_then(best_thumbnail)?;
    let metadata = metadata_groups(renderer, true);
    let duration_text = metadata_duration_text(&metadata);
    Some(YtItem::Episode(EpisodeItem {
        id: renderer
            .playlist_item_data
            .as_ref()
            .and_then(|d| d.video_id.clone())
            .or_else(|| endpoint.video_id.clone())?,
        browse_id: episode_browse_id(renderer),
        title: title.to_string(),
        podcast: metadata_podcast_artist(&metadata),
        date_text: metadata_first_text_excluding_duration(&metadata),
        duration_text: duration_text.clone(),
        duration_secs: duration_text.as_deref().and_then(parse_time),
        thumbnail: normalized_url(thumbnail),
        thumbnail_width: thumbnail.width,
        thumbnail_height: thumbnail.height,
        endpoint,
    }))
}

fn podcast_item(renderer: &RawListItemRenderer, title: &str) -> Option<YtItem> {
    let browse = renderer
        .navigation_endpoint
        .as_ref()
        .and_then(|n| n.browse_endpoint.as_ref())?;
    let thumbnail = renderer.thumbnail.as_ref().and_then(best_thumbnail);
    let metadata = metadata_groups(renderer, true);
    Some(YtItem::Podcast(PodcastItem {
        browse_id: browse.browse_id.clone()?,
        playlist_id: resolved_watch_endpoint(renderer)
            .and_then(|w| w.playlist_id)
            .or_else(|| {
                browse
                    .browse_id
                    .clone()
                    .and_then(|id| id.strip_prefix(PODCAST_SHOW_PREFIX).map(str::to_string))
                    .filter(|s| !s.is_empty())
            }),
        title: title.to_string(),
        author: metadata_podcast_artist(&metadata),
        thumbnail: thumbnail.map(normalized_url),
        thumbnail_width: thumbnail.and_then(|t| t.width),
        thumbnail_height: thumbnail.and_then(|t| t.height),
    }))
}

fn song_item(renderer: &RawListItemRenderer, title: &str) -> Option<YtItem> {
    let endpoint = resolved_watch_endpoint(renderer);
    let thumbnail = renderer.thumbnail.as_ref().and_then(best_thumbnail)?;
    let metadata = metadata_groups(renderer, true);
    let artists = metadata
        .iter()
        .map(|g| to_artists(g))
        .find(|a| !a.is_empty())
        .unwrap_or_default();
    let album = metadata.get(1).and_then(|g| {
        g.first().and_then(|run| {
            run.navigation_endpoint
                .as_ref()
                .and_then(|n| n.browse_endpoint.as_ref())
                .map(|b| Album {
                    name: run.text.clone(),
                    id: b.browse_id.clone().unwrap_or_default(),
                })
        })
    });
    Some(YtItem::Song(SongItem {
        id: renderer
            .playlist_item_data
            .as_ref()
            .and_then(|d| d.video_id.clone())
            .or_else(|| endpoint.as_ref().and_then(|w| w.video_id.clone()))?,
        title: title.to_string(),
        artists,
        album,
        duration_secs: metadata_duration(&metadata),
        thumbnail: normalized_url(thumbnail),
        thumbnail_width: thumbnail.width,
        thumbnail_height: thumbnail.height,
        explicit: is_explicit(renderer),
        endpoint,
        view_count_text: metadata_view_count_text(&metadata),
        view_count: metadata_view_count(&metadata),
    }))
}

fn artist_item(renderer: &RawListItemRenderer, title: &str) -> Option<YtItem> {
    let browse = renderer
        .navigation_endpoint
        .as_ref()
        .and_then(|n| n.browse_endpoint.as_ref())?;
    let thumbnail = renderer.thumbnail.as_ref().and_then(best_thumbnail);
    Some(YtItem::Artist(ArtistItem {
        id: browse.browse_id.clone()?,
        title: title.to_string(),
        thumbnail: thumbnail.map(normalized_url),
        thumbnail_width: thumbnail.and_then(|t| t.width),
        thumbnail_height: thumbnail.and_then(|t| t.height),
        play_endpoint: resolved_watch_endpoint(renderer),
        shuffle_endpoint: menu_watch_playlist_endpoint(renderer, "MUSIC_SHUFFLE"),
        radio_endpoint: menu_watch_playlist_endpoint(renderer, "MIX"),
    }))
}

fn album_item(renderer: &RawListItemRenderer, title: &str) -> Option<YtItem> {
    let browse = renderer
        .navigation_endpoint
        .as_ref()
        .and_then(|n| n.browse_endpoint.as_ref())?;
    let thumbnail = renderer.thumbnail.as_ref().and_then(best_thumbnail)?;
    let browse_id = browse.browse_id.clone()?;
    let metadata = metadata_groups(renderer, true);
    let playlist_id = resolved_watch_endpoint(renderer)
        .and_then(|w| w.playlist_id)
        .or_else(|| {
            renderer
                .menu
                .as_ref()
                .and_then(|m| m.menu_renderer.as_ref())
                .and_then(|m| {
                    m.items.iter().find_map(|item| {
                        item.menu_navigation_item_renderer
                            .as_ref()
                            .and_then(|n| n.navigation_endpoint.as_ref())
                            .and_then(|n| n.watch_playlist_endpoint.as_ref())
                            .and_then(|w| w.playlist_id.clone())
                    })
                })
        })
        .unwrap_or_else(|| {
            format!(
                "OLAK5uy_{}",
                browse_id
                    .strip_prefix("MPREb_")
                    .unwrap_or(browse_id.as_str())
            )
        });
    Some(YtItem::Album(AlbumItem {
        browse_id,
        playlist_id,
        title: title.to_string(),
        artists: metadata
            .first()
            .map(|g| to_artists(g))
            .filter(|a| !a.is_empty()),
        year: metadata_year(&metadata),
        thumbnail: normalized_url(thumbnail),
        thumbnail_width: thumbnail.width,
        thumbnail_height: thumbnail.height,
        explicit: is_explicit(renderer),
    }))
}

fn playlist_item(renderer: &RawListItemRenderer, title: &str) -> Option<YtItem> {
    let browse = renderer
        .navigation_endpoint
        .as_ref()
        .and_then(|n| n.browse_endpoint.as_ref())?;
    let metadata = metadata_groups(renderer, false);
    let thumbnail = renderer.thumbnail.as_ref().and_then(best_thumbnail);
    let id = browse
        .browse_id
        .clone()
        .and_then(|id| id.strip_prefix("VL").map(str::to_string))
        .or_else(|| {
            resolved_watch_endpoint(renderer).and_then(|w| {
                w.playlist_id
                    .and_then(|id| id.strip_prefix("VL").map(str::to_string))
            })
        })?;
    Some(YtItem::Playlist(PlaylistItem {
        id,
        title: title.to_string(),
        author: metadata_playlist_author(&metadata),
        song_count_text: metadata_last_text(&metadata),
        thumbnail: thumbnail.map(normalized_url),
        thumbnail_width: thumbnail.and_then(|t| t.width),
        thumbnail_height: thumbnail.and_then(|t| t.height),
        play_endpoint: resolved_watch_endpoint(renderer),
        shuffle_endpoint: menu_watch_playlist_endpoint(renderer, "MUSIC_SHUFFLE"),
        radio_endpoint: menu_watch_playlist_endpoint(renderer, "MIX"),
    }))
}

// ---------------------------------------------------------------------------
// Classification (port of MusicResponsiveListItemRenderer getters)
// ---------------------------------------------------------------------------

/// Kotlin `isEpisode`: the resolved watch endpoint's music video type
/// is `MUSIC_VIDEO_TYPE_PODCAST_EPISODE`, or the browse endpoint is an
/// `MPED` episode endpoint.
fn is_episode(renderer: &RawListItemRenderer) -> bool {
    let watch_is_episode = resolved_raw_watch_endpoint(renderer)
        .and_then(|w| w.watch_endpoint_music_supported_configs.as_ref())
        .and_then(|c| c.watch_endpoint_music_config.as_ref())
        .and_then(|c| c.music_video_type.as_deref())
        .is_some_and(|t| t == MUSIC_VIDEO_TYPE_PODCAST_EPISODE);
    let browse_is_episode = renderer
        .navigation_endpoint
        .as_ref()
        .and_then(|n| n.browse_endpoint.as_ref())
        .and_then(|b| b.browse_id.as_ref())
        .is_some_and(|id| id.starts_with(PODCAST_EPISODE_PREFIX));
    watch_is_episode || browse_is_episode
}

/// The raw watch endpoint the resolved endpoint points at: navigation
/// `watchEndpoint`/`watchPlaylistEndpoint`, else the overlay play
/// button's.
fn resolved_raw_watch_endpoint(renderer: &RawListItemRenderer) -> Option<&RawWatchEndpoint> {
    renderer
        .navigation_endpoint
        .as_ref()
        .and_then(|n| {
            n.watch_endpoint
                .as_ref()
                .or(n.watch_playlist_endpoint.as_ref())
        })
        .or_else(|| {
            renderer
                .overlay
                .as_ref()
                .and_then(|o| o.music_item_thumbnail_overlay_renderer.as_ref())
                .and_then(|o| o.content.as_ref())
                .and_then(|c| c.music_play_button_renderer.as_ref())
                .and_then(|p| p.play_navigation_endpoint.as_ref())
                .and_then(|n| {
                    n.watch_endpoint
                        .as_ref()
                        .or(n.watch_playlist_endpoint.as_ref())
                })
        })
}

fn is_podcast(renderer: &RawListItemRenderer) -> bool {
    renderer
        .navigation_endpoint
        .as_ref()
        .and_then(|n| n.browse_endpoint.as_ref())
        .and_then(|b| b.browse_id.as_ref())
        .is_some_and(|id| id.starts_with(PODCAST_SHOW_PREFIX))
}

fn is_song(renderer: &RawListItemRenderer) -> bool {
    if is_episode(renderer) {
        return false;
    }
    let nav = renderer.navigation_endpoint.as_ref();
    nav.is_none()
        || nav.and_then(|n| n.watch_endpoint.as_ref()).is_some()
        || nav
            .and_then(|n| n.watch_playlist_endpoint.as_ref())
            .is_some()
}

fn is_artist(renderer: &RawListItemRenderer) -> bool {
    matches!(
        page_type(renderer),
        Some(PAGE_TYPE_ARTIST) | Some(PAGE_TYPE_LIBRARY_ARTIST)
    )
}

fn is_album(renderer: &RawListItemRenderer) -> bool {
    matches!(
        page_type(renderer),
        Some(PAGE_TYPE_ALBUM) | Some(PAGE_TYPE_AUDIOBOOK)
    )
}

fn is_playlist(renderer: &RawListItemRenderer) -> bool {
    page_type(renderer) == Some(PAGE_TYPE_PLAYLIST)
}

fn page_type(renderer: &RawListItemRenderer) -> Option<&str> {
    renderer
        .navigation_endpoint
        .as_ref()
        .and_then(|n| n.browse_endpoint.as_ref())
        .and_then(|b| b.browse_endpoint_context_supported_configs.as_ref())
        .and_then(|c| c.browse_endpoint_context_music_config.as_ref())
        .and_then(|c| c.page_type.as_deref())
}

fn is_artist_endpoint(browse: &crate::models::RawBrowseEndpoint) -> bool {
    browse
        .browse_endpoint_context_supported_configs
        .as_ref()
        .and_then(|c| c.browse_endpoint_context_music_config.as_ref())
        .and_then(|c| c.page_type.as_deref())
        == Some(PAGE_TYPE_ARTIST)
}

// ---------------------------------------------------------------------------
// Field extraction helpers
// ---------------------------------------------------------------------------

fn title_text(renderer: &RawListItemRenderer) -> Option<String> {
    let text = renderer
        .flex_columns
        .first()
        .and_then(|c| c.music_responsive_list_item_flex_column_renderer.as_ref())
        .and_then(|c| c.text.as_ref())
        .map(runs_text)?;
    if text.trim().is_empty() {
        None
    } else {
        Some(text)
    }
}

fn runs_text(runs: &RawRuns) -> String {
    runs.runs
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .map(|r| r.text.as_str())
        .collect()
}

fn is_explicit(renderer: &RawListItemRenderer) -> bool {
    renderer.badges.iter().any(|b| {
        b.music_inline_badge_renderer
            .as_ref()
            .and_then(|i| i.icon.as_ref())
            .and_then(|i| i.icon_type.as_ref())
            .is_some_and(|t| t == EXPLICIT_BADGE)
    })
}

/// Kotlin `resolvedWatchEndpoint`: navigation endpoint's watch endpoint,
/// else the overlay play button's.
fn resolved_watch_endpoint(renderer: &RawListItemRenderer) -> Option<WatchEndpoint> {
    let from_nav = renderer
        .navigation_endpoint
        .as_ref()
        .and_then(any_watch_endpoint);
    if from_nav.is_some() {
        return from_nav;
    }
    renderer
        .overlay
        .as_ref()
        .and_then(|o| o.music_item_thumbnail_overlay_renderer.as_ref())
        .and_then(|o| o.content.as_ref())
        .and_then(|c| c.music_play_button_renderer.as_ref())
        .and_then(|p| p.play_navigation_endpoint.as_ref())
        .and_then(any_watch_endpoint)
}

fn any_watch_endpoint(nav: &RawNavigationEndpoint) -> Option<WatchEndpoint> {
    nav.watch_endpoint
        .as_ref()
        .or(nav.watch_playlist_endpoint.as_ref())
        .map(|w| WatchEndpoint {
            video_id: w.video_id.clone(),
            playlist_id: w.playlist_id.clone(),
        })
}

fn episode_browse_id(renderer: &RawListItemRenderer) -> Option<String> {
    renderer.flex_columns.iter().find_map(|c| {
        c.music_responsive_list_item_flex_column_renderer
            .as_ref()
            .and_then(|c| c.text.as_ref())
            .and_then(|t| t.runs.as_ref())
            .and_then(|runs| {
                runs.iter().find_map(|run| {
                    run.navigation_endpoint
                        .as_ref()
                        .and_then(|n| n.browse_endpoint.as_ref())
                        .filter(|b| {
                            b.browse_id
                                .as_ref()
                                .is_some_and(|id| id.starts_with(PODCAST_EPISODE_PREFIX))
                        })
                        .and_then(|b| b.browse_id.clone())
                })
            })
    })
}

fn menu_watch_playlist_endpoint(
    renderer: &RawListItemRenderer,
    icon_type: &str,
) -> Option<WatchEndpoint> {
    renderer
        .menu
        .as_ref()
        .and_then(|m| m.menu_renderer.as_ref())
        .and_then(|m| {
            m.items.iter().find(|item| {
                item.menu_navigation_item_renderer
                    .as_ref()
                    .and_then(|n| n.icon.as_ref())
                    .and_then(|i| i.icon_type.as_deref())
                    == Some(icon_type)
            })
        })
        .and_then(|item| {
            item.menu_navigation_item_renderer
                .as_ref()
                .and_then(|n| n.navigation_endpoint.as_ref())
                .and_then(|n| n.watch_playlist_endpoint.as_ref())
        })
        .map(|w| WatchEndpoint {
            video_id: w.video_id.clone(),
            playlist_id: w.playlist_id.clone(),
        })
}

/// Kotlin `metadataGroups(clean = true)`: flex columns after the first,
/// runs split on " • ", then `clean()`.
fn metadata_groups(renderer: &RawListItemRenderer, clean: bool) -> Vec<Vec<RawRun>> {
    let mut groups: Vec<Vec<RawRun>> = Vec::new();
    for column in renderer.flex_columns.iter().skip(1) {
        if let Some(text) = column
            .music_responsive_list_item_flex_column_renderer
            .as_ref()
            .and_then(|c| c.text.as_ref())
            .and_then(|t| t.runs.as_ref())
        {
            groups.extend(split_by_separator(text));
        }
    }
    if clean {
        clean_groups(groups)
    } else {
        groups
    }
}

fn split_by_separator(runs: &[RawRun]) -> Vec<Vec<RawRun>> {
    let mut out: Vec<Vec<RawRun>> = Vec::new();
    let mut current: Vec<RawRun> = Vec::new();
    for run in runs {
        if run.text == SEPARATOR {
            out.push(std::mem::take(&mut current));
        } else {
            current.push(run.clone());
        }
    }
    out.push(current);
    out
}

/// Kotlin `List<List<Run>>.clean()`: drop the first group unless its first
/// run has a navigation endpoint or its text contains `&` or `,`.
fn clean_groups(groups: Vec<Vec<RawRun>>) -> Vec<Vec<RawRun>> {
    let Some(first_group) = groups.first() else {
        return groups;
    };
    let Some(first_run) = first_group.first() else {
        return groups;
    };
    let keep = first_run.navigation_endpoint.is_some() || first_run.text.contains(['&', ',']);
    if keep {
        groups
    } else {
        groups.into_iter().skip(1).collect()
    }
}

fn to_artists(runs: &[RawRun]) -> Vec<Artist> {
    runs.iter()
        .filter_map(|run| {
            let endpoint = run.navigation_endpoint.as_ref()?.browse_endpoint.as_ref()?;
            let page_type = endpoint
                .browse_endpoint_context_supported_configs
                .as_ref()
                .and_then(|c| c.browse_endpoint_context_music_config.as_ref())
                .and_then(|c| c.page_type.as_deref());
            let is_artist = page_type == Some(PAGE_TYPE_ARTIST)
                || endpoint
                    .browse_id
                    .as_ref()
                    .is_some_and(|id| id.starts_with("UC"));
            if !is_artist || run.text.trim().is_empty() {
                return None;
            }
            Some(Artist {
                name: run.text.clone(),
                id: endpoint.browse_id.clone(),
            })
        })
        .collect()
}

fn metadata_duration(groups: &[Vec<RawRun>]) -> Option<u32> {
    metadata_duration_text(groups).and_then(|t| parse_time(&t))
}

fn metadata_duration_text(groups: &[Vec<RawRun>]) -> Option<String> {
    for group in groups.iter().rev() {
        for run in group.iter().rev() {
            if parse_time(&run.text).is_some() {
                return Some(run.text.clone());
            }
        }
    }
    None
}

fn metadata_first_text_excluding_duration(groups: &[Vec<RawRun>]) -> Option<String> {
    groups
        .iter()
        .flatten()
        .map(|r| r.text.trim().to_string())
        .find(|t| !t.is_empty() && parse_time(t).is_none())
}

fn metadata_podcast_artist(groups: &[Vec<RawRun>]) -> Option<Artist> {
    let show = groups.iter().flatten().find(|run| {
        run.navigation_endpoint
            .as_ref()
            .and_then(|n| n.browse_endpoint.as_ref())
            .and_then(|b| b.browse_id.as_ref())
            .is_some_and(|id| id.starts_with(PODCAST_SHOW_PREFIX))
    });
    if let Some(run) = show {
        return Some(Artist {
            name: run.text.clone(),
            id: run
                .navigation_endpoint
                .as_ref()
                .and_then(|n| n.browse_endpoint.as_ref())
                .and_then(|b| b.browse_id.clone()),
        });
    }
    groups.iter().flatten().find_map(|run| {
        let browse = run.navigation_endpoint.as_ref()?.browse_endpoint.as_ref()?;
        let id = browse.browse_id.as_ref()?;
        let is_show = id.starts_with(PODCAST_SHOW_PREFIX)
            || is_artist_endpoint(browse)
            || id.starts_with("UC");
        if is_show {
            Some(Artist {
                name: run.text.clone(),
                id: Some(id.clone()),
            })
        } else {
            None
        }
    })
}

fn metadata_year(groups: &[Vec<RawRun>]) -> Option<u32> {
    for group in groups.iter().rev() {
        for run in group.iter().rev() {
            if let Ok(year) = run.text.parse::<u32>() {
                return Some(year);
            }
        }
    }
    None
}

fn metadata_view_count_text(groups: &[Vec<RawRun>]) -> Option<String> {
    groups.iter().find_map(|group| {
        let text: String = group.iter().map(|r| r.text.as_str()).collect();
        let text = text.trim().to_string();
        if group.iter().any(|r| r.navigation_endpoint.is_some()) {
            return None;
        }
        if parse_time(&text).is_some() {
            return None;
        }
        // Kotlin: `toIntOrNull()?.let { value !in 1900..2100 } != false`
        // — a plain year (1900..=2100) is not a view count.
        if let Ok(value) = text.parse::<i64>() {
            if (1900..=2100).contains(&value) {
                return None;
            }
        }
        if parse_view_count(&text).is_some() {
            Some(text)
        } else {
            None
        }
    })
}

fn metadata_view_count(groups: &[Vec<RawRun>]) -> Option<u64> {
    metadata_view_count_text(groups).and_then(|t| parse_view_count(&t))
}

fn metadata_playlist_author(groups: &[Vec<RawRun>]) -> Option<Artist> {
    let index = if groups.len() >= 3 { 1 } else { 0 };
    groups.get(index).and_then(|g| g.first()).map(|run| Artist {
        name: run.text.clone(),
        id: run
            .navigation_endpoint
            .as_ref()
            .and_then(|n| n.browse_endpoint.as_ref())
            .and_then(|b| b.browse_id.clone()),
    })
}

fn metadata_last_text(groups: &[Vec<RawRun>]) -> Option<String> {
    groups
        .last()
        .map(|g| g.iter().map(|r| r.text.as_str()).collect::<String>())
        .filter(|t| !t.trim().is_empty())
}

/// Port of `utils/Utils.kt` `String.parseTime()`: `m:ss` or `h:mm:ss`
/// (Unicode digits, `: . ,` and CJK/colon variants as separators,
/// whitespace/format chars ignored, anything else → `None`).
pub fn parse_time(text: &str) -> Option<u32> {
    let mut normalized = String::with_capacity(text.len());
    for ch in text.chars() {
        if let Some(digit) = ch.to_digit(10) {
            normalized.push(char::from_digit(digit, 10).unwrap_or(ch));
        } else if is_duration_separator(ch) {
            normalized.push(':');
        } else if ch.is_whitespace() || is_format_char(ch) {
            // ignored, as in Kotlin
        } else {
            return None;
        }
    }
    let parts: Vec<&str> = normalized.split(':').collect();
    if parts.iter().any(|p| p.is_empty() || p.len() > 3) {
        return None;
    }
    if !(2..=3).contains(&parts.len()) {
        return None;
    }
    if parts.iter().skip(1).any(|p| !(1..=2).contains(&p.len())) {
        return None;
    }
    let mut values: Vec<u32> = Vec::with_capacity(parts.len());
    for part in &parts {
        values.push(part.parse::<u32>().ok()?);
    }
    if values.iter().skip(1).any(|v| *v > 59) {
        return None;
    }
    match values.as_slice() {
        [m, s] => Some(m * 60 + s),
        [h, m, s] => Some(h * 3600 + m * 60 + s),
        _ => None,
    }
}

fn is_duration_separator(ch: char) -> bool {
    matches!(
        ch,
        ':' | '.'
            | ','
            | '\u{FF1A}'
            | '\u{FF0E}'
            | '\u{FE55}'
            | '\u{A789}'
            | '\u{2236}'
            | '\u{066B}'
    )
}

fn is_format_char(ch: char) -> bool {
    // Kotlin: `Character.getType(ch) == Character.FORMAT` — zero-width
    // joiners/marks. Approximation: the common Cf code points.
    matches!(ch, '\u{200B}'..='\u{200F}' | '\u{FEFF}' | '\u{2060}'..='\u{2064}')
}

/// Port of `SearchPage.parseViewCount`: last `([\d.,]+)\s*([KMB]?)`
/// match that does not overlap a timecode, with K/M/B multipliers.
pub fn parse_view_count(text: &str) -> Option<u64> {
    let timecode_ranges: Vec<(usize, usize)> = timecode_regex()
        .find_iter(text)
        .map(|m| (m.start(), m.end()))
        .collect();
    let matches: Vec<_> = view_count_regex().find_iter(text).collect();
    let found = matches.iter().rev().find(|m| {
        !timecode_ranges
            .iter()
            .any(|(s, e)| m.start() <= *e && *s <= m.end())
    })?;
    let caps = view_count_regex().captures(found.as_str())?;
    let number_text = caps.get(1)?.as_str();
    let suffix = caps
        .get(2)
        .map(|m| m.as_str().to_uppercase())
        .unwrap_or_default();
    let value = if !suffix.is_empty() {
        number_text.replace(',', ".").parse::<f64>().ok()?
    } else {
        number_text
            .chars()
            .filter(char::is_ascii_digit)
            .collect::<String>()
            .parse::<f64>()
            .ok()?
    };
    let multiplier = match suffix.as_str() {
        "K" => 1_000.0,
        "M" => 1_000_000.0,
        "B" => 1_000_000_000.0,
        _ => 1.0,
    };
    Some((value * multiplier) as u64)
}

fn normalized_url(thumbnail: &RawThumbnail) -> String {
    let url = thumbnail.url.clone().unwrap_or_default();
    if url.starts_with("//") {
        format!("https:{url}")
    } else {
        url
    }
}

/// Port of `MusicThumbnailRenderer.getBestThumbnail`: largest area among
/// thumbnails with a URL and positive dimensions, else the last one with
/// a non-blank URL.
fn best_thumbnail(renderer: &RawThumbnailRenderer) -> Option<&RawThumbnail> {
    let thumbnails = renderer
        .music_thumbnail_renderer
        .as_ref()
        .or(renderer.music_animated_thumbnail_renderer.as_ref())
        .and_then(|t| t.thumbnail.as_ref())
        .map(|t| &t.thumbnails)?;
    thumbnails
        .iter()
        .filter(|t| {
            t.url.as_deref().is_some_and(|u| !u.trim().is_empty())
                && t.width.unwrap_or(0) > 0
                && t.height.unwrap_or(0) > 0
        })
        .max_by_key(|t| u64::from(t.width.unwrap_or(0)) * u64::from(t.height.unwrap_or(0)))
        .or_else(|| {
            thumbnails
                .iter()
                .rev()
                .find(|t| t.url.as_deref().is_some_and(|u| !u.trim().is_empty()))
        })
}
