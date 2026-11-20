//! `RecapText` + `RecapAppearance` — port of `RecapText.kt`.
//!
//! `RecapText` formats recap numbers for display. In Kotlin it reads
//! Android string resources through a `Context`; here the templates live
//! in [`RecapStrings`] (defaults are the English values from
//! `app/src/main/res/values/recap_strings.xml` +
//! `values/archivetune_strings.xml`), so the shell can inject its own
//! locale's templates. Month/weekday names default to English — full
//! localization stays in the shell.
//!
//! `RecapAppearance` (poster colour scenes, same file) is ported as
//! data: the share-image poster that consumes it is not ported, but the
//! shell's poster can read the scenes from here.

use crate::models::{RecapChapter, RecapData};
use atune_core::{AtuneError, Result};
use chrono::Datelike;

const MONTHS_FULL: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

const MONTHS_SHORT: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Index 0 = Monday (`java.time.DayOfWeek` value 1).
const WEEKDAYS_FULL: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

/// String templates, verbatim from the Android resources (English
/// defaults). `%1$s` / `%2$s` are filled in order, like
/// `Context.getString`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecapStrings {
    pub period_so_far: &'static str,
    pub minutes_value: &'static str,
    pub plays_one: &'static str,
    pub plays_other: &'static str,
    pub days_one: &'static str,
    pub days_other: &'static str,
    pub streak_statement: &'static str,
    pub month_listening: &'static str,
    pub chapter_intro: &'static str,
    pub chapter_time: &'static str,
    pub chapter_track: &'static str,
    pub chapter_songs: &'static str,
    pub chapter_artists: &'static str,
    pub chapter_albums: &'static str,
    pub chapter_months: &'static str,
    pub chapter_habits: &'static str,
    pub chapter_summary: &'static str,
    pub chapter_end: &'static str,
    pub label_active_days: &'static str,
    pub label_longest_streak: &'static str,
    pub label_busiest_month: &'static str,
    pub label_weekday: &'static str,
    pub label_hour: &'static str,
}

