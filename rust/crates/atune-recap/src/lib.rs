//! atune-recap — year-in-music recap (first of the Q4-B ports: recap,
//! then podcast, then together; `ai` is dropped, canvas stays in the
//! Kotlin shell, bit-perfect stays C++).
//!
//! Kotlin: `app/.../recap/` (7 files, 852 lines) — `RecapDao.kt`,
//! `RecapModels.kt`, `RecapRepository.kt`, `ObserveRecapUseCase.kt`,
//! `RecapActionsUseCase.kt`, `RecapText.kt`, `RecapShareRepository.kt`.
//!
//! Ported here:
//! - `dao` — the seven `RecapDao` queries, SQL copied verbatim
//!   (eligibility: not a podcast, `playTime > 0`, no blocked artist;
//!   window: `timestamp >= start AND timestamp < end`).
//! - `repository` — `RecapRepository::load` (the `+1 ms` end rule from
//!   `RecapRepository.kt`) plus the `song`/`artist`/`album` lookups
//!   (artist/album resolve `local_music_alias`, like `DatabaseDao`).
//! - `observe` — `compute_recap`, the `ObserveRecapUseCase` aggregation:
//!   year/month window, monthly/weekday/hour buckets, listening streak,
//!   peaks, chapters, per-month top artist, available-years list.
//! - `actions` — the portable half of `RecapActionsUseCase`: share-chapter
//!   selection, eligible-song filtering, play index, menu lookup.
//!   Playback, mute and the player connection stay in the Kotlin shell.
//! - `text` — `RecapText` formatting (numbers, minutes, plural plays/days,
//!   month names, period strings, chapter titles, facts) with the English
//!   templates from `values/recap_strings.xml` +
//!   `values/archivetune_strings.xml` as defaults, plus the
//!   `RecapAppearance` poster colour scenes from the same file.
//!
//! NOT ported (boundary, stays in the Kotlin shell):
//! - `RecapShareRepository` image generation (`RecapPoster`): bitmap,
//!   `Canvas`, Coil artwork fetch, PNG file + `FileProvider` share
//!   intent — Android-only. Only the pure chapter-selection rule in
//!   `actions::share_chapter` is ported.
//! - The reactive `Flow<RecapResult>` wrapper (`ObserveRecapUseCase`
//!   re-runs on `MusicDatabase.recapChanges()` — invalidation of
//!   `event`/`song`/`artist`/`album` + the three map tables). The shell
//!   calls [`observe::compute_recap`] again when the data changes.
//! - Playback (`play`/`startSoundtrack`, mute, `RecapPlayback` state):
//!   `Media3`/`PlayerConnection` live in the shell. The pure parts —
//!   which songs are eligible and at which index to start — are in
//!   `actions`.
//!
//! Deliberate deviations (documented, not silent):
//! - Kotlin's `LocalDateTime.now()` is local wall time, but
//!   `RecapRepository.load` converts it with `ZoneOffset.UTC` — i.e. the
//!   window end is "now-as-if-UTC", and day/hour buckets come from
//!   SQLite `strftime(..., 'unixepoch')`, i.e. UTC. This port replicates
//!   that exactly: the caller passes local `now: NaiveDateTime` and all
//!   conversions treat it as UTC. Do not "fix" this without a parity
//!   discussion — the Kotlin behaviour is the reference.
//! - `RecapText` defaults to English strings and English month/weekday
//!   names; full locale support stays in the shell (Android resources).
//!   The 24-hour clock is a setting on `RecapText` (Kotlin reads
//!   `DateFormat.is24HourFormat` from the system).
//! - `RecapMenu` carries the `atune-store` entity structs. Kotlin's
//!   `Artist` additionally carries a computed `songCount` column
//!   (`DatabaseDao.artist`) which `atune-store` does not model; the shell
//!   can read it from its own Room DAO.
//! - `RecapData.months` always covers all 12 months (like Kotlin), even
//!   for a single-month recap — the months outside the window simply
//!   have `milliseconds == 0` and `available == false` unless in the past.
#![forbid(unsafe_code)]

pub mod actions;
pub mod dao;
pub mod models;
pub mod observe;
pub mod repository;
pub mod text;

pub use actions::{eligible_song_ids, menu, play_index, share_chapter, RecapMenu};
pub use models::{
    RecapChapter, RecapData, RecapDayHourRow, RecapEntry, RecapEntryKind, RecapHabits, RecapMonth,
    RecapMonthlyArtistRow, RecapRankedRow, RecapResult, RecapSnapshot, RecapTotalsRow,
};
pub use observe::compute_recap;
pub use repository::RecapRepository;
pub use text::{RecapAppearance, RecapScene, RecapStrings, RecapText};
