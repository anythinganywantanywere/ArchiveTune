//! LRC / QRC / TTML / word-sync parsing — port of
//! `app/.../lyrics/LyricsUtils.kt` (1,235 lines) + the QRC/TTML parsers in
//! `lyrics/betterlyrics/`.
//!
//! Faithful to the Kotlin entry points: `parse_lyrics` tries, per line,
//! enhanced LRC → line-synced LRC → millisecond-synced (YRC) lines, then
//! merges same-timestamp translations and sorts by time. QRC input takes
//! the `QRCParser` branch instead. TTML goes through `parse_ttml`.
//!
//! Deliberately NOT ported: romanization (`katakanaToRomaji`,
//! `romanizeJapanese/Korean` — needs ICU transliteration) and script
//! detection (`isJapanese/isKorean/isChinese/isHindi`) — those need
//! Unicode script data, not a parser. TTML here is a subset of the
//! 840-line `TTMLParser`: `<p>`/`<span>` timing + text only, no agents,
//! tracks, styles, or region timing contexts.

use std::sync::OnceLock;

use atune_core::{AtuneError, Result};

#[derive(Debug, Clone, PartialEq)]
pub struct WordTimestamp {
    pub text: String,
    /// Seconds, as in Kotlin (`WordTimestamp.startTime` is a `Double`).
    pub start_time: f64,
    pub end_time: f64,
    pub is_background: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LyricsEntry {
    /// Milliseconds.
    pub time: i64,
    pub text: String,
    pub words: Option<Vec<WordTimestamp>>,
    pub agent: Option<String>,
    pub is_instrumental: bool,
    pub duration_ms: i64,
    pub provider_romanized_text: Option<String>,
    pub provider_romanized_words: Option<Vec<String>>,
    pub provider_romanized_language: Option<String>,
    pub provider_translation_text: Option<String>,
    pub is_rtl: Option<bool>,
    pub singers: Vec<String>,
}

impl LyricsEntry {
    pub fn new(time: i64, text: &str) -> Self {
        Self {
            time,
            text: text.to_string(),
            words: None,
            agent: None,
            is_instrumental: false,
            duration_ms: 0,
            provider_romanized_text: None,
            provider_romanized_words: None,
            provider_romanized_language: None,
            provider_translation_text: None,
            is_rtl: None,
            singers: Vec::new(),
        }
    }

    pub fn head() -> Self {
        Self::new(0, "")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LyricLine {
    pub start_ms: u64,
    pub text: String,
}

/// The `LyricsEntity.LYRICS_NOT_FOUND` sentinel.
pub const LYRICS_NOT_FOUND: &str = "LYRICS_NOT_FOUND";

const NBSP: char = '\u{a0}';
const MILLIS_PER_SECOND: f64 = 1000.0;
const DEFAULT_ENHANCED_WORD_DURATION_MS: i64 = 1000;
const INSTRUMENTAL_GAP_THRESHOLD_MS: i64 = 5000;
const INSTRUMENTAL_INTRO_START_MS: i64 = 1000;
const INSTRUMENTAL_OUTRO_VOCAL_TAIL_MS: i64 = 2500;

// Static patterns, covered by the tests below; a typo here is a
// programming error, not a runtime condition.
#[allow(clippy::expect_used)]
fn line_regex() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"^((?:\[\d{1,3}:\d{2}(?:[.:]\d{2,3})?\]\s*)+)(.*)$")
            .expect("static LINE_REGEX is valid")
    })
}

#[allow(clippy::expect_used)]
fn time_regex() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"\[(\d{1,3}):(\d{2})(?:[.:](\d{2,3}))?\]")
            .expect("static TIME_REGEX is valid")
    })
}

#[allow(clippy::expect_used)]
fn enhanced_word_regex() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"<(\d{1,3}):(\d{2})(?:[.:](\d{2,3}))?>")
            .expect("static ENHANCED_LRC_WORD_TIME_REGEX is valid")
    })
}

