//! `ObserveRecapUseCase` — port of `ObserveRecapUseCase.kt`.
//!
//! `compute_recap(store, year, month, now)` is the synchronous core of
//! `invoke(year, month)`: it builds the window, loads the snapshot and
//! aggregates it into `RecapData` plus the available-years list. The
//! reactive `Flow` wrapper (re-run on `recapChanges()`) stays in the
//! Kotlin shell.
//!
//! Window (Kotlin, `ObserveRecapUseCase.kt:24-28`):
//! - start = `LocalDate.of(year, month ?: 1, 1).atStartOfDay()`.
//! - period end = start + 1 year (whole year) or + 1 month.
//! - the loaded window ends at `min(periodEnd, now)` — a recap of the
//!   current year/month only covers up to now.
//! - `now` is local wall time in Kotlin; the conversions in
//!   `RecapRepository.load` treat it as UTC (see the crate docs).
//!
//! Aggregation (`toData`, same file):
//! - monthly/weekday/hour buckets come from the `dayHours` rows (UTC
//!   days); weekday index 0 = Monday (`DayOfWeek.value - 1`).
//! - the streak counts consecutive calendar days with any play.
//! - `peak` is the first index with the maximum value, and only counts
//!   when the value is > 0 — so ties resolve to the earliest month /
//!   weekday / hour.
//! - a month is `available` when its year is in the past, or it is the
//!   current year and the month is not after the current month.
//! - `years` is `now.year downTo min(firstYear, now.year)`; with no
//!   history at all it is just `[now.year]`.

use crate::models::{
    RecapChapter, RecapData, RecapEntry, RecapEntryKind, RecapHabits, RecapMonth, RecapRankedRow,
    RecapResult, RecapSnapshot,
};
use crate::repository::RecapRepository;
use atune_core::{AtuneError, Result};
use atune_store::Store;
use chrono::{Datelike, Months, NaiveDate, NaiveDateTime};
use std::collections::{BTreeMap, BTreeSet};

fn invalid(msg: String) -> AtuneError {
    AtuneError::InvalidArgument(msg)
}

/// First index with the maximum value, only when that value is > 0
/// (Kotlin: `indices.maxByOrNull { this[it] }?.takeIf { this[it] > 0 }`;
/// `maxByOrNull` returns the first maximum on ties).
fn peak(values: &[i64]) -> Option<usize> {
    let mut best: Option<usize> = None;
    for (index, value) in values.iter().enumerate() {
        if *value > 0 && best.is_none_or(|b| values.get(b).is_some_and(|current| *value > *current))
        {
            best = Some(index);
        }
    }
    best
}

fn entries(rows: &[RecapRankedRow], kind: RecapEntryKind) -> Vec<RecapEntry> {
    rows.iter()
        .map(|row| RecapEntry {
            id: row.id.clone(),
            title: row.title.clone(),
            subtitle: row.subtitle.clone(),
            artwork: row.artwork.clone(),
            milliseconds: row.milliseconds,
            plays: row.plays,
            kind,
        })
        .collect()
}

