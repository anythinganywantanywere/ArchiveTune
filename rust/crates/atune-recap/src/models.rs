//! Data model — port of `RecapModels.kt` (`RecapEntryKind`,
//! `RecapChapter`, `RecapEntry`, `RecapMonth`, `RecapHabits`,
//! `RecapData`, the `*Row` query results, `RecapSnapshot`,
//! `RecapResult`).
//!
//! Kotlin's `ImmutableList` becomes `Vec`; `LocalDate` becomes
//! `chrono::NaiveDate`. `RecapSelection`, `RecapPlayback` and
//! `RecapMonthState` are UI/ViewModel state and stay in the Kotlin shell.

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RecapEntryKind {
    Song,
    Artist,
    Album,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RecapChapter {
    Intro,
    Time,
    Track,
    Songs,
    Artists,
    Albums,
    Months,
    Habits,
    Summary,
    End,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecapEntry {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub artwork: Option<String>,
    pub milliseconds: i64,
    pub plays: i64,
    pub kind: RecapEntryKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecapMonth {
    /// 1..=12.
    pub month: u32,
    pub milliseconds: i64,
    pub available: bool,
    pub artist: Option<RecapEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecapHabits {
    pub active_days: i32,
    pub longest_streak: i32,
    /// 1..=12, `None` when nothing was played.
    pub busiest_month: Option<u32>,
    /// `java.time.DayOfWeek` value: 1 = Monday ..= 7 = Sunday.
    pub weekday: Option<u32>,
    /// 0..=23, `None` when nothing was played.
    pub hour: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecapData {
    pub year: i32,
    /// `None` = whole year, `Some(1..=12)` = single month.
    pub month: Option<u32>,
    pub through_date: NaiveDate,
    pub milliseconds: i64,
    pub plays: i64,
    pub distinct_tracks: i64,
    pub songs: Vec<RecapEntry>,
    pub artists: Vec<RecapEntry>,
    pub albums: Vec<RecapEntry>,
    pub months: Vec<RecapMonth>,
    pub habits: RecapHabits,
    pub chapters: Vec<RecapChapter>,
}

/// Row of `RecapDao.totals` (`RecapTotalsRow`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecapTotalsRow {
    pub milliseconds: i64,
    pub plays: i64,
    pub tracks: i64,
}

/// Row of `RecapDao.songs` / `artists` / `albums` (`RecapRankedRow`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecapRankedRow {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub artwork: Option<String>,
    pub milliseconds: i64,
    pub plays: i64,
}

/// Row of `RecapDao.dayHours` (`RecapDayHourRow`); `day` is `YYYY-MM-DD`
/// in UTC (`strftime('%Y-%m-%d', timestamp / 1000, 'unixepoch')`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecapDayHourRow {
    pub day: String,
    /// 0..=23.
    pub hour: i32,
    pub milliseconds: i64,
}

/// Row of `RecapDao.monthlyArtists` (`RecapMonthlyArtistRow`); `month`
/// is 1..=12 (`strftime('%m', ...)`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecapMonthlyArtistRow {
    pub month: i32,
    pub id: String,
    pub title: String,
    pub artwork: Option<String>,
    pub milliseconds: i64,
    pub plays: i64,
}

/// The seven `RecapDao` results for one window, loaded in a single
/// transaction (`RecapRepository.load`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecapSnapshot {
    pub first_timestamp: Option<i64>,
    pub totals: RecapTotalsRow,
    pub songs: Vec<RecapRankedRow>,
    pub artists: Vec<RecapRankedRow>,
    pub albums: Vec<RecapRankedRow>,
    pub day_hours: Vec<RecapDayHourRow>,
    pub monthly_artists: Vec<RecapMonthlyArtistRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecapResult {
    pub data: RecapData,
    /// Descending, `now.year downTo min(first_year, now.year)`.
    pub years: Vec<i32>,
}