#[allow(clippy::expect_used)]
fn inline_ms_regex() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"<\d{1,8}(?:,\d{1,8})?>")
            .expect("static INLINE_MILLISECONDS_TIME_REGEX is valid")
    })
}

#[allow(clippy::expect_used)]
fn yrc_line_regex() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"^\[(\d{1,8}),\d{1,8}\](.*)$").expect("static YRC_LINE_REGEX is valid")
    })
}

#[allow(clippy::expect_used)]
fn yrc_word_regex() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"\(\d{1,8},\d{1,8}(?:,\d{1,8})?\)")
            .expect("static YRC_WORD_TIME_REGEX is valid")
    })
}

#[allow(clippy::expect_used)]
fn qrc_line_regex() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"^\[(\d{1,8}),(\d{1,8})\](.*)$").expect("static QRC line regex is valid")
    })
}

#[allow(clippy::expect_used)]
fn qrc_word_regex() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"(.*?)\((\d{1,8}),(\d{1,8})(?:,\d{1,8})?\)")
            .expect("static QRC word regex is valid")
    })
}

#[allow(clippy::expect_used)]
fn metadata_regex() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"^\[([A-Za-z]+):(.*)\]$").expect("static QRC metadata regex is valid")
    })
}

#[allow(clippy::expect_used)]
fn whitespace_regex() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"\s+").expect("static whitespace regex is valid"))
}

#[allow(clippy::expect_used)]
fn invisible_chars_regex() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new("[\u{200B}\u{200C}\u{200D}\u{2060}\u{00AD}]")
            .expect("static invisible-chars regex is valid")
    })
}

fn trim_ws(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || c == NBSP)
}

/// Parse one `[mm:ss.xx] text` LRC line. Returns `None` for non-timed lines.
///
/// Kept from the M1 skeleton (raw single-line helper). The faithful
/// entry point is [`parse_lyrics`], which trims and merges lines.
pub fn parse_lrc_line(line: &str) -> Option<LyricLine> {
    let line = line.strip_prefix('[')?;
    let (time, text) = line.split_once(']')?;
    let (min, sec) = time.split_once(':')?;
    let min: u64 = min.parse().ok()?;
    let sec: f64 = sec.parse().ok()?;
    let start_ms = min
        .saturating_mul(60_000)
        .saturating_add((sec * 1000.0) as u64);
    Some(LyricLine {
        start_ms,
        text: text.to_string(),
    })
}

/// `LyricsUtils.normalizeLyricsText`: strip BOM/invisible chars, trim,
/// unwrap ``` fences, unescape an escaped TTML document.
pub fn normalize_lyrics_text(lyrics: &str) -> String {
    let raw = invisible_chars_regex()
        .replace_all(&lyrics.replace('\u{feff}', ""), "")
        .into_owned();
    let raw = trim_ws(&raw);
    let unwrapped = strip_code_fence(raw);
    let normalized = if is_escaped_ttml(&unwrapped) {
        unwrapped
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&#39;", "'")
            .replace("&apos;", "'")
    } else {
        unwrapped
    };
    trim_ws(&normalized).to_string()
}

fn strip_code_fence(lyrics: &str) -> String {
    if !lyrics.starts_with("```") {
        return lyrics.to_string();
    }
    let lines: Vec<&str> = lyrics.lines().collect();
    if lines.len() <= 1 {
        return lyrics.to_string();
    }
    let mut body: Vec<&str> = lines.iter().skip(1).copied().collect();
    if body.last().is_some_and(|l| l.trim() == "```") {
        body.pop();
    }
    trim_ws(&body.join("\n")).to_string()
}

fn is_escaped_ttml(lyrics: &str) -> bool {
    let trimmed = lyrics.trim_start();
    trimmed.to_lowercase().starts_with("&lt;tt")
        || trimmed.to_lowercase().contains("&lt;tt")
        || (trimmed.contains("http://www.w3.org/ns/ttml")
            && trimmed.to_lowercase().contains("&lt;"))
}

