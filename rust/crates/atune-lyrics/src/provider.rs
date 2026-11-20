//! One provider per `lyrics/*` submodule (11): kugou, lrclib, simpmusic,
//! paxsenix, betterlyrics, unison, youlyplus, lrcred, binimum, megalobiz,
//! musixmatch (49 files, 9.560 lines). Kotlin app side:
//! `app/.../lyrics/` (29 files, 3.731 lines).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    Kugou,
    Lrclib,
    SimpMusic,
    Paxsenix,
    BetterLyrics,
    Unison,
    YoulyPlus,
    Lrcred,
    Binimum,
    Megalobiz,
    Musixmatch,
}

impl Provider {
    pub const ALL: [Provider; 11] = [
        Provider::Kugou,
        Provider::Lrclib,
        Provider::SimpMusic,
        Provider::Paxsenix,
        Provider::BetterLyrics,
        Provider::Unison,
        Provider::YoulyPlus,
        Provider::Lrcred,
        Provider::Binimum,
        Provider::Megalobiz,
        Provider::Musixmatch,
    ];

    /// Default try order from `LyricsHelper` (its 15-provider list
    /// restricted to the 11 submodule providers; the app also tries
    /// Paxsenix variants and YouTube/YouTube-subtitle providers, which
    /// are not submodule providers).
    pub const DEFAULT_ORDER: [Provider; 11] = [
        Provider::BetterLyrics,
        Provider::YoulyPlus,
        Provider::Binimum,
        Provider::Lrcred,
        Provider::Lrclib,
        Provider::Kugou,
        Provider::Megalobiz,
        Provider::SimpMusic,
        Provider::Unison,
        Provider::Paxsenix,
        Provider::Musixmatch,
    ];
}