impl Default for RecapStrings {
    fn default() -> Self {
        Self {
            period_so_far: "%1$s · Year so far",
            minutes_value: "%1$s min",
            plays_one: "%1$s play",
            plays_other: "%1$s plays",
            days_one: "%1$s day",
            days_other: "%1$s days",
            streak_statement: "Your longest listening streak was %1$s.",
            month_listening: "You listened for %1$s minutes in %2$s.",
            chapter_intro: "This is your year in music.",
            chapter_time: "Listening time",
            chapter_track: "Your top track",
            chapter_songs: "Top Songs",
            chapter_artists: "Top Artists",
            chapter_albums: "Albums",
            chapter_months: "Your year, month by month",
            chapter_habits: "Your listening rhythm",
            chapter_summary: "Your music recap",
            chapter_end: "There is even more to hear.",
            label_active_days: "Days with music",
            label_longest_streak: "Longest listening streak",
            label_busiest_month: "Busiest month",
            label_weekday: "Most-listened weekday",
            label_hour: "Most-listened hour",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecapFact {
    pub label: String,
    pub value: String,
}

fn fill(template: &str, args: &[&str]) -> String {
    let mut out = template.to_string();
    for (index, arg) in args.iter().enumerate() {
        out = out.replacen(&format!("%{}$s", index + 1), arg, 1);
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecapText {
    strings: RecapStrings,
    grouping: char,
    use_24h: bool,
}

impl Default for RecapText {
    fn default() -> Self {
        Self::new()
    }
}

impl RecapText {
    /// English defaults, `,` grouping, 24-hour clock (Kotlin reads
    /// `DateFormat.is24HourFormat` from the system — the shell sets it
    /// with [`RecapText::with_24h`]).
    pub fn new() -> Self {
        Self {
            strings: RecapStrings::default(),
            grouping: ',',
            use_24h: true,
        }
    }

    pub fn with_strings(mut self, strings: RecapStrings) -> Self {
        self.strings = strings;
        self
    }

    pub fn with_grouping(mut self, grouping: char) -> Self {
        self.grouping = grouping;
        self
    }

    pub fn with_24h(mut self, use_24h: bool) -> Self {
        self.use_24h = use_24h;
        self
    }

    /// `NumberFormat.getIntegerInstance(locale).format(value)` — digits
    /// grouped by three with the grouping separator.
    pub fn number(&self, value: i64) -> String {
        let digits: Vec<char> = value.unsigned_abs().to_string().chars().rev().collect();
        let mut out = String::new();
        for (index, digit) in digits.iter().enumerate() {
            if index > 0 && index % 3 == 0 {
                out.push(self.grouping);
            }
            out.push(*digit);
        }
        let grouped: String = out.chars().rev().collect();
        if value < 0 {
            format!("-{grouped}")
        } else {
            grouped
        }
    }

    /// `recap_minutes_value`: `"<minutes> min"` (integer division).
    pub fn minutes(&self, milliseconds: i64) -> String {
        fill(
            self.strings.minutes_value,
            &[&self.number(milliseconds / 60_000)],
        )
    }

    /// `recap_plays_value` plural. The quantity is picked from the value
    /// capped at `i32::MAX` (Kotlin's `coerceAtMost(Int.MAX_VALUE)`),
    /// but the formatted number is the full value.
    pub fn plays(&self, value: i64) -> String {
        let capped = value.min(i64::from(i32::MAX));
        let template = if capped == 1 {
            self.strings.plays_one
        } else {
            self.strings.plays_other
        };
        fill(template, &[&self.number(value)])
    }

    /// `recap_days_value` plural.
    pub fn days(&self, value: i32) -> String {
        let template = if value == 1 {
            self.strings.days_one
        } else {
            self.strings.days_other
        };
        fill(template, &[&self.number(i64::from(value))])
    }

    /// `Month.of(month).getDisplayName(FULL/SHORT, locale)` — English
    /// names here; other locales stay in the shell.
    ///
    /// # Errors
    ///
    /// Returns `AtuneError::InvalidArgument` for a month outside 1..=12.
    pub fn month(&self, month: u32, short: bool) -> Result<String> {
        if !(1..=12).contains(&month) {
            return Err(AtuneError::InvalidArgument(format!(
                "month out of range: {month}"
            )));
        }
        let index = (month - 1) as usize;
        let name = if short {
            MONTHS_SHORT.get(index)
        } else {
            MONTHS_FULL.get(index)
        };
        name.map(|name| (*name).to_string())
            .ok_or_else(|| AtuneError::InvalidArgument(format!("month out of range: {month}")))
    }

    /// `period(year, month)`: `"January 2026"` for a month, `"2026"`
    /// for a whole year (Kotlin's `yMMMM` best pattern, English).
    ///
    /// # Errors
    ///
    /// Returns `AtuneError::InvalidArgument` for a month outside 1..=12.
    pub fn period(&self, year: i32, month: Option<u32>) -> Result<String> {
        match month {
            Some(m) => Ok(format!("{} {year}", self.month(m, false)?)),
            None => Ok(year.to_string()),
        }
    }

    /// `period(data)`: appends `" · Year so far"` for a whole-year recap
    /// of the current year.
    ///
    /// # Errors
    ///
    /// Returns `AtuneError::InvalidArgument` for a month outside 1..=12.
    pub fn period_for(&self, data: &RecapData) -> Result<String> {
        let period = self.period(data.year, data.month)?;
        if data.month.is_none() && data.year == data.through_date.year() {
            Ok(fill(self.strings.period_so_far, &[&period]))
        } else {
            Ok(period)
        }
    }

    /// Chapter title string for `chapter`.
    pub fn chapter_title(&self, chapter: RecapChapter) -> &str {
        match chapter {
            RecapChapter::Intro => self.strings.chapter_intro,
            RecapChapter::Time => self.strings.chapter_time,
            RecapChapter::Track => self.strings.chapter_track,
            RecapChapter::Songs => self.strings.chapter_songs,
            RecapChapter::Artists => self.strings.chapter_artists,
            RecapChapter::Albums => self.strings.chapter_albums,
            RecapChapter::Months => self.strings.chapter_months,
            RecapChapter::Habits => self.strings.chapter_habits,
            RecapChapter::Summary => self.strings.chapter_summary,
            RecapChapter::End => self.strings.chapter_end,
        }
    }

    /// `facts(data)`: active days, longest streak, busiest month (whole
    /// year only), most-listened weekday, most-listened hour.
    ///
    /// # Errors
    ///
    /// Returns `AtuneError::InvalidArgument` for a month/weekday/hour
    /// outside its range.
    pub fn facts(&self, data: &RecapData) -> Result<Vec<RecapFact>> {
        let mut facts = vec![
            RecapFact {
                label: self.strings.label_active_days.to_string(),
                value: self.number(i64::from(data.habits.active_days)),
            },
            RecapFact {
                label: self.strings.label_longest_streak.to_string(),
                value: self.days(data.habits.longest_streak),
            },
        ];
        if data.month.is_none() {
            if let Some(month) = data.habits.busiest_month {
                facts.push(RecapFact {
                    label: self.strings.label_busiest_month.to_string(),
                    value: self.month(month, false)?,
                });
            }
        }
        if let Some(weekday) = data.habits.weekday {
            let name = WEEKDAYS_FULL
                .get((weekday - 1) as usize)
                .filter(|_| (1..=7).contains(&weekday))
                .ok_or_else(|| {
                    AtuneError::InvalidArgument(format!("weekday out of range: {weekday}"))
                })?;
            facts.push(RecapFact {
                label: self.strings.label_weekday.to_string(),
                value: (*name).to_string(),
            });
        }
        if let Some(hour) = data.habits.hour {
            if hour > 23 {
                return Err(AtuneError::InvalidArgument(format!(
                    "hour out of range: {hour}"
                )));
            }
            facts.push(RecapFact {
                label: self.strings.label_hour.to_string(),
                value: self.format_hour(hour),
            });
        }
        Ok(facts)
    }

    /// `recap_streak_statement`: `"Your longest listening streak was
    /// <days>."`.
    pub fn streak_statement(&self, data: &RecapData) -> String {
        fill(
            self.strings.streak_statement,
            &[&self.days(data.habits.longest_streak)],
        )
    }

    /// `recap_month_listening` (poster TIME chapter): `"You listened for
    /// <minutes> minutes in <month|year>."`.
    ///
    /// # Errors
    ///
    /// Returns `AtuneError::InvalidArgument` for a month outside 1..=12.
    pub fn month_listening(&self, data: &RecapData) -> Result<String> {
        let minutes = self.number(data.milliseconds / 60_000);
        let period = match data.month {
            Some(m) => self.month(m, false)?,
            None => data.year.to_string(),
        };
        Ok(fill(self.strings.month_listening, &[&minutes, &period]))
    }

    /// `LocalTime.of(hour, 0)` formatted with the locale's best `Hm`
    /// (24h, `"14:00"`) or `hm` (12h, `"2 PM"`) pattern.
    fn format_hour(&self, hour: u32) -> String {
        if self.use_24h {
            format!("{hour:02}:00")
        } else if hour == 0 {
            "12 AM".to_string()
        } else if hour < 12 {
            format!("{hour} AM")
        } else if hour == 12 {
            "12 PM".to_string()
        } else {
            format!("{} PM", hour - 12)
        }
    }
}

/// One poster colour scene (`RecapScene` in `RecapText.kt`): three
/// gradient base colours, three glow colours, and whether the scene is
/// light (ink text) or dark (white text). Colours are ARGB `i32`, the
/// same bit patterns as Kotlin's `0xFF......toInt()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecapScene {
    pub base: [i32; 3],
    pub glow: [i32; 3],
    pub light: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecapAppearance;

impl RecapAppearance {
    pub const FOREGROUND: i32 = 0xFFFF_FFFFu32 as i32;
    pub const SECONDARY: i32 = 0xB3FF_FFFFu32 as i32;
    pub const SURFACE: i32 = 0x33FF_FFFF;
    pub const INK: i32 = 0xFF1C_1C1Eu32 as i32;

    const PASTEL: RecapScene = RecapScene {
        base: [
            0xFFFB_F3D5u32 as i32,
            0xFFF3_EDC4u32 as i32,
            0xFFDD_EFC9u32 as i32,
        ],
        glow: [
            0xFFF8_DC7Cu32 as i32,
            0xFFB5_E6C2u32 as i32,
            0xFFFF_F4DCu32 as i32,
        ],
        light: true,
    };
    const LAGOON: RecapScene = RecapScene {
        base: [
            0xFF5C_B9DDu32 as i32,
            0xFF4A_92A8u32 as i32,
            0xFF27_474Fu32 as i32,
        ],
        glow: [
            0xFF7F_D6EEu32 as i32,
            0xFF3E_7F92u32 as i32,
            0xFF8F_D3C5u32 as i32,
        ],
        light: false,
    };
    const COBALT: RecapScene = RecapScene {
        base: [
            0xFF2A_5BD0u32 as i32,
            0xFF3F_78E0u32 as i32,
            0xFF1D_2C47u32 as i32,
        ],
        glow: [
            0xFF4F_8BF0u32 as i32,
            0xFF3A_A5A0u32 as i32,
            0xFF8E_5A3Cu32 as i32,
        ],
        light: false,
    };
    const EMBER: RecapScene = RecapScene {
        base: [
            0xFFF0_A23Au32 as i32,
            0xFFE0_703Au32 as i32,
            0xFF4A_2230u32 as i32,
        ],
        glow: [
            0xFFFF_C85Au32 as i32,
            0xFFE2_565Au32 as i32,
            0xFF6C_CB9Au32 as i32,
        ],
        light: false,
    };
    const GROVE: RecapScene = RecapScene {
        base: [
            0xFF4F_B98Au32 as i32,
            0xFF2F_8F86u32 as i32,
            0xFF17_363Au32 as i32,
        ],
        glow: [
            0xFF9B_E3A5u32 as i32,
            0xFF2F_A7C9u32 as i32,
            0xFFF2_C14Eu32 as i32,
        ],
        light: false,
    };
    const ATMOSPHERES: [[i32; 4]; 3] = [
        [
            0xFFF7_C948u32 as i32,
            0xFF7B_DCB5u32 as i32,
            0xFF4F_B3E8u32 as i32,
            0xFFF2_9E4Cu32 as i32,
        ],
        [
            0xFFF5_9A3Cu32 as i32,
            0xFFF6_D04Du32 as i32,
            0xFF6F_DDB0u32 as i32,
            0xFFF0_6A5Du32 as i32,
        ],
        [
            0xFF5B_8CF0u32 as i32,
            0xFF7F_D6EEu32 as i32,
            0xFFB7_9CF2u32 as i32,
            0xFF6F_DDB0u32 as i32,
        ],
    ];

    /// `RecapAppearance.scene(chapter)`.
    pub fn scene(chapter: RecapChapter) -> RecapScene {
        match chapter {
            RecapChapter::Intro => Self::PASTEL,
            RecapChapter::Time | RecapChapter::Habits => Self::LAGOON,
            RecapChapter::Artists => Self::EMBER,
            RecapChapter::Albums => Self::GROVE,
            _ => Self::COBALT,
        }
    }

    /// `RecapAppearance.atmosphere(year)`: `atmospheres[floorMod(year,
    /// 3)]`.
    pub fn atmosphere(year: i32) -> [i32; 4] {
        let [first, second, third] = Self::ATMOSPHERES;
        match year.rem_euclid(3) {
            0 => first,
            1 => second,
            _ => third,
        }
    }
}