/// `LyricsUtils.isTtml`.
pub fn is_ttml(lyrics: &str) -> bool {
    let trimmed = normalize_lyrics_text(lyrics);
    if !trimmed.starts_with('<') {
        return false;
    }
    let lower = trimmed.to_lowercase();
    lower.contains("<tt") || lower.contains("http://www.w3.org/ns/ttml")
}

/// `LyricsUtils.isLineSyncedLrc`.
pub fn is_line_synced_lrc(lyrics: &str) -> bool {
    if is_qrc(&normalize_lyrics_text(lyrics)) {
        return true;
    }
    lyrics.lines().any(|line| {
        let trimmed = line.trim();
        line_regex().is_match(trimmed) || yrc_line_regex().is_match(trimmed)
    })
}

/// `LyricsUtils.hasWordSyncedLyrics` (TTML branch uses the span check).
pub fn has_word_synced_lyrics(lyrics: &str) -> bool {
    let normalized = normalize_lyrics_text(lyrics);
    if is_qrc(&normalized) {
        return has_qrc_word_timings(&normalized);
    }
    if is_ttml(&normalized) {
        return parse_ttml(&normalized)
            .iter()
            .any(|e| e.words.as_ref().is_some_and(|w| !w.is_empty()));
    }
    normalized.lines().any(has_enhanced_word_timings)
}

/// `QRCParser.isQrc`: some line is `[start,dur]...` with word timings.
pub fn is_qrc(content: &str) -> bool {
    content.lines().any(|line| {
        let trimmed = line.trim();
        let Some(m) = qrc_line_regex().captures(trimmed) else {
            return false;
        };
        let body = m.get(3).map_or("", |g| g.as_str());
        qrc_word_regex().is_match(body)
    })
}

fn has_qrc_word_timings(content: &str) -> bool {
    is_qrc(content)
}

fn extract_lyric_content(content: &str) -> String {
    // QRC files sometimes wrap the lyrics in a LyricContent="..." attribute.
    let lower = content.to_lowercase();
    let Some(start) = lower.find("lyriccontent=\"") else {
        return content.to_string();
    };
    let after = &content[start + "LyricContent=\"".len()..];
    let Some(end) = after.find('"') else {
        return content.to_string();
    };
    after[..end].replace("\\n", "\n").replace("\\\"", "\"")
}

/// One QRC line: (text, start_ms, end_ms, words), where each word is
/// (text, start_ms, end_ms).
type QrcWord = (String, i64, i64);
type QrcLine = (String, i64, i64, Vec<QrcWord>);

/// `QRCParser.parseQrc` (agent/singer extraction omitted — see module docs).
pub fn parse_qrc(content: &str) -> Vec<LyricsEntry> {
    let lyric_content = extract_lyric_content(content);
    let mut lines: Vec<QrcLine> = Vec::new();
    for raw_line in lyric_content.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || metadata_regex().is_match(trimmed) {
            continue;
        }
        let Some(m) = qrc_line_regex().captures(trimmed) else {
            continue;
        };
        let start_ms: i64 = m.get(1).and_then(|g| g.as_str().parse().ok()).unwrap_or(0);
        let duration_ms: i64 = m.get(2).and_then(|g| g.as_str().parse().ok()).unwrap_or(0);
        let body = m.get(3).map_or("", |g| g.as_str());
        let words: Vec<(String, i64, i64)> = qrc_word_regex()
            .captures_iter(body)
            .filter_map(|w| {
                let text = w.get(1)?.as_str().to_string();
                let start: i64 = w.get(2)?.as_str().parse().ok()?;
                let dur: i64 = w.get(3)?.as_str().parse().ok()?;
                if text.is_empty() {
                    None
                } else {
                    Some((text, start, dur))
                }
            })
            .collect();
        if words.is_empty() {
            continue;
        }
        let text: String = words.iter().map(|(t, _, _)| t.as_str()).collect();
        lines.push((text, start_ms, duration_ms, words));
    }
    let mut out = Vec::new();
    for (index, (text, start_ms, duration_ms, words)) in lines.iter().enumerate() {
        let next_start = lines.get(index + 1).map(|(_, s, _, _)| *s);
        let fallback_end = words
            .last()
            .map(|(_, s, d)| s + d)
            .or(next_start)
            .unwrap_or(*start_ms);
        let line_end = if *duration_ms > 0 {
            start_ms + duration_ms
        } else if let Some(next) = next_start {
            next
        } else {
            fallback_end
        }
        .max(*start_ms);
        let parsed_words: Vec<WordTimestamp> = words
            .iter()
            .enumerate()
            .map(|(wi, (text, w_start, w_dur))| {
                let next_word_start = words.get(wi + 1).map(|(_, s, _)| *s);
                let word_end = if *w_dur > 0 {
                    w_start + w_dur
                } else if let Some(next) = next_word_start {
                    next
                } else {
                    line_end
                }
                .max(*w_start);
                WordTimestamp {
                    text: text.clone(),
                    start_time: *w_start as f64 / MILLIS_PER_SECOND,
                    end_time: word_end as f64 / MILLIS_PER_SECOND,
                    is_background: false,
                }
            })
            .collect();
        let mut entry = LyricsEntry::new(*start_ms, text.trim());
        entry.words = Some(parsed_words);
        entry.duration_ms = (line_end - start_ms).max(0);
        out.push(entry);
    }
    out
}

