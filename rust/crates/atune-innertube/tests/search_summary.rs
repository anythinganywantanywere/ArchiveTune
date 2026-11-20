//! Golden test: parse the recorded anonymous WEB_REMIX search response
//! (`fixtures/innertube/search-bohemian-rhapsody.raw.json`, HTTP 200,
//! recorded 2026-11-19) exactly as Kotlin `YouTube.searchSummary` +
//! `SearchPage.toYTItem` would.
//!
//! Expected counts were derived by simulating the Kotlin logic in Python
//! before porting (see `docs/PARITY.md`): 30 renderers in the response,
//! 27 top items kept (1 card song + 8 songs + 3 artists + 3 episodes +
//! 3 podcasts + 3 albums + 6 playlists), 3 dropped (USER_CHANNEL items
//! Kotlin's `when` has no branch for).
//!
//! Subtlety pinned here: Kotlin's `isSong` looks at `navigationEndpoint`
//! only, NOT the overlay play button — so an album/playlist whose overlay
//! yields a watch endpoint still classifies as album/playlist (and its
//! playlistId comes from that overlay endpoint).
#![allow(clippy::expect_used, clippy::indexing_slicing, clippy::panic)]
// Tests may expect/index/panic; production code must not (AGENT.md §6).
use atune_innertube::{parse_search_summary, YtItem};

fn fixture() -> String {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../fixtures/innertube/search-bohemian-rhapsody.raw.json"
    );
    std::fs::read_to_string(path).expect("golden fixture present")
}

#[test]
fn search_summary_keeps_27_top_items() {
    let page = parse_search_summary(&fixture()).expect("fixture parses");
    assert_eq!(page.summaries.len(), 1, "only the Top results summary");
    let top = &page.summaries[0];
    assert_eq!(top.title.as_deref(), Some("Top results"));
    assert_eq!(top.items.len(), 27);
    let mut songs = 0;
    let mut artists = 0;
    let mut episodes = 0;
    let mut podcasts = 0;
    let mut albums = 0;
    let mut playlists = 0;
    for item in &top.items {
        match item {
            YtItem::Song(_) => songs += 1,
            YtItem::Artist(_) => artists += 1,
            YtItem::Episode(_) => episodes += 1,
            YtItem::Podcast(_) => podcasts += 1,
            YtItem::Album(_) => albums += 1,
            YtItem::Playlist(_) => playlists += 1,
        }
    }
    // 1 card song + 8 list songs.
    assert_eq!(songs, 9);
    assert_eq!(artists, 3);
    assert_eq!(episodes, 3);
    assert_eq!(podcasts, 3);
    assert_eq!(albums, 3);
    assert_eq!(playlists, 6);
}

#[test]
fn card_top_result_matches_kotlin() {
    let page = parse_search_summary(&fixture()).expect("fixture parses");
    let YtItem::Song(card) = &page.summaries[0].items[0] else {
        panic!("first top item is the card song");
    };
    assert_eq!(card.id, "fJ9rUzIMcZQ");
    assert_eq!(card.title, "Bohemian Rhapsody (Digital Remaster)");
    assert_eq!(card.artists.len(), 1);
    assert_eq!(card.artists[0].name, "Queen");
    assert_eq!(
        card.artists[0].id.as_deref(),
        Some("UCEPMVbUzImPl4p8k4LkGevA")
    );
    assert_eq!(card.duration_secs, Some(360));
    // Kotlin's card-song branch does not set viewCount/viewCountText,
    // and its album comes from subtitle group 2 ("2.1B views", no
    // browseEndpoint) — so None, not the group-1 artist.
    assert_eq!(card.view_count, None);
    assert_eq!(card.view_count_text, None);
    assert!(card.album.is_none());
    assert!(!card.explicit);
}

#[test]
fn first_list_song_matches_kotlin() {
    let page = parse_search_summary(&fixture()).expect("fixture parses");
    let song = page.summaries[0]
        .items
        .iter()
        .find_map(|item| match item {
            YtItem::Song(s) if s.id == "BSTsnWoslP4" => Some(s),
            _ => None,
        })
        .expect("first list song present");
    assert_eq!(song.title, "Bohemian Rhapsody");
    assert_eq!(song.artists.len(), 1);
    assert_eq!(song.artists[0].name, "Queen");
    assert_eq!(
        song.artists[0].id.as_deref(),
        Some("UCEPMVbUzImPl4p8k4LkGevA")
    );
    // Search songs carry no duration in this response (no fixedColumns,
    // no parseable time in the metadata groups) — Kotlin agrees: None.
    assert_eq!(song.duration_secs, None);
    assert_eq!(song.view_count_text.as_deref(), Some("2.7B plays"));
    assert_eq!(song.view_count, Some(2_700_000_000));
    assert!(song.album.is_none());
}

#[test]
fn album_and_playlist_come_from_overlay_endpoint() {
    let page = parse_search_summary(&fixture()).expect("fixture parses");
    let album = page.summaries[0]
        .items
        .iter()
        .find_map(|item| match item {
            YtItem::Album(a) if a.browse_id == "MPREb_m2xZZHGzRl1" => Some(a),
            _ => None,
        })
        .expect("soundtrack album present");
    assert_eq!(album.title, "Bohemian Rhapsody (The Original Soundtrack)");
    // playlistId comes from the overlay play button's watchPlaylistEndpoint.
    assert_eq!(
        album.playlist_id,
        "OLAK5uy_lWf7F4fh37-ucCYD_pqHeZxnupVtKSAVU"
    );
    let playlist = page.summaries[0]
        .items
        .iter()
        .find_map(|item| match item {
            YtItem::Playlist(p) if p.title == "Bohemian Rhapsody Covers" => Some(p),
            _ => None,
        })
        .expect("covers playlist present");
    // browseId minus the "VL" prefix.
    assert_eq!(playlist.id, "PLipXZHHnBTiM-M55FwKI2h42lCXCv5VBv");
}

#[test]
fn parse_time_and_view_count_units() {
    assert_eq!(atune_innertube::parse_time("6:00"), Some(360));
    assert_eq!(atune_innertube::parse_time("1:02:03"), Some(3723));
    assert_eq!(atune_innertube::parse_time("2.7B plays"), None);
    assert_eq!(
        atune_innertube::parse_view_count("2.7B plays"),
        Some(2_700_000_000)
    );
    assert_eq!(
        atune_innertube::parse_view_count("121M monthly audience"),
        Some(121_000_000)
    );
    assert_eq!(atune_innertube::parse_view_count("1,234 views"), Some(1234));
}