fn to_data(
    snapshot: &RecapSnapshot,
    year: i32,
    month: Option<u32>,
    today: NaiveDate,
) -> Result<RecapData> {
    let mut monthly = [0i64; 12];
    let mut weekdays = [0i64; 7];
    let mut hours = [0i64; 24];
    let mut days: BTreeSet<NaiveDate> = BTreeSet::new();
    for row in &snapshot.day_hours {
        let date =
            NaiveDate::parse_from_str(&row.day, "%Y-%m-%d").map_err(|e| AtuneError::Parse {
                context: "recap day",
                message: e.to_string(),
            })?;
        if let Some(slot) = monthly.get_mut(date.month0() as usize) {
            *slot += row.milliseconds;
        }
        if let Some(slot) = weekdays.get_mut(date.weekday().num_days_from_monday() as usize) {
            *slot += row.milliseconds;
        }
        let hour = usize::try_from(row.hour)
            .map_err(|_| invalid(format!("recap hour out of range: {}", row.hour)))?;
        if let Some(slot) = hours.get_mut(hour) {
            *slot += row.milliseconds;
        }
        days.insert(date);
    }
    let mut longest = 0i32;
    let mut streak = 0i32;
    let mut previous: Option<NaiveDate> = None;
    for day in &days {
        streak = if previous.is_some_and(|p| day.signed_duration_since(p).num_days() == 1) {
            streak + 1
        } else {
            1
        };
        longest = longest.max(streak);
        previous = Some(*day);
    }
    let mut chapters = vec![RecapChapter::Intro, RecapChapter::Time];
    if !snapshot.songs.is_empty() {
        chapters.push(RecapChapter::Track);
        chapters.push(RecapChapter::Songs);
    }
    if !snapshot.artists.is_empty() {
        chapters.push(RecapChapter::Artists);
    }
    if !snapshot.albums.is_empty() {
        chapters.push(RecapChapter::Albums);
    }
    chapters.push(RecapChapter::Months);
    chapters.push(RecapChapter::Habits);
    chapters.push(RecapChapter::Summary);
    chapters.push(RecapChapter::End);
    // First row per month wins (`distinctBy { it.month }` on rows
    // already ordered by month, then by the usual ranking).
    let mut month_artists: BTreeMap<i32, &crate::models::RecapMonthlyArtistRow> = BTreeMap::new();
    for row in &snapshot.monthly_artists {
        month_artists.entry(row.month).or_insert(row);
    }
    let months: Vec<RecapMonth> = (1..=12)
        .map(|m| {
            let month_index = (m - 1) as usize;
            RecapMonth {
                month: m,
                milliseconds: monthly.get(month_index).copied().unwrap_or(0),
                available: year < today.year() || (year == today.year() && m <= today.month()),
                artist: month_artists.get(&(m as i32)).map(|row| RecapEntry {
                    id: row.id.clone(),
                    title: row.title.clone(),
                    subtitle: String::new(),
                    artwork: row.artwork.clone(),
                    milliseconds: row.milliseconds,
                    plays: row.plays,
                    kind: RecapEntryKind::Artist,
                }),
            }
        })
        .collect();
    Ok(RecapData {
        year,
        month,
        through_date: today,
        milliseconds: snapshot.totals.milliseconds,
        plays: snapshot.totals.plays,
        distinct_tracks: snapshot.totals.tracks,
        songs: entries(&snapshot.songs, RecapEntryKind::Song),
        artists: entries(&snapshot.artists, RecapEntryKind::Artist),
        albums: entries(&snapshot.albums, RecapEntryKind::Album),
        months,
        habits: RecapHabits {
            active_days: i32::try_from(days.len())
                .map_err(|_| invalid("too many active days".to_string()))?,
            longest_streak: longest,
            busiest_month: peak(&monthly).map(|i| i as u32 + 1),
            weekday: peak(&weekdays).map(|i| i as u32 + 1),
            hour: peak(&hours).map(|i| i as u32),
        },
        chapters,
    })
}

/// Compute the recap for `year` (whole year) or one `month` (1..=12),
/// as of `now` (local wall time, treated as UTC — see the crate docs).
///
/// # Errors
///
/// Returns `AtuneError::InvalidArgument` for an out-of-range month or
/// an unrepresentable window, `AtuneError::Database` when loading the
/// snapshot fails.
pub fn compute_recap(
    store: &Store,
    year: i32,
    month: Option<u32>,
    now: NaiveDateTime,
) -> Result<RecapResult> {
    if let Some(m) = month {
        if !(1..=12).contains(&m) {
            return Err(invalid(format!("recap month out of range: {m}")));
        }
    }
    let start_date = NaiveDate::from_ymd_opt(year, month.unwrap_or(1), 1).ok_or_else(|| {
        invalid(format!(
            "invalid recap start: {year}-{}",
            month.unwrap_or(1)
        ))
    })?;
    let start = start_date
        .and_hms_opt(0, 0, 0)
        .ok_or_else(|| invalid("invalid recap start time".to_string()))?;
    let months_to_add = if month.is_some() { 1 } else { 12 };
    let period_end = start
        .checked_add_months(Months::new(months_to_add))
        .ok_or_else(|| invalid("recap period end out of range".to_string()))?;
    let end = period_end.min(now);
    let snapshot = RecapRepository::new(store).load(start, end)?;
    let first_year = match snapshot.first_timestamp {
        Some(ts) => chrono::DateTime::from_timestamp_millis(ts)
            .ok_or_else(|| invalid(format!("event timestamp out of range: {ts}")))?
            .year(),
        None => now.year(),
    };
    let earliest = first_year.min(now.year());
    let years: Vec<i32> = (earliest..=now.year()).rev().collect();
    Ok(RecapResult {
        data: to_data(&snapshot, year, month, now.date())?,
        years,
    })
}