/// `LyricsUtils.parseTtml` — subset: `<p begin end>` lines with `<span
/// begin end>` words. Times accept `HH:MM:SS.mmm`, `MM:SS.mmm`, `Xs`,
/// and `Xms`.
pub fn parse_ttml(lyrics: &str) -> Vec<LyricsEntry> {
    let mut entries = Vec::new();
    let mut rest = normalize_lyrics_text(lyrics);
    while let Some(p_start) = rest.find("<p") {
        let Some(tag_end) = rest[p_start..].find('>') else {
            break;
        };
        let tag = &rest[p_start..p_start + tag_end + 1];
        let Some(close) = rest[p_start + tag_end + 1..].find("</p>") else {
            break;
        };
        let body = &rest[p_start + tag_end + 1..p_start + tag_end + 1 + close];
        let begin = attr(tag, "begin").and_then(|v| parse_ttml_time(&v));
        let end = attr(tag, "end")
            .and_then(|v| parse_ttml_time(&v))
            .or_else(|| {
                attr(tag, "dur")
                    .and_then(|v| parse_ttml_time(&v))
                    .and_then(|dur| begin.map(|b| b + dur))
            });
        let Some(start) = begin else {
            rest = rest[p_start + tag_end + 1 + close + 4..].to_string();
            continue;
        };
        let words = parse_ttml_spans(body);
        let text = strip_tags(body);
        let mut entry = LyricsEntry::new((start * MILLIS_PER_SECOND) as i64, &text);
        entry.words = if words.is_empty() { None } else { Some(words) };
        if let Some(end) = end {
            entry.duration_ms = ((end - start) * MILLIS_PER_SECOND) as i64;
        }
        entries.push(entry);
        rest = rest[p_start + tag_end + 1 + close + 4..].to_string();
    }
    entries.sort_by_key(|e| e.time);
    entries
}

fn attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_lowercase();
    let needle = format!("{name}=\"");
    let start = lower.find(&needle)? + needle.len();
    let end = tag[start..].find('"')?;
    Some(tag[start..start + end].to_string())
}

