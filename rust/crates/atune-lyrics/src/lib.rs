//! atune-lyrics — lyrics providers + parsers (M4).
//! Kotlin: `lyrics/` submodule, 11 providers, 49 files, 9.560 lines;
//! `app/.../lyrics/`, 29 files, 3.731 lines.
//!
//! Ported: `LyricsUtils` parsing (line-synced / enhanced / YRC / QRC /
//! TTML-subset), `LrcLib` + `KuGou` clients (verified live), and the
//! other 9 providers' network clients (SimpMusic, Paxsenix,
//! BetterLyrics, Unison, YouLyPlus, LrcRed, Binimum, Megalobiz,
//! Musixmatch) — pure selection/parsing covered by unit tests;
//! live verification per provider is in `docs/PARITY.md`.
//! Not ported: romanization and script detection (need ICU), and the
//! full 840-line TTMLParser (agents, tracks, styles).
#![forbid(unsafe_code)]
pub mod betterlyrics;
pub mod binimum;
pub mod kugou;
pub mod lrclib;
pub mod lrcred;
pub mod megalobiz;
pub mod musixmatch;
pub mod parser;
pub mod paxsenix;
pub mod provider;
pub mod simpmusic;
pub mod unison;
pub mod youlyplus;
pub use betterlyrics::BetterLyricsClient;
pub use binimum::BinimumClient;
pub use kugou::{decode_download, KugouClient};
pub use lrclib::{best_matching_by_name, best_matching_for, similarity, LrcLibClient, Track};
pub use lrcred::LrcRedClient;
pub use megalobiz::MegalobizClient;
pub use musixmatch::MusixmatchClient;
pub use parser::{
    display_lyrics_text, find_current_line_index, has_meaningful_lyrics_content,
    has_word_synced_lyrics, insert_instrumental_breaks, is_line_synced_lrc, is_qrc, is_ttml,
    lyrics_or_not_found, normalize_lyrics_text, parse_lrc_line, parse_lyrics, parse_qrc,
    parse_ttml, LyricLine, LyricsEntry, WordTimestamp, LYRICS_NOT_FOUND,
};
pub use paxsenix::PaxsenixClient;
pub use provider::Provider;
pub use simpmusic::SimpMusicClient;
pub use unison::UnisonClient;
pub use youlyplus::YouLyPlusClient;
