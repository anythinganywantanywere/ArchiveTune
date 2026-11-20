//! atune-innertube — YouTube Music / Innertube client (M2).
//! Kotlin: `core/` submodule, 102 files, 11.763 lines
//! (`YouTube.kt`, `InnerTube.kt`, `MusicBackend.kt`, `models/`, `pages/`,
//! `utils/`). Hardest milestone: no mature Rust NewPipeExtractor;
//! the NewPipe seam is one file, `pages/NewPipe.kt` (see `client.rs`).
//!
//! M2 status: search parsing is ported (`search::parse_search_summary`,
//! golden fixture `../../../fixtures/innertube/
//! search-bohemian-rhapsody.raw.json`). `player` *response parsing*
//! is ported (`player::parse_player_response`, fixture
//! `player-fJ9rUzIMcZQ.raw.json` — anonymous WEB_REMIX returns
//! `UNPLAYABLE`, no streams); stream *resolution* that needs the
//! NewPipe signature decipher is pending the Q3 decision.
#![forbid(unsafe_code)]
pub mod client;
pub mod models;
pub mod player;
pub mod search;
pub use client::InnertubeClient;
pub use models::{SearchSummary, SearchSummaryPage, YtItem};
pub use player::{parse_player_response, PlayerSummary};
pub use search::{parse_search_summary, parse_time, parse_view_count};