/// `TTMLParser.parseTime` (subset): offset times (`500ms`, `2s`),
/// colon times (`m:ss`, `h:mm:ss`, with `;` accepted as `:`), and
/// plain seconds (`61.636` — the form Apple TTML uses for sub-minute
/// times). Frame-based times (`h:mm:ss:ff`) are not supported: the
/// full Kotlin parser resolves those against the document's frame
/// rate. Times must be finite and non-negative, and (like Kotlin)
/// minutes/seconds after the first component must be below 60.
fn parse_ttml_time(value: &str) -> Option<f64> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    if let Some(ms) = value.strip_suffix("ms") {
        return ms
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && *v >= 0.0)
            .map(|v| v / MILLIS_PER_SECOND);
    }
    if let Some(sec) = value.strip_suffix('s') {
        return sec
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && *v >= 0.0);
    }
    let numbers: Vec<f64> = value
        .replace(';', ":")
        .split(':')
        .map(|part| part.parse::<f64>().ok())
        .collect::<Option<Vec<f64>>>()?;
    if numbers.iter().any(|v| !v.is_finite() || *v < 0.0) {
        return None;
    }
    if numbers.len() >= 2 && numbers.iter().skip(1).any(|v| *v >= 60.0) {
        return None;
    }
    match numbers.as_slice() {
        [seconds] => Some(*seconds),
        [minutes, seconds] => Some(minutes * 60.0 + seconds),
        [hours, minutes, seconds] => Some(hours * 3600.0 + minutes * 60.0 + seconds),
        _ => None,
    }
}

fn parse_ttml_spans(body: &str) -> Vec<WordTimestamp> {
    let mut words = Vec::new();
    let mut rest = body;
    while let Some(s_start) = rest.find("<span") {
        let Some(tag_end) = rest[s_start..].find('>') else {
            break;
        };
        let tag = &rest[s_start..s_start + tag_end + 1];
        let Some(close) = rest[s_start + tag_end + 1..].find("</span>") else {
            break;
        };
        let text = strip_tags(&rest[s_start + tag_end + 1..s_start + tag_end + 1 + close]);
        let begin = attr(tag, "begin").and_then(|v| parse_ttml_time(&v));
        let end = attr(tag, "end")
            .and_then(|v| parse_ttml_time(&v))
            .or_else(|| {
                attr(tag, "dur")
                    .and_then(|v| parse_ttml_time(&v))
                    .and_then(|dur| begin.map(|b| b + dur))
            });
        if let (Some(begin), Some(end)) = (begin, end) {
            if !text.is_empty() {
                words.push(WordTimestamp {
                    text,
                    start_time: begin,
                    end_time: end,
                    is_background: false,
                });
            }
        }
        rest = &rest[s_start + tag_end + 1 + close + 7..];
    }
    words
}

fn strip_tags(s: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    unescape_xml(&out)
}

fn unescape_xml(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
}

/// `LyricsUtils.parseLyrics`.
pub fn parse_lyrics(lyrics: &str) -> Vec<LyricsEntry> {
    let normalized = normalize_lyrics_text(lyrics);
    if is_qrc(&normalized) {
        return parse_qrc(&normalized);
    }
    let lines: Vec<&str> = normalized.lines().collect();
    let mut result: Vec<LyricsEntry> = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let line_start = first_line_timestamp_ms(line);
        let next_line_start = find_next_line_start_ms(&lines, index, line_start);
        let entries = parse_enhanced_lrc_line(line, next_line_start)
            .or_else(|| parse_line_synced_lrc_line(line))
            .or_else(|| parse_ms_synced_line(line));
        if let Some(entries) = entries {
            result.extend(entries);
        }
    }
    let mut merged = merge_line_synced_translations(result);
    merged.sort_by_key(|e| e.time);
    merged
}

fn parse_line_synced_lrc_line(line: &str) -> Option<Vec<LyricsEntry>> {
    if line.is_empty() {
        return None;
    }
    let caps = line_regex().captures(line.trim())?;
    let times = caps.get(1)?.as_str();
    let text = clean_inline_word_timing_text(caps.get(2)?.as_str());
    let entries: Vec<LyricsEntry> = time_regex()
        .captures_iter(times)
        .filter_map(|m| {
            let time = lrc_timestamp_ms(&m)?;
            Some(LyricsEntry::new(time, &text))
        })
        .collect();
    if entries.is_empty() {
        None
    } else {
        Some(entries)
    }
}

struct EnhancedWord {
    text: String,
    start_ms: i64,
    end_ms: Option<i64>,
}

