//! Raw Innertube JSON models (serde, tolerant: unknown keys ignored) and
//! the domain items they map to.
//!
//! Kotlin sources (all under `core/.../innertube/` in the clone):
//! - raw shapes: `models/response/SearchResponse.kt`,
//!   `models/MusicResponsiveListItemRenderer.kt`, `models/Runs.kt`,
//!   `models/NavigationEndpoint.kt`, `models/Endpoint.kt`,
//!   `models/ThumbnailRenderer.kt`, `models/Thumbnails.kt`
//! - mapping: `pages/SearchPage.kt` (`SearchPage.toYTItem` + helpers),
//!   `pages/SearchSummaryPage.kt`, `models/YTItem.kt`
//!
//! Field-for-field parity with the Kotlin models is intentional: a
//! renamed or dropped field here silently changes what the parser sees.

use serde::Deserialize;

// ---------------------------------------------------------------------------
// Raw response
// ---------------------------------------------------------------------------

/// Top level of a `youtubei/v1/search` response (anonymous WEB_REMIX).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawSearchResponse {
    pub contents: Option<RawContents>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawContents {
    pub tabbed_search_results_renderer: Option<RawTabs>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawTabs {
    pub tabs: Vec<RawTab>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawTab {
    pub tab_renderer: Option<RawTabRenderer>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawTabRenderer {
    pub content: Option<RawSectionListHolder>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawSectionListHolder {
    pub section_list_renderer: Option<RawSectionListRenderer>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawSectionListRenderer {
    pub contents: Vec<RawSectionContent>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawSectionContent {
    pub music_card_shelf_renderer: Option<RawMusicCardShelfRenderer>,
    pub item_section_renderer: Option<RawItemSectionRenderer>,
    pub music_shelf_renderer: Option<RawMusicShelfRenderer>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawItemSectionRenderer {
    pub contents: Vec<RawItemSectionContent>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawItemSectionContent {
    pub music_responsive_list_item_renderer: Option<RawListItemRenderer>,
    pub music_shelf_renderer: Option<RawMusicShelfRenderer>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawMusicShelfRenderer {
    pub title: Option<RawRuns>,
    pub contents: Vec<RawItemSectionContent>,
}

/// Top-result card (`musicCardShelfRenderer`).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawMusicCardShelfRenderer {
    pub title: Option<RawRuns>,
    pub subtitle: Option<RawRuns>,
    pub subtitle_badges: Vec<RawBadge>,
    pub thumbnail: Option<RawThumbnailRenderer>,
    #[serde(rename = "onTap")]
    pub on_tap: Option<RawNavigationEndpoint>,
}

// ---------------------------------------------------------------------------
// List item renderer
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawListItemRenderer {
    pub badges: Vec<RawBadge>,
    pub fixed_columns: Vec<RawFlexColumn>,
    pub flex_columns: Vec<RawFlexColumn>,
    pub thumbnail: Option<RawThumbnailRenderer>,
    pub menu: Option<RawMenu>,
    pub playlist_item_data: Option<RawPlaylistItemData>,
    pub overlay: Option<RawOverlay>,
    pub navigation_endpoint: Option<RawNavigationEndpoint>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawFlexColumn {
    #[serde(alias = "musicResponsiveListItemFixedColumnRenderer")]
    pub music_responsive_list_item_flex_column_renderer: Option<RawFlexColumnRenderer>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawFlexColumnRenderer {
    pub text: Option<RawRuns>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawPlaylistItemData {
    pub playlist_set_video_id: Option<String>,
    pub video_id: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawOverlay {
    pub music_item_thumbnail_overlay_renderer: Option<RawThumbnailOverlay>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawThumbnailOverlay {
    pub content: Option<RawOverlayContent>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawOverlayContent {
    pub music_play_button_renderer: Option<RawPlayButtonRenderer>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawPlayButtonRenderer {
    pub play_navigation_endpoint: Option<RawNavigationEndpoint>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawBadge {
    pub music_inline_badge_renderer: Option<RawInlineBadge>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawInlineBadge {
    pub icon: Option<RawIcon>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawIcon {
    pub icon_type: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawMenu {
    pub menu_renderer: Option<RawMenuRenderer>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawMenuRenderer {
    pub items: Vec<RawMenuItem>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawMenuItem {
    pub menu_navigation_item_renderer: Option<RawMenuNavigationItem>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawMenuNavigationItem {
    pub icon: Option<RawIcon>,
    pub navigation_endpoint: Option<RawNavigationEndpoint>,
}

// ---------------------------------------------------------------------------
// Runs / endpoints / thumbnails
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawRuns {
    pub runs: Option<Vec<RawRun>>,
    pub simple_text: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawRun {
    pub text: String,
    pub navigation_endpoint: Option<RawNavigationEndpoint>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawNavigationEndpoint {
    pub watch_endpoint: Option<RawWatchEndpoint>,
    pub watch_playlist_endpoint: Option<RawWatchEndpoint>,
    pub browse_endpoint: Option<RawBrowseEndpoint>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawWatchEndpoint {
    pub video_id: Option<String>,
    pub playlist_id: Option<String>,
    pub watch_endpoint_music_supported_configs: Option<RawWatchMusicConfigs>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawWatchMusicConfigs {
    pub watch_endpoint_music_config: Option<RawWatchMusicConfig>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawWatchMusicConfig {
    pub music_video_type: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawBrowseEndpoint {
    pub browse_id: Option<String>,
    pub browse_endpoint_context_supported_configs: Option<RawBrowseConfigs>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawBrowseConfigs {
    pub browse_endpoint_context_music_config: Option<RawBrowseMusicConfig>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawBrowseMusicConfig {
    pub page_type: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawThumbnailRenderer {
    pub music_thumbnail_renderer: Option<RawMusicThumbnailRenderer>,
    pub music_animated_thumbnail_renderer: Option<RawMusicThumbnailRenderer>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawMusicThumbnailRenderer {
    pub thumbnail: Option<RawThumbnails>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawThumbnails {
    pub thumbnails: Vec<RawThumbnail>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RawThumbnail {
    pub url: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

// ---------------------------------------------------------------------------
// Domain items (port of `models/YTItem.kt`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Artist {
    pub name: String,
    pub id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Album {
    pub name: String,
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchEndpoint {
    pub video_id: Option<String>,
    pub playlist_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SongItem {
    pub id: String,
    pub title: String,
    pub artists: Vec<Artist>,
    pub album: Option<Album>,
    pub duration_secs: Option<u32>,
    pub thumbnail: String,
    pub thumbnail_width: Option<u32>,
    pub thumbnail_height: Option<u32>,
    pub explicit: bool,
    pub endpoint: Option<WatchEndpoint>,
    pub view_count_text: Option<String>,
    pub view_count: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtistItem {
    pub id: String,
    pub title: String,
    pub thumbnail: Option<String>,
    pub thumbnail_width: Option<u32>,
    pub thumbnail_height: Option<u32>,
    pub play_endpoint: Option<WatchEndpoint>,
    pub shuffle_endpoint: Option<WatchEndpoint>,
    pub radio_endpoint: Option<WatchEndpoint>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlbumItem {
    pub browse_id: String,
    pub playlist_id: String,
    pub title: String,
    pub artists: Option<Vec<Artist>>,
    pub year: Option<u32>,
    pub thumbnail: String,
    pub thumbnail_width: Option<u32>,
    pub thumbnail_height: Option<u32>,
    pub explicit: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaylistItem {
    pub id: String,
    pub title: String,
    pub author: Option<Artist>,
    pub song_count_text: Option<String>,
    pub thumbnail: Option<String>,
    pub thumbnail_width: Option<u32>,
    pub thumbnail_height: Option<u32>,
    pub play_endpoint: Option<WatchEndpoint>,
    pub shuffle_endpoint: Option<WatchEndpoint>,
    pub radio_endpoint: Option<WatchEndpoint>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpisodeItem {
    pub id: String,
    pub browse_id: Option<String>,
    pub title: String,
    pub podcast: Option<Artist>,
    pub date_text: Option<String>,
    pub duration_text: Option<String>,
    pub duration_secs: Option<u32>,
    pub thumbnail: String,
    pub thumbnail_width: Option<u32>,
    pub thumbnail_height: Option<u32>,
    pub endpoint: WatchEndpoint,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PodcastItem {
    pub browse_id: String,
    pub playlist_id: Option<String>,
    pub title: String,
    pub author: Option<Artist>,
    pub thumbnail: Option<String>,
    pub thumbnail_width: Option<u32>,
    pub thumbnail_height: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum YtItem {
    Song(SongItem),
    Artist(ArtistItem),
    Album(AlbumItem),
    Playlist(PlaylistItem),
    Episode(EpisodeItem),
    Podcast(PodcastItem),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchSummary {
    pub title: Option<String>,
    pub items: Vec<YtItem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchSummaryPage {
    pub summaries: Vec<SearchSummary>,
}