fn parse_enhanced_lrc_line(
    line: &str,
    next_line_start_ms: Option<i64>,
) -> Option<Vec<LyricsEntry>> {
    let caps = line_regex().captures(line.trim())?;
    let raw_content = caps.get(2)?.as_str();
    let timing_matches: Vec<regex::Match> = enhanced_word_regex().find_iter(raw_content).collect();
    if timing_matches.is_empty() {
        return None;
    }
    let mut raw_words: Vec<EnhancedWord> = Vec::new();
    for (index, timing) in timing_matches.iter().enumerate() {
        let text_start = timing.end();
        let text_end = timing_matches
            .get(index + 1)
            .map(|m| m.start())
            .unwrap_or(raw_content.len());
        let mut text = raw_content.get(text_start..text_end)?.to_string();
        if index == 0 && timing.start() > 0 {
            text = format!("{}{}", raw_content.get(..timing.start())?, text);
        }
        if text.is_empty() {
            continue;
        }
        let start_ms = lrc_timestamp_ms_from(timing)?;
        let end_ms = timing_matches
            .get(index + 1)
            .and_then(lrc_timestamp_ms_from);
        if text.trim().is_empty() && !raw_words.is_empty() {
            if let Some(last) = raw_words.last_mut() {
                last.text.push_str(&text);
            }
        } else {
            raw_words.push(EnhancedWord {
                text,
                start_ms,
                end_ms,
            });
        }
    }
    if raw_words.is_empty() {
        return None;
    }
    let times_block = caps.get(1)?.as_str();
    let line_starts: Vec<i64> = time_regex()
        .captures_iter(times_block)
        .filter_map(|m| lrc_timestamp_ms(&m))
        .collect();
    if line_starts.is_empty() {
        return None;
    }
    let base = line_starts.first().copied()?;
    let visible_text = clean_inline_word_timing_text(raw_content);
    if visible_text.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    for (index, line_start) in line_starts.iter().enumerate() {
        let offset = line_start - base;
        let following = line_starts.get(index + 1).copied().or(next_line_start_ms);
        let words: Vec<WordTimestamp> = raw_words
            .iter()
            .map(|w| {
                let word_start = (w.start_ms + offset).max(0);
                let word_end = (w
                    .end_ms
                    .map(|e| e + offset)
                    .or(following)
                    .unwrap_or(word_start + DEFAULT_ENHANCED_WORD_DURATION_MS))
                .max(word_start + 1);
                WordTimestamp {
                    text: w.text.clone(),
                    start_time: word_start as f64 / MILLIS_PER_SECOND,
                    end_time: word_end as f64 / MILLIS_PER_SECOND,
                    is_background: false,
                }
            })
            .collect();
        let line_end = words
            .iter()
            .map(|w| (w.end_time * MILLIS_PER_SECOND) as i64)
            .max()
            .unwrap_or(*line_start);
        let mut entry = LyricsEntry::new(*line_start, &visible_text);
        entry.words = Some(words);
        entry.duration_ms = (line_end - line_start).max(1);
        out.push(entry);
    }
    Some(out)
}

fn has_enhanced_word_timings(line: &str) -> bool {
    let Some(caps) = line_regex().captures(line.trim()) else {
        return false;
    };
    let content = caps.get(2).map_or("", |g| g.as_str());
    let matches: Vec<regex::Match> = enhanced_word_regex().find_iter(content).collect();
    matches.iter().enumerate().any(|(index, m)| {
        let text_start = m.end();
        let text_end = matches
            .get(index + 1)
            .map(|n| n.start())
            .unwrap_or(content.len());
        text_start < text_end && !content.get(text_start..text_end).unwrap_or("").is_empty()
    })
}

fn first_line_timestamp_ms(line: &str) -> Option<i64> {
    let caps = line_regex().captures(line.trim())?;
    let times = caps.get(1)?.as_str();
    let m = time_regex().captures(times)?;
    lrc_timestamp_ms(&m)
}

fn find_next_line_start_ms(
    lines: &[&str],
    current: usize,
    current_start: Option<i64>,
) -> Option<i64> {
    for candidate in lines.iter().skip(current + 1) {
        let Some(time) = first_line_timestamp_ms(candidate) else {
            continue;
        };
        if current_start.is_none() || time > current_start.unwrap_or(0) {
            return Some(time);
        }
    }
    None
}

/// `[mm:ss.xx]` → milliseconds. Fraction: 1 digit ×100, 2 digits ×10,
/// 3 digits as-is; seconds must be 0..=59.
fn lrc_timestamp_ms(caps: &regex::Captures) -> Option<i64> {
    let minutes: i64 = caps.get(1)?.as_str().parse().ok()?;
    let seconds: i64 = caps.get(2)?.as_str().parse().ok()?;
    if !(0..=59).contains(&seconds) {
        return None;
    }
    let fraction = caps.get(3).map(|g| g.as_str()).unwrap_or("");
    let millis = match fraction.len() {
        0 => 0,
        1 => fraction.parse::<i64>().ok()? * 100,
        2 => fraction.parse::<i64>().ok()? * 10,
        3 => fraction.parse::<i64>().ok()?,
        _ => return None,
    };
    Some(minutes * 60_000 + seconds * 1000 + millis)
}

fn lrc_timestamp_ms_from(m: &regex::Match) -> Option<i64> {
    let text = m.as_str();
    let inner = text.trim_start_matches('<').trim_end_matches('>');
    let (min, rest) = inner.split_once(':')?;
    let minutes: i64 = min.parse().ok()?;
    let (sec, frac) = match rest.split_once(['.', ':']) {
        Some((s, f)) => (s, f),
        None => (rest, ""),
    };
    let seconds: i64 = sec.parse().ok()?;
    if !(0..=59).contains(&seconds) {
        return None;
    }
    let millis = match frac.len() {
        0 => 0,
        1 => frac.parse::<i64>().ok()? * 100,
        2 => frac.parse::<i64>().ok()? * 10,
        3 => frac.parse::<i64>().ok()?,
        _ => return None,
    };
    Some(minutes * 60_000 + seconds * 1000 + millis)
}

fn parse_ms_synced_line(line: &str) -> Option<Vec<LyricsEntry>> {
    if line.is_empty() {
        return None;
    }
    let caps = yrc_line_regex().captures(line.trim())?;
    let time: i64 = caps.get(1)?.as_str().parse().ok()?;
    let text = clean_inline_word_timing_text(caps.get(2)?.as_str());
    Some(vec![LyricsEntry::new(time, &text)])
}

fn merge_line_synced_translations(entries: Vec<LyricsEntry>) -> Vec<LyricsEntry> {
    let mut by_time: Vec<LyricsEntry> = Vec::new();
    for entry in entries {
        let Some(pos) = by_time.iter().position(|e| e.time == entry.time) else {
            by_time.push(entry);
            continue;
        };
        let existing_empty = by_time.get(pos).is_some_and(|e| e.text.trim().is_empty());
        if existing_empty && !entry.text.trim().is_empty() {
            let translation = by_time
                .get(pos)
                .and_then(|e| e.provider_translation_text.clone())
                .or_else(|| entry.provider_translation_text.clone());
            let mut replacement = entry.clone();
            replacement.provider_translation_text = translation;
            if let Some(slot) = by_time.get_mut(pos) {
                *slot = replacement;
            }
            continue;
        }
        if entry.text.trim().is_empty() {
            continue;
        }
        let translated = entry.text.split_whitespace().collect::<Vec<_>>().join(" ");
        if translated.is_empty() {
            continue;
        }
        let (existing_text, has_translation) = by_time
            .get(pos)
            .map(|e| (e.text.clone(), e.provider_translation_text.is_some()))
            .unwrap_or_default();
        if !translated.eq_ignore_ascii_case(existing_text.trim()) && !has_translation {
            if let Some(slot) = by_time.get_mut(pos) {
                slot.provider_translation_text = Some(translated);
            }
        }
    }
    by_time
}

fn clean_inline_word_timing_text(text: &str) -> String {
    let step1 = enhanced_word_regex().replace_all(text, "");
    let step2 = inline_ms_regex().replace_all(&step1, "");
    let step3 = yrc_word_regex().replace_all(&step2, "");
    let step4 = whitespace_regex().replace_all(&step3, " ");
    trim_ws(&step4).to_string()
}

/// `LyricsUtils.displayLyricsText`.
pub fn display_lyrics_text(lyrics: &str) -> String {
    let raw = normalize_lyrics_text(lyrics);
    if raw.is_empty() || raw == LYRICS_NOT_FOUND {
        return String::new();
    }
    let visible: Vec<String> = if is_ttml(&raw) {
        parse_ttml(&raw).into_iter().map(|e| e.text).collect()
    } else if is_line_synced_lrc(&raw) {
        parse_lyrics(&raw).into_iter().map(|e| e.text).collect()
    } else if raw.starts_with('<') {
        Vec::new()
    } else {
        raw.lines().map(clean_inline_word_timing_text).collect()
    };
    visible
        .into_iter()
        .map(|line| {
            let collapsed = whitespace_regex().replace_all(&line, " ");
            trim_ws(&collapsed).to_string()
        })
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// `LyricsUtils.hasMeaningfulLyricsContent`.
pub fn has_meaningful_lyrics_content(lyrics: &str) -> bool {
    !display_lyrics_text(lyrics).is_empty()
}

/// `LyricsUtils.lyricsOrNotFound`.
pub fn lyrics_or_not_found(lyrics: &str) -> String {
    let normalized = normalize_lyrics_text(lyrics);
    if has_meaningful_lyrics_content(&normalized) {
        normalized
    } else {
        LYRICS_NOT_FOUND.to_string()
    }
}

/// `LyricsUtils.insertInstrumentalBreaks`.
pub fn insert_instrumental_breaks(
    entries: &[LyricsEntry],
    song_duration_ms: i64,
) -> Vec<LyricsEntry> {
    if entries.is_empty() {
        return Vec::new();
    }
    let mut result: Vec<LyricsEntry> = Vec::new();
    if let Some(first) = entries
        .iter()
        .find(|e| e.time >= 0 && !e.text.trim().is_empty())
    {
        let intro_gap = first.time - INSTRUMENTAL_INTRO_START_MS;
        if intro_gap >= INSTRUMENTAL_GAP_THRESHOLD_MS {
            let mut intro = LyricsEntry::new(INSTRUMENTAL_INTRO_START_MS, "");
            intro.is_instrumental = true;
            intro.duration_ms = intro_gap;
            result.push(intro);
        }
    }
    result.extend(entries.iter().cloned());
    if song_duration_ms > 0 {
        if let Some(last) = entries.iter().rev().find(|e| !e.text.trim().is_empty()) {
            let outro_start = last.time + INSTRUMENTAL_OUTRO_VOCAL_TAIL_MS;
            let outro_duration = song_duration_ms - outro_start;
            if outro_duration >= INSTRUMENTAL_GAP_THRESHOLD_MS {
                let mut outro = LyricsEntry::new(outro_start, "");
                outro.is_instrumental = true;
                outro.duration_ms = outro_duration;
                result.push(outro);
            }
        }
    }
    result
}

/// `LyricsUtils.findCurrentLineIndex` — binary search, 300 ms lead.
pub fn find_current_line_index(lines: &[LyricsEntry], position: i64, lead_ms: i64) -> i64 {
    if lines.is_empty() {
        return -1;
    }
    let target = position + lead_ms;
    let mut low: i64 = 0;
    let mut high: i64 = lines.len() as i64 - 1;
    while low <= high {
        let mid = (low + high) / 2;
        let mid_time = lines.get(mid as usize).map_or(0, |e| e.time);
        if mid_time < target {
            low = mid + 1;
        } else {
            high = mid - 1;
        }
    }
    high.clamp(0, lines.len() as i64 - 1)
}

/// # Errors
/// Returns `AtuneError::NotImplemented` until M4 lands.
pub fn fetch_lyrics(
    _provider: crate::Provider,
    _title: &str,
    _artist: &str,
) -> Result<Vec<LyricLine>> {
    Err(AtuneError::NotImplemented("fetch_lyrics (M4)"))
}
