use std::collections::HashSet;
use std::io::Read;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use flate2::read::ZlibDecoder;
use hmac::{Hmac, Mac};
use parking_lot::Mutex;
use regex::Regex;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::Sha256;

use lastwave_core::{AppDatabase, clean_song_artist, clean_song_title, normalize_for_match};

type HmacSha256 = Hmac<Sha256>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LyricsProviderId {
    #[default]
    Auto,
    LastWave,
    LrcRed,
    AppleMusic,
    BetterLyrics,
    BetterLyricsPortato,
    Kugou,
    BiniLyrics,
    Musixmatch,
    Lrclib,
    LyricsPlus,
    Unison,
    YoutubeCaptions,
    YoutubeMusic,
    Megalobiz,
    Genius,
}

impl LyricsProviderId {
    pub const ALL: &'static [Self] = &[
        Self::Auto,
        Self::LastWave,
        Self::LrcRed,
        Self::AppleMusic,
        Self::BetterLyrics,
        Self::BetterLyricsPortato,
        Self::Kugou,
        Self::BiniLyrics,
        Self::Musixmatch,
        Self::Lrclib,
        Self::LyricsPlus,
        Self::Unison,
        Self::YoutubeCaptions,
        Self::YoutubeMusic,
        Self::Megalobiz,
        Self::Genius,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::LastWave => "lastwave",
            Self::LrcRed => "lrc_red",
            Self::AppleMusic => "apple_music",
            Self::BetterLyrics => "better_lyrics",
            Self::BetterLyricsPortato => "better_lyrics_portato",
            Self::Kugou => "kugou",
            Self::BiniLyrics => "bini_lyrics",
            Self::Musixmatch => "musixmatch",
            Self::Lrclib => "lrclib",
            Self::LyricsPlus => "lyrics_plus",
            Self::Unison => "unison",
            Self::YoutubeCaptions => "youtube_captions",
            Self::YoutubeMusic => "youtube_music",
            Self::Megalobiz => "megalobiz",
            Self::Genius => "genius",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::LastWave => "LastWave",
            Self::LrcRed => "lrc.red",
            Self::AppleMusic => "Apple Music",
            Self::BetterLyrics => "BetterLyrics",
            Self::BetterLyricsPortato => "QQ Karaoke",
            Self::Kugou => "Kugou",
            Self::BiniLyrics => "Syllable-Sync",
            Self::Musixmatch => "Catalog",
            Self::Lrclib => "LRCLIB",
            Self::LyricsPlus => "LyricsPlus",
            Self::Unison => "Unison",
            Self::YoutubeCaptions => "YouTube Captions",
            Self::YoutubeMusic => "YouTube Music",
            Self::Megalobiz => "Megalobiz",
            Self::Genius => "Genius",
        }
    }

    pub fn is_word_provider(self) -> bool {
        !matches!(
            self,
            Self::Auto
                | Self::Lrclib
                | Self::Musixmatch
                | Self::Megalobiz
                | Self::Genius
                | Self::YoutubeMusic
                | Self::YoutubeCaptions
        )
    }

    pub fn from_source_label(source: &str) -> Option<Self> {
        let s = source.to_lowercase();
        if s.starts_with("lastwave") {
            Some(Self::LastWave)
        } else if s.starts_with("lrc.red") {
            Some(Self::LrcRed)
        } else if s.contains("apple") {
            Some(Self::AppleMusic)
        } else if s.starts_with("qq karaoke") || s.starts_with("portato") {
            Some(Self::BetterLyricsPortato)
        } else if s.starts_with("betterlyrics") {
            Some(Self::BetterLyrics)
        } else if s.starts_with("kugou") {
            Some(Self::Kugou)
        } else if s.starts_with("syllable-sync") || s.starts_with("bini") {
            Some(Self::BiniLyrics)
        } else if s.starts_with("catalog") || s.starts_with("musixmatch") {
            Some(Self::Musixmatch)
        } else if s.contains("lrclib") {
            Some(Self::Lrclib)
        } else if s.starts_with("lyricsplus") {
            Some(Self::LyricsPlus)
        } else if s.starts_with("unison") {
            Some(Self::Unison)
        } else if s.starts_with("youtube captions") {
            Some(Self::YoutubeCaptions)
        } else if s.starts_with("youtube music") {
            Some(Self::YoutubeMusic)
        } else if s.starts_with("megalobiz") {
            Some(Self::Megalobiz)
        } else if s.starts_with("genius") {
            Some(Self::Genius)
        } else {
            None
        }
    }
}

impl std::fmt::Display for LyricsProviderId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.title())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LyricSyllable {
    pub time_ms: i64,
    pub duration_ms: i64,
    pub text: String,
    pub is_background: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LyricLine {
    pub time_ms: i64,
    pub duration_ms: i64,
    pub text: String,
    pub syllables: Vec<LyricSyllable>,
    pub transliteration: String,
    pub agent: Option<String>,
}

impl LyricLine {
    /// Returns progress [0.0..=1.0] through syllable `idx` at playback time `pos_ms`.
    pub fn syllable_progress(&self, idx: usize, pos_ms: i64) -> f32 {
        let Some(syl) = self.syllables.get(idx) else {
            return 0.0;
        };
        if pos_ms < syl.time_ms {
            return 0.0;
        }
        let next_start = self
            .syllables
            .get(idx + 1)
            .map(|n| n.time_ms)
            .filter(|&t| t > syl.time_ms);
        let dur = if syl.duration_ms > 0 {
            syl.duration_ms
        } else if let Some(ns) = next_start {
            (ns - syl.time_ms).max(120)
        } else if self.duration_ms > 0 {
            ((self.time_ms + self.duration_ms) - syl.time_ms).max(180)
        } else {
            350
        };
        ((pos_ms - syl.time_ms) as f32 / dur.max(1) as f32).clamp(0.0, 1.0)
    }

    pub fn normalize_syllable_durations(&mut self, next_line_ms: Option<i64>) {
        if self.duration_ms <= 0 {
            if let Some(next_ms) = next_line_ms.filter(|&m| m > self.time_ms) {
                self.duration_ms = (next_ms - self.time_ms).clamp(400, 8000);
            } else if let Some(last) = self.syllables.last() {
                let end = (last.time_ms + last.duration_ms.max(300)).max(self.time_ms + 800);
                self.duration_ms = end - self.time_ms;
            } else {
                self.duration_ms = 3200;
            }
        }
        let line_end = self.time_ms + self.duration_ms.max(400);
        let len = self.syllables.len();
        for i in 0..len {
            if self.syllables[i].duration_ms <= 0 {
                let start = self.syllables[i].time_ms;
                let inferred = if i + 1 < len {
                    (self.syllables[i + 1].time_ms - start).max(120)
                } else {
                    (line_end - start).max(200)
                };
                self.syllables[i].duration_ms = inferred;
            }
        }
    }
}

/// Splits `text` on UTF-8 char boundaries for character-by-character karaoke sweep.
/// Returns `(completed, transitioning_char, upcoming, active_char_fraction)`.
pub fn split_syllable_chars(text: &str, progress: f32) -> (&str, &str, &str, f32) {
    let p = progress.clamp(0.0, 1.0);
    if p <= 0.0 || text.is_empty() {
        return ("", "", text, 0.0);
    }
    if p >= 1.0 {
        return (text, "", "", 1.0);
    }
    let count = text.chars().count();
    if count == 0 {
        return ("", "", text, 0.0);
    }
    let scaled = p * count as f32;
    let lit = (scaled.floor() as usize).min(count);
    let frac = scaled.fract().clamp(0.0, 1.0);
    if lit >= count {
        return (text, "", "", 1.0);
    }
    let Some((active_start, active_ch)) = text.char_indices().nth(lit) else {
        return (text, "", "", 1.0);
    };
    let active_end = active_start + active_ch.len_utf8();
    (
        &text[..active_start],
        &text[active_start..active_end],
        &text[active_end..],
        frac,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VocalRole {
    LeadLeft,
    DuetRight,
    UnisonCenter,
    BackgroundSubline,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LyricLineGroup {
    pub lead_line: LyricLine,
    pub background_sublines: Vec<LyricLine>,
    pub role: VocalRole,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LyricStanza {
    pub time_ms: i64,
    pub duration_ms: i64,
    pub groups: Vec<LyricLineGroup>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LyricsResult {
    pub lines: Vec<LyricLine>,
    pub is_synced: bool,
    pub is_word_synced: bool,
    pub plain_lyrics: String,
    pub is_instrumental: bool,
    pub source: String,
}

impl LyricsResult {
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty() && self.plain_lyrics.trim().is_empty() && !self.is_instrumental
    }

    pub fn active_line_index(&self, position_ms: i64) -> Option<usize> {
        if !self.is_synced || self.lines.is_empty() {
            return None;
        }
        let mut active = None;
        for (i, line) in self.lines.iter().enumerate() {
            if line.time_ms <= position_ms + 120 {
                active = Some(i);
            } else {
                break;
            }
        }
        active
    }

    pub fn normalize_syllable_timings(&mut self) {
        let len = self.lines.len();
        for i in 0..len {
            let next_ms = self.lines.get(i + 1).map(|l| l.time_ms);
            self.lines[i].normalize_syllable_durations(next_ms);
        }
    }

    pub fn for_display_mode(&self, word_by_word: bool) -> Self {
        if word_by_word || !self.is_word_synced {
            let mut cloned = self.clone();
            if cloned.is_word_synced {
                cloned.normalize_syllable_timings();
            }
            return cloned;
        }
        Self {
            lines: self
                .lines
                .iter()
                .map(|l| LyricLine {
                    time_ms: l.time_ms,
                    duration_ms: l.duration_ms,
                    text: l.text.clone(),
                    syllables: Vec::new(),
                    transliteration: l.transliteration.clone(),
                    agent: l.agent.clone(),
                })
                .collect(),
            is_synced: self.is_synced,
            is_word_synced: false,
            plain_lyrics: self.plain_lyrics.clone(),
            is_instrumental: self.is_instrumental,
            source: self.source.clone(),
        }
    }
}

pub fn assemble_stanzas(raw_lines: &[LyricLine]) -> Vec<LyricStanza> {
    if raw_lines.is_empty() {
        return Vec::new();
    }
    let mut stanzas = Vec::new();
    let mut current_groups: Vec<LyricLineGroup> = Vec::new();
    let mut stanza_start_ms = raw_lines[0].time_ms;

    for (i, line) in raw_lines.iter().enumerate() {
        let prev = if i > 0 { Some(&raw_lines[i - 1]) } else { None };
        let is_stanza_break = prev
            .map(|p| line.time_ms - (p.time_ms + p.duration_ms.max(1000)) >= 2500)
            .unwrap_or(false);

        if is_stanza_break && !current_groups.is_empty() {
            let last = &current_groups[current_groups.len() - 1];
            let stanza_end_ms = last.lead_line.time_ms + last.lead_line.duration_ms;
            stanzas.push(LyricStanza {
                time_ms: stanza_start_ms,
                duration_ms: (stanza_end_ms - stanza_start_ms).max(0),
                groups: current_groups,
            });
            current_groups = Vec::new();
            stanza_start_ms = line.time_ms;
        }

        let text = line.text.trim();
        let is_bg = (!line.syllables.is_empty() && line.syllables.iter().all(|s| s.is_background))
            || (text.starts_with('(') && text.ends_with(')'));

        if is_bg && !current_groups.is_empty() {
            if let Some(last) = current_groups.last_mut() {
                last.background_sublines.push(line.clone());
            }
            continue;
        }

        let role = if line.agent.as_deref() == Some("v2")
            || text.starts_with("Vocalist 2:")
            || text.starts_with("Singer 2:")
            || text.contains("[v2]")
        {
            VocalRole::DuetRight
        } else if line
            .agent
            .as_deref()
            .map(|a| a.contains("both"))
            .unwrap_or(false)
            || text.starts_with("Both:")
            || text.starts_with("Chorus:")
            || text.contains("[all]")
        {
            VocalRole::UnisonCenter
        } else {
            VocalRole::LeadLeft
        };

        current_groups.push(LyricLineGroup {
            lead_line: line.clone(),
            background_sublines: Vec::new(),
            role,
        });
    }

    if !current_groups.is_empty() {
        let last = &current_groups[current_groups.len() - 1];
        let stanza_end_ms = last.lead_line.time_ms + last.lead_line.duration_ms;
        stanzas.push(LyricStanza {
            time_ms: stanza_start_ms,
            duration_ms: (stanza_end_ms - stanza_start_ms).max(0),
            groups: current_groups,
        });
    }
    stanzas
}

// -- Parsers ------------------------------------------------------------------

static LRC_TAG_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\[(\d{1,2}):(\d{2})(?:[.:](\d{1,3}))?\]").unwrap());
static ENHANCED_WORD_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"<(\d{1,2}):(\d{2})(?:[.:](\d{1,3}))?>([^<]*)").unwrap());
static KARAOKE_LINE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\[(\d{1,8}),(\d{1,8})\](.*)$").unwrap());
static KARAOKE_WORD_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\((\d{1,8}),(\d{1,8})(?:,\d{1,8})?\)([^()]*)").unwrap());
static KARAOKE_TIME_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\(\d{1,8},\d{1,8}(?:,\d{1,8})?\)").unwrap());

static KRC_OFFSET_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^\[offset:\s*([+-]?\d+)\s*\]").unwrap());
static KRC_LINE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\[(\d+),(\d+)\](.*)$").unwrap());
static KRC_SYLLABLE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"<(\d+),(\d+),\d+>([^<]*)").unwrap());
static KRC_CREDIT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*(?:lyrics\s*by|written\s*by|composed\s*by|produced\s*by|arranged\s*by|recorded\s*(?:at|by)|mixed\s*by|mastered\s*by|vocals?)\s*[:：]").unwrap()
});

static TTML_P_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?is)<(?:[a-zA-Z0-9_-]+:)?p\b([^>]*?)>(.*?)</(?:[a-zA-Z0-9_-]+:)?p>").unwrap()
});
static TTML_SPAN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?is)<(?:[a-zA-Z0-9_-]+:)?span\b([^>]*?)>(.*?)</(?:[a-zA-Z0-9_-]+:)?span>(\s*)")
        .unwrap()
});
static XML_TAG_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]+>").unwrap());
static ATTR_BEGIN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)(?:begin|start|startTime|from)=["']([^"']+)["']"#).unwrap()
});
static ATTR_END_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)(?:end|endTime|to)=["']([^"']+)["']"#).unwrap());
static ATTR_AGENT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)agent=["']([^"']+)["']"#).unwrap());

fn unescape_xml(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ")
}

fn parse_lrc_ts(mins: &str, secs: &str, frac: Option<&str>) -> i64 {
    let m: i64 = mins.parse().unwrap_or(0);
    let s: i64 = secs.parse().unwrap_or(0);
    let f = frac.unwrap_or("0");
    let ms = match f.len() {
        1 => f.parse::<i64>().unwrap_or(0) * 100,
        2 => f.parse::<i64>().unwrap_or(0) * 10,
        _ => f[..3.min(f.len())].parse::<i64>().unwrap_or(0),
    };
    (m * 60 + s) * 1000 + ms
}

pub fn parse_lrc(raw: &str) -> Vec<LyricLine> {
    let mut lines = Vec::new();
    for row in raw.lines() {
        let mut timestamps = Vec::new();
        for caps in LRC_TAG_RE.captures_iter(row) {
            timestamps.push(parse_lrc_ts(&caps[1], &caps[2], caps.get(3).map(|m| m.as_str())));
        }
        if timestamps.is_empty() {
            continue;
        }
        let text = LRC_TAG_RE.replace_all(row, "").trim().to_string();
        for ts in timestamps {
            lines.push(LyricLine {
                time_ms: ts,
                duration_ms: 0,
                text: text.clone(),
                syllables: Vec::new(),
                transliteration: String::new(),
                agent: None,
            });
        }
    }
    lines.sort_by_key(|l| l.time_ms);
    lines
}

pub fn parse_enhanced_lrc(raw: &str) -> Vec<LyricLine> {
    let mut lines = Vec::new();
    for row in raw.lines() {
        let Some(first_tag) = LRC_TAG_RE.captures(row) else {
            continue;
        };
        let line_ts = parse_lrc_ts(
            &first_tag[1],
            &first_tag[2],
            first_tag.get(3).map(|m| m.as_str()),
        );
        let body = LRC_TAG_RE.replace_all(row, "");
        let mut syllables = Vec::new();
        let mut full = String::new();
        for wcap in ENHANCED_WORD_RE.captures_iter(&body) {
            let ws = parse_lrc_ts(&wcap[1], &wcap[2], wcap.get(3).map(|m| m.as_str()));
            let wt = wcap[4].to_string();
            if !wt.trim().is_empty() {
                syllables.push(LyricSyllable {
                    time_ms: ws,
                    duration_ms: 0,
                    text: wt.clone(),
                    is_background: false,
                });
            }
            full.push_str(&wt);
        }
        if syllables.is_empty() {
            continue;
        }
        for i in 0..syllables.len().saturating_sub(1) {
            syllables[i].duration_ms = (syllables[i + 1].time_ms - syllables[i].time_ms).max(0);
        }
        lines.push(LyricLine {
            time_ms: line_ts,
            duration_ms: 0,
            text: full.trim().to_string(),
            syllables,
            transliteration: String::new(),
            agent: None,
        });
    }
    lines.sort_by_key(|l| l.time_ms);
    lines
}

pub fn parse_better_karaoke(raw: &str) -> Vec<LyricLine> {
    if !raw.contains('[') || !raw.contains('(') {
        return Vec::new();
    }
    let mut rows = Vec::new();
    for source in raw.lines() {
        let Some(m) = KARAOKE_LINE_RE.captures(source.trim()) else {
            continue;
        };
        let Ok(line_start) = m[1].parse::<i64>() else {
            continue;
        };
        let line_dur = m[2].parse::<i64>().unwrap_or(0).max(0);
        let body = &m[3];
        let mut words = Vec::new();
        for w in KARAOKE_WORD_RE.captures_iter(body) {
            let txt = unescape_xml(w[3].trim());
            if txt.is_empty() {
                continue;
            }
            let Ok(start_ms) = w[1].parse::<i64>() else {
                continue;
            };
            let dur_ms = w[2].parse::<i64>().unwrap_or(0).max(0);
            words.push(LyricSyllable {
                time_ms: start_ms,
                duration_ms: dur_ms,
                text: txt,
                is_background: false,
            });
        }
        if words.is_empty() {
            continue;
        }
        let text = unescape_xml(KARAOKE_TIME_RE.replace_all(body, "").trim());
        if text.is_empty() {
            continue;
        }
        rows.push(LyricLine {
            time_ms: line_start.min(words[0].time_ms),
            duration_ms: line_dur,
            text,
            syllables: words,
            transliteration: String::new(),
            agent: None,
        });
    }
    rows.sort_by_key(|l| l.time_ms);
    rows
}

fn parse_ttml_time(s: &str) -> i64 {
    let mut str_val = s.trim();
    if str_val.is_empty() {
        return 0;
    }
    if let Some(stripped) = str_val.strip_suffix("ms") {
        let val = stripped.trim();
        if !val.contains(':') {
            return val.parse::<f64>().unwrap_or(0.0).round() as i64;
        }
        str_val = val;
    } else if let Some(stripped) = str_val.strip_suffix('s') {
        str_val = stripped.trim();
    }
    if str_val.contains(':') {
        let mut total = 0.0_f64;
        let mut mult = 1.0_f64;
        for part in str_val.split(':').rev() {
            let n = part.parse::<f64>().unwrap_or(0.0);
            total += n * mult;
            mult *= 60.0;
        }
        (total * 1000.0).round() as i64
    } else {
        (str_val.parse::<f64>().unwrap_or(0.0) * 1000.0).round() as i64
    }
}

pub fn parse_ttml(ttml: &str) -> Vec<LyricLine> {
    let raw = if ttml.contains(r"\n") && !ttml.contains('\n') {
        ttml.replace(r"\r\n", "\n").replace(r"\n", "\n")
    } else {
        ttml.to_string()
    };

    let mut lines = Vec::new();
    for p in TTML_P_RE.captures_iter(&raw) {
        let p_attrs = &p[1];
        let inner = &p[2];
        let start = ATTR_BEGIN_RE
            .captures(p_attrs)
            .map(|c| parse_ttml_time(&c[1]))
            .unwrap_or(0);
        let end = ATTR_END_RE
            .captures(p_attrs)
            .map(|c| parse_ttml_time(&c[1]))
            .unwrap_or(0);
        let duration = (end - start).max(0);
        let agent = ATTR_AGENT_RE.captures(p_attrs).map(|c| c[1].to_string());

        let spans: Vec<_> = TTML_SPAN_RE.captures_iter(inner).collect();
        if spans.is_empty() {
            let text = unescape_xml(XML_TAG_RE.replace_all(inner, "").trim());
            if text.is_empty() {
                continue;
            }
            lines.push(LyricLine {
                time_ms: start,
                duration_ms: if duration > 0 { duration } else { 4000 },
                text,
                syllables: Vec::new(),
                transliteration: String::new(),
                agent,
            });
            continue;
        }

        let has_explicit_spaces = inner.contains("</span> ") || inner.contains("</span>\n");
        let mut syllables = Vec::new();
        let mut buf = String::new();
        let last_idx = spans.len() - 1;

        for (i, s) in spans.iter().enumerate() {
            let attrs = &s[1];
            let raw_content = &s[2];
            let trailing_space = &s[3];
            let is_bg = attrs.contains("role=\"x-bg\"");

            let b_cap = ATTR_BEGIN_RE.captures(attrs);
            let e_cap = ATTR_END_RE.captures(attrs);
            if let (Some(bc), Some(ec)) = (b_cap, e_cap) {
                let ws = parse_ttml_time(&bc[1]);
                let we = parse_ttml_time(&ec[1]);
                let wt = unescape_xml(&XML_TAG_RE.replace_all(raw_content, ""));
                let add_space = if has_explicit_spaces {
                    wt.ends_with(' ') || !trailing_space.is_empty()
                } else {
                    i < last_idx && !wt.ends_with(' ')
                };
                let syl_text = if add_space {
                    format!("{} ", wt.trim_end())
                } else {
                    wt.clone()
                };
                syllables.push(LyricSyllable {
                    time_ms: ws,
                    duration_ms: (we - ws).max(0),
                    text: if has_explicit_spaces {
                        syl_text.clone()
                    } else {
                        wt.trim().to_string()
                    },
                    is_background: is_bg,
                });
                buf.push_str(&syl_text);
            } else {
                for ispan in TTML_SPAN_RE.captures_iter(raw_content) {
                    let iattrs = &ispan[1];
                    if let (Some(ib), Some(ie)) =
                        (ATTR_BEGIN_RE.captures(iattrs), ATTR_END_RE.captures(iattrs))
                    {
                        let ws = parse_ttml_time(&ib[1]);
                        let we = parse_ttml_time(&ie[1]);
                        let wt = unescape_xml(&XML_TAG_RE.replace_all(&ispan[2], ""));
                        let syl_text = format!("{} ", wt.trim_end());
                        syllables.push(LyricSyllable {
                            time_ms: ws,
                            duration_ms: (we - ws).max(0),
                            text: syl_text.clone(),
                            is_background: is_bg,
                        });
                        buf.push_str(&syl_text);
                    }
                }
            }
        }

        let text = buf.trim().to_string();
        if text.is_empty() {
            continue;
        }
        lines.push(LyricLine {
            time_ms: start,
            duration_ms: duration,
            text,
            syllables,
            transliteration: String::new(),
            agent,
        });
    }
    lines.sort_by_key(|l| l.time_ms);
    lines
}

const KUGOU_KEY: [u8; 16] = [
    0x40, 0x47, 0x61, 0x77, 0x5e, 0x32, 0x74, 0x47, 0x51, 0x36, 0x31, 0x2d, 0xce, 0xd2, 0x6e,
    0x69,
];

pub fn decrypt_kugou_krc(base64_content: &str) -> Option<String> {
    let enc = BASE64.decode(base64_content.trim()).ok()?;
    if enc.len() <= 4 {
        return None;
    }
    let xored: Vec<u8> = enc[4..]
        .iter()
        .enumerate()
        .map(|(i, b)| b ^ KUGOU_KEY[i % KUGOU_KEY.len()])
        .collect();
    let mut decoder = ZlibDecoder::new(&xored[..]);
    let mut out = String::new();
    decoder.read_to_string(&mut out).ok()?;
    Some(out)
}

pub fn parse_kugou_krc(krc_text: &str) -> Vec<LyricLine> {
    let mut lines = Vec::new();
    let mut global_offset_ms = 0i64;
    let mut is_first_raw = true;

    for raw in krc_text.lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() || !trimmed.starts_with('[') {
            continue;
        }
        if let Some(om) = KRC_OFFSET_RE.captures(trimmed) {
            global_offset_ms = om[1].parse().unwrap_or(0);
            continue;
        }
        let Some(lm) = KRC_LINE_RE.captures(trimmed) else {
            continue;
        };
        let Ok(raw_start) = lm[1].parse::<i64>() else {
            continue;
        };
        let line_dur = lm[2].parse::<i64>().unwrap_or(0);
        let line_start = (raw_start + global_offset_ms).max(0);
        let content = &lm[3];

        let mut syllables: Vec<LyricSyllable> = Vec::new();
        let mut buf = String::new();
        for sm in KRC_SYLLABLE_RE.captures_iter(content) {
            let offset = sm[1].parse::<i64>().unwrap_or(0);
            let dur = sm[2].parse::<i64>().unwrap_or(0);
            let syl = &sm[3];
            if syl.trim().is_empty() {
                if let Some(last) = syllables.last_mut() {
                    if !last.text.ends_with(' ') {
                        last.text.push(' ');
                    }
                }
                buf.push_str(syl);
                continue;
            }
            syllables.push(LyricSyllable {
                time_ms: (line_start + offset).max(0),
                duration_ms: dur,
                text: syl.to_string(),
                is_background: false,
            });
            buf.push_str(syl);
        }

        let full = buf.trim().to_string();
        if !full.is_empty() && !syllables.is_empty() {
            let credit = KRC_CREDIT_RE.is_match(&full)
                || (is_first_raw && (full.contains(" - ") || full.contains(" – ")));
            is_first_raw = false;
            if credit {
                continue;
            }
            lines.push(LyricLine {
                time_ms: line_start,
                duration_ms: line_dur,
                text: full,
                syllables,
                transliteration: String::new(),
                agent: None,
            });
        }
    }
    lines.sort_by_key(|l| l.time_ms);
    lines
}

fn parse_better_document(raw: &str) -> Option<(Vec<LyricLine>, bool)> {
    let payload = unwrap_better_payload(raw)?;
    let lower = payload.to_lowercase();
    if lower.contains("<tt") || lower.contains("<p") || lower.contains("ns/ttml") {
        let ttml = parse_ttml(&payload);
        if !ttml.is_empty() {
            let word_synced = ttml.iter().any(|l| !l.syllables.is_empty());
            return Some((ttml, word_synced));
        }
    }
    let karaoke = parse_better_karaoke(&payload);
    if !karaoke.is_empty() {
        return Some((karaoke, true));
    }
    let enhanced = parse_enhanced_lrc(&payload);
    if !enhanced.is_empty() {
        return Some((enhanced, true));
    }
    let lrc = parse_lrc(&payload);
    if !lrc.is_empty() {
        return Some((lrc, false));
    }
    None
}

fn unwrap_better_payload(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return None;
    }
    if !trimmed.starts_with('{') && !trimmed.starts_with('[') {
        return Some(trimmed.to_string());
    }
    let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
        return Some(trimmed.to_string());
    };
    extract_better_content(&val).or_else(|| Some(trimmed.to_string()))
}

const BETTER_KEYS: &[&str] = &[
    "ttml", "ttmlContent", "lyrics", "lrc", "content", "text", "plainLyrics",
    "syncedLyrics", "line", "lines", "lyric", "data", "result", "response",
];

fn extract_better_content(val: &Value) -> Option<String> {
    match val {
        Value::String(s) => {
            let t = s.trim();
            if t.is_empty() {
                return None;
            }
            if (t.starts_with('{') || t.starts_with('['))
                && let Ok(inner) = serde_json::from_str::<Value>(t)
            {
                return extract_better_content(&inner).or_else(|| Some(t.to_string()));
            }
            Some(t.to_string())
        }
        Value::Array(arr) => {
            let joined: Vec<String> = arr.iter().filter_map(extract_better_content).collect();
            (!joined.is_empty()).then(|| joined.join("\n"))
        }
        Value::Object(map) => {
            if map.get("isError").and_then(Value::as_bool) == Some(true)
                || map.get("ok").and_then(Value::as_bool) == Some(false)
            {
                return None;
            }
            for k in BETTER_KEYS {
                if let Some(v) = map.get(*k) {
                    if let Some(found) = extract_better_content(v) {
                        return Some(found);
                    }
                }
            }
            None
        }
        _ => None,
    }
}

// -- Candidate Quality & Ranking ----------------------------------------------

fn is_placeholder(res: &LyricsResult) -> bool {
    let texts: Vec<String> = if !res.lines.is_empty() {
        res.lines
            .iter()
            .map(|l| l.text.trim().to_lowercase())
            .filter(|t| !t.is_empty())
            .collect()
    } else {
        res.plain_lyrics
            .lines()
            .map(|l| l.trim().to_lowercase())
            .filter(|t| !t.is_empty())
            .collect()
    };
    if texts.is_empty() {
        return false;
    }
    texts.iter().all(|t| {
        matches!(
            t.as_str(),
            "instrumental" | "[instrumental]" | "(instrumental)" | "♪" | "♫"
        )
    })
}

fn looks_like_thin_loop(res: &LyricsResult) -> bool {
    if res.is_instrumental {
        return false;
    }
    let total = res.lines.iter().filter(|l| !l.text.trim().is_empty()).count();
    if total < 10 {
        return false;
    }
    let unique: HashSet<String> = res
        .lines
        .iter()
        .map(|l| normalize_for_match(&l.text))
        .filter(|s| !s.is_empty())
        .collect();
    unique.len() <= 8 && (unique.len() as f32 / total as f32) <= 0.45
}

fn duration_plausible(lines: &[LyricLine], duration_sec: Option<u64>) -> bool {
    let Some(dur) = duration_sec.filter(|&d| d > 0) else {
        return true;
    };
    let last_ms = lines
        .iter()
        .map(|l| l.time_ms + l.duration_ms)
        .max()
        .unwrap_or(0);
    if last_ms <= 0 {
        return true;
    }
    let last_sec = (last_ms / 1000) as u64;
    last_sec <= dur + 35
}

pub fn is_better_candidate(new_res: &LyricsResult, cur: &LyricsResult, query_title: &str) -> bool {
    if new_res.is_word_synced && !cur.is_word_synced {
        return true;
    }
    if !new_res.is_word_synced && cur.is_word_synced {
        return false;
    }
    let new_ph = is_placeholder(new_res);
    let cur_ph = is_placeholder(cur);
    if !new_ph && cur_ph {
        return true;
    }
    if new_ph && !cur_ph {
        return false;
    }
    if new_res.is_synced && !cur.is_synced {
        return true;
    }
    if !new_res.is_synced && cur.is_synced {
        return false;
    }
    let new_thin = looks_like_thin_loop(new_res);
    let cur_thin = looks_like_thin_loop(cur);
    if !new_thin && cur_thin {
        return true;
    }
    if new_thin && !cur_thin {
        return false;
    }
    let qt = normalize_for_match(&clean_song_title(query_title));
    if qt.len() >= 6 {
        let new_blob = normalize_for_match(&new_res.plain_lyrics);
        let cur_blob = normalize_for_match(&cur.plain_lyrics);
        let nm = new_blob.contains(&qt);
        let cm = cur_blob.contains(&qt);
        if nm && !cm {
            return true;
        }
        if !nm && cm {
            return false;
        }
    }
    let new_apple = new_res.source.to_lowercase().contains("apple");
    let cur_apple = cur.source.to_lowercase().contains("apple");
    if new_apple && !cur_apple {
        return true;
    }
    if !new_apple && cur_apple {
        return false;
    }
    new_res.lines.len() > (cur.lines.len() * 13 / 10)
}

// -- Orchestrator with Staggered Multi-Provider Race --------------------------

const DESKTOP_UA: &str = "LastWave-Desktop/1.0 (https://github.com/clash-projects/lastwave-desktop)";

#[derive(Clone)]
pub struct LyricsRepository {
    http: Client,
    db: Option<AppDatabase>,
    mxm_token: Arc<Mutex<Option<String>>>,
}

impl LyricsRepository {
    pub fn new(db: Option<AppDatabase>) -> Self {
        let http = Client::builder()
            .user_agent(DESKTOP_UA)
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap_or_else(|_| Client::new());
        Self {
            http,
            db,
            mxm_token: Arc::new(Mutex::new(None)),
        }
    }

    pub async fn fetch_lyrics(
        &self,
        title: &str,
        artist: &str,
        album: &str,
        duration_sec: Option<u64>,
    ) -> Result<LyricsResult> {
        self.fetch_lyrics_with_options(
            title,
            artist,
            album,
            duration_sec,
            LyricsProviderId::Auto,
            &HashSet::new(),
            true,
            false,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn fetch_lyrics_with_options(
        &self,
        title: &str,
        artist: &str,
        album: &str,
        duration_sec: Option<u64>,
        preferred: LyricsProviderId,
        excludes: &HashSet<LyricsProviderId>,
        word_by_word: bool,
        force_refresh: bool,
    ) -> Result<LyricsResult> {
        let clean_t = clean_song_title(title);
        let clean_a = clean_song_artist(artist);
        let cache_key = format!(
            "lyrics_v2|{}|{}|{}|{}",
            clean_t.to_lowercase(),
            clean_a.to_lowercase(),
            preferred.id(),
            word_by_word
        );

        if !force_refresh && excludes.is_empty() {
            if let Some(db) = &self.db {
                if let Some((cached_json, saved_at_ms)) = db.cache_get(&cache_key) {
                    if let Ok(parsed) = serde_json::from_str::<LyricsResult>(&cached_json) {
                        let now_ms = SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .map(|d| d.as_millis() as i64)
                            .unwrap_or(0);
                        let fresh_fallback =
                            saved_at_ms > 0 && now_ms.saturating_sub(saved_at_ms) < 24 * 3600 * 1000;
                        if !parsed.is_empty()
                            && (!word_by_word || parsed.is_word_synced || fresh_fallback)
                        {
                            return Ok(parsed.for_display_mode(word_by_word));
                        }
                    }
                }
            }
        }

        let mut best_line: Option<LyricsResult> = None;

        // 1. Honor explicit provider preference first
        if preferred != LyricsProviderId::Auto && !excludes.contains(&preferred) {
            if let Ok(Some(res)) = tokio::time::timeout(
                Duration::from_secs(4),
                self.fetch_from_provider(preferred, &clean_t, &clean_a, album, duration_sec),
            )
            .await
            {
                if !res.is_empty() && duration_plausible(&res.lines, duration_sec) {
                    if (res.is_word_synced && word_by_word) || (res.is_synced && !word_by_word) {
                        self.store_cache(&cache_key, &res);
                        return Ok(res.for_display_mode(word_by_word));
                    }
                    best_line = Some(res);
                }
            }
        }

        // 2. Staggered 3-wave LastWave provider race (12s total budget):
        //    Wave 0: lastwave, apple_music, lrclib
        //    Wave 1 (+1.5s): lrc_red, better_lyrics, lyrics_plus, unison
        //    Wave 2 (+3.0s): better_lyrics_portato, bini_lyrics, kugou
        const WAVES: &[&[LyricsProviderId]] = &[
            &[
                LyricsProviderId::LastWave,
                LyricsProviderId::AppleMusic,
                LyricsProviderId::Lrclib,
            ],
            &[
                LyricsProviderId::LrcRed,
                LyricsProviderId::BetterLyrics,
                LyricsProviderId::LyricsPlus,
                LyricsProviderId::Unison,
            ],
            &[
                LyricsProviderId::BetterLyricsPortato,
                LyricsProviderId::BiniLyrics,
                LyricsProviderId::Kugou,
            ],
        ];

        let mut join_set = tokio::task::JoinSet::new();
        for (wave_idx, wave) in WAVES.iter().enumerate() {
            for &pid in *wave {
                if excludes.contains(&pid) {
                    continue;
                }
                let repo = self.clone();
                let t = clean_t.clone();
                let a = clean_a.clone();
                let al = album.to_string();
                join_set.spawn(async move {
                    if wave_idx > 0 {
                        tokio::time::sleep(Duration::from_millis(1500 * wave_idx as u64)).await;
                    }
                    repo.fetch_from_provider(pid, &t, &a, &al, duration_sec)
                        .await
                });
            }
        }

        let deadline = tokio::time::sleep(Duration::from_secs(12));
        tokio::pin!(deadline);

        loop {
            tokio::select! {
                _ = &mut deadline => break,
                next = join_set.join_next() => {
                    let Some(joined) = next else { break };
                    let Ok(Some(res)) = joined else { continue };
                    if res.is_empty() || !duration_plausible(&res.lines, duration_sec) {
                        continue;
                    }
                    if word_by_word && res.is_word_synced && !is_placeholder(&res) && !looks_like_thin_loop(&res) {
                        join_set.abort_all();
                        self.store_cache(&cache_key, &res);
                        return Ok(res);
                    }
                    if best_line
                        .as_ref()
                        .map(|cur| is_better_candidate(&res, cur, &clean_t))
                        .unwrap_or(true)
                    {
                        best_line = Some(res.clone());
                    }
                    if !word_by_word && res.is_synced {
                        join_set.abort_all();
                        self.store_cache(&cache_key, &res);
                        return Ok(res);
                    }
                }
            }
        }
        join_set.abort_all();

        if let Some(ref settled) = best_line {
            if settled.is_synced {
                self.store_cache(&cache_key, settled);
                return Ok(settled.for_display_mode(word_by_word));
            }
        }

        // 3. Post-race catalogue fallbacks: Musixmatch -> Megalobiz -> Plain -> Genius
        for fallback_id in [
            LyricsProviderId::Musixmatch,
            LyricsProviderId::Megalobiz,
            LyricsProviderId::Genius,
        ] {
            if excludes.contains(&fallback_id) {
                continue;
            }
            if let Some(res) = self
                .fetch_from_provider(fallback_id, &clean_t, &clean_a, album, duration_sec)
                .await
            {
                if !res.is_empty() && duration_plausible(&res.lines, duration_sec) {
                    self.store_cache(&cache_key, &res);
                    return Ok(res.for_display_mode(word_by_word));
                }
            }
        }

        if let Some(settled) = best_line {
            self.store_cache(&cache_key, &settled);
            return Ok(settled.for_display_mode(word_by_word));
        }

        Ok(LyricsResult::default())
    }

    fn store_cache(&self, key: &str, res: &LyricsResult) {
        if res.is_empty() {
            return;
        }
        if let Some(db) = &self.db {
            if let Ok(json) = serde_json::to_string(res) {
                db.cache_put(key, "lyrics", &json);
            }
        }
    }

    async fn fetch_from_provider(
        &self,
        id: LyricsProviderId,
        title: &str,
        artist: &str,
        album: &str,
        duration_sec: Option<u64>,
    ) -> Option<LyricsResult> {
        let mut res = match id {
            LyricsProviderId::LastWave => {
                self.fetch_lastwave(title, artist, album, duration_sec).await
            }
            LyricsProviderId::AppleMusic => {
                self.fetch_apple_music(title, artist, duration_sec).await
            }
            LyricsProviderId::Lrclib => self.fetch_lrclib(title, artist, album, duration_sec).await,
            LyricsProviderId::LrcRed => self.fetch_lrc_red(title, artist, album, duration_sec).await,
            LyricsProviderId::BetterLyrics => {
                self.fetch_better_lyrics(title, artist, album, duration_sec)
                    .await
            }
            LyricsProviderId::BetterLyricsPortato => {
                self.fetch_portato(title, artist, album, duration_sec).await
            }
            LyricsProviderId::BiniLyrics => {
                self.fetch_bini_lyrics(title, artist, album, duration_sec).await
            }
            LyricsProviderId::LyricsPlus => {
                self.fetch_lyrics_plus(title, artist, album, duration_sec).await
            }
            LyricsProviderId::Unison => self.fetch_unison(title, artist, album, duration_sec).await,
            LyricsProviderId::Kugou => self.fetch_kugou(title, artist, duration_sec).await,
            LyricsProviderId::Musixmatch => {
                self.fetch_musixmatch(title, artist, duration_sec).await
            }
            LyricsProviderId::Megalobiz => self.fetch_megalobiz(title, artist).await,
            LyricsProviderId::Genius => self.fetch_genius(title, artist).await,
            LyricsProviderId::Auto
            | LyricsProviderId::YoutubeCaptions
            | LyricsProviderId::YoutubeMusic => None,
        }?;
        res.normalize_syllable_timings();
        Some(res)
    }

    async fn fetch_lastwave(
        &self,
        title: &str,
        artist: &str,
        album: &str,
        duration_sec: Option<u64>,
    ) -> Option<LyricsResult> {
        let mut qp = vec![("title", title.to_string())];
        if !artist.is_empty() {
            qp.push(("artist", artist.to_string()));
        }
        if !album.is_empty() {
            qp.push(("album", album.to_string()));
        }
        if let Some(d) = duration_sec.filter(|&x| x > 0) {
            qp.push(("duration", d.to_string()));
        }
        let body = self
            .http
            .get("https://lyrics-api.boidu.dev/lastwave/lyrics")
            .query(&qp)
            .send()
            .await
            .ok()?
            .text()
            .await
            .ok()?;
        let (lines, word) = parse_better_document(&body)?;
        Some(LyricsResult {
            plain_lyrics: lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n"),
            lines,
            is_synced: true,
            is_word_synced: word,
            is_instrumental: false,
            source: if word {
                "LastWave (Word-Sync)"
            } else {
                "LastWave (Line-Sync)"
            }
            .into(),
        })
    }

    async fn fetch_apple_music(
        &self,
        title: &str,
        artist: &str,
        duration_sec: Option<u64>,
    ) -> Option<LyricsResult> {
        let res_txt = self
            .http
            .get("https://itunes.apple.com/search")
            .query(&[
                ("term", format!("{artist} {title}")),
                ("media", "music".into()),
                ("entity", "song".into()),
                ("limit", "10".into()),
            ])
            .send()
            .await
            .ok()?
            .text()
            .await
            .ok()?;
        let decoded: Value = serde_json::from_str(&res_txt).ok()?;
        let results = decoded.get("results").and_then(Value::as_array)?;
        let req_t = normalize_for_match(title);
        let req_a = normalize_for_match(artist);
        let target_ms = duration_sec.unwrap_or(0) as i64 * 1000;

        let mut track_ids: Vec<(i32, String)> = Vec::new();
        for item in results {
            let Some(id) = item.get("trackId").and_then(Value::as_i64) else {
                continue;
            };
            let rt = normalize_for_match(item.get("trackName").and_then(Value::as_str).unwrap_or(""));
            let ra = normalize_for_match(item.get("artistName").and_then(Value::as_str).unwrap_or(""));
            if !rt.contains(&req_t) && !req_t.contains(&rt) {
                continue;
            }
            if !req_a.is_empty() && !ra.contains(&req_a) && !req_a.contains(&ra) {
                continue;
            }
            let mut score = 10;
            if let Some(ms) = item.get("trackTimeMillis").and_then(Value::as_i64) {
                if target_ms > 0 && ms > 0 {
                    let diff = (ms - target_ms).abs();
                    if diff > 25_000 {
                        continue;
                    }
                    if diff <= 4000 {
                        score += 3;
                    }
                }
            }
            track_ids.push((score, id.to_string()));
        }
        track_ids.sort_by(|a, b| b.0.cmp(&a.0));

        for (_, tid) in track_ids.into_iter().take(3) {
            let Ok(resp) = self
                .http
                .get("https://lyrics.paxsenix.org/apple-music/lyrics")
                .query(&[("id", &tid)])
                .send()
                .await
            else {
                continue;
            };
            let Ok(json) = resp.json::<Value>().await else {
                continue;
            };
            if let Some(parsed) = parse_apple_paxsenix(&json) {
                if !parsed.is_empty() && !is_placeholder(&parsed) {
                    return Some(parsed);
                }
            }
        }
        None
    }

    async fn fetch_lrclib(
        &self,
        title: &str,
        artist: &str,
        album: &str,
        duration_sec: Option<u64>,
    ) -> Option<LyricsResult> {
        let mut req = self
            .http
            .get("https://lrclib.net/api/get")
            .query(&[("track_name", title), ("artist_name", artist)]);
        if !album.is_empty() {
            req = req.query(&[("album_name", album)]);
        }
        if let Some(d) = duration_sec.filter(|&x| x > 0) {
            req = req.query(&[("duration", d.to_string())]);
        }
        if let Ok(resp) = req.send().await {
            if resp.status().is_success() {
                if let Ok(json) = resp.json::<Value>().await {
                    let parsed = parse_lrclib_entry(&json);
                    if !parsed.is_empty() {
                        return Some(parsed);
                    }
                }
            }
        }
        let arr: Vec<Value> = self
            .http
            .get("https://lrclib.net/api/search")
            .query(&[("q", format!("{artist} {title}"))])
            .send()
            .await
            .ok()?
            .json()
            .await
            .ok()?;
        arr.first().map(parse_lrclib_entry).filter(|r| !r.is_empty())
    }

    async fn fetch_better_lyrics(
        &self,
        title: &str,
        artist: &str,
        album: &str,
        duration_sec: Option<u64>,
    ) -> Option<LyricsResult> {
        for base in [
            "https://lyrics-api.boidu.dev/getLyrics",
            "https://lyrics-api.boidu.dev/ttml/getLyrics",
            "https://lyrics-api.boidu.dev/qq/getLyrics",
        ] {
            let mut qp = vec![("s", title.to_string()), ("a", artist.to_string())];
            if let Some(d) = duration_sec.filter(|&x| x > 0) {
                qp.push(("d", d.to_string()));
            }
            if !album.is_empty() {
                qp.push(("al", album.to_string()));
            }
            if let Ok(resp) = self.http.get(base).query(&qp).send().await {
                if let Ok(body) = resp.text().await {
                    if let Some((lines, word)) = parse_better_document(&body) {
                        return Some(LyricsResult {
                            plain_lyrics: lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n"),
                            lines,
                            is_synced: true,
                            is_word_synced: word,
                            is_instrumental: false,
                            source: if word {
                                "BetterLyrics (Word-Sync)"
                            } else {
                                "BetterLyrics (Line-Sync)"
                            }
                            .into(),
                        });
                    }
                }
            }
        }
        None
    }

    async fn fetch_portato(
        &self,
        title: &str,
        artist: &str,
        album: &str,
        duration_sec: Option<u64>,
    ) -> Option<LyricsResult> {
        let mut qp = vec![("s", title.to_string()), ("a", artist.to_string())];
        if let Some(d) = duration_sec.filter(|&x| x > 0) {
            qp.push(("d", d.to_string()));
        }
        if !album.is_empty() {
            qp.push(("al", album.to_string()));
        }
        let body = self
            .http
            .get("https://lyrics-api.boidu.dev/qq/getLyrics")
            .query(&qp)
            .send()
            .await
            .ok()?
            .text()
            .await
            .ok()?;
        let (lines, word) = parse_better_document(&body)?;
        Some(LyricsResult {
            plain_lyrics: lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n"),
            lines,
            is_synced: true,
            is_word_synced: word,
            is_instrumental: false,
            source: if word {
                "QQ Karaoke (Word-Sync)"
            } else {
                "QQ Karaoke (Line-Sync)"
            }
            .into(),
        })
    }

    async fn fetch_lrc_red(
        &self,
        title: &str,
        artist: &str,
        album: &str,
        duration_sec: Option<u64>,
    ) -> Option<LyricsResult> {
        self.fetch_ttml_catalog(
            "https://lrc.red/api/v1",
            title,
            artist,
            album,
            duration_sec,
            "Lrc.Red",
        )
        .await
    }

    async fn fetch_bini_lyrics(
        &self,
        title: &str,
        artist: &str,
        album: &str,
        duration_sec: Option<u64>,
    ) -> Option<LyricsResult> {
        self.fetch_ttml_catalog(
            "https://lyrics-api.binimum.org/",
            title,
            artist,
            album,
            duration_sec,
            "Syllable-Sync",
        )
        .await
    }

    async fn fetch_ttml_catalog(
        &self,
        endpoint: &str,
        title: &str,
        artist: &str,
        album: &str,
        duration_sec: Option<u64>,
        source_prefix: &str,
    ) -> Option<LyricsResult> {
        let mut qp = vec![("track", title.to_string()), ("artist", artist.to_string())];
        if !album.is_empty() {
            qp.push(("album", album.to_string()));
        }
        if let Some(d) = duration_sec.filter(|&x| x > 0) {
            qp.push(("duration", d.to_string()));
        }
        let json: Value = self
            .http
            .get(endpoint)
            .query(&qp)
            .send()
            .await
            .ok()?
            .json()
            .await
            .ok()?;
        let results = json.get("results").and_then(Value::as_array)?;
        let req_t = normalize_for_match(title);
        let req_a = normalize_for_match(artist);

        let mut best_url: Option<(i32, bool, String)> = None;
        for hit in results {
            let tn = normalize_for_match(hit.get("track_name").and_then(Value::as_str).unwrap_or(""));
            let an = normalize_for_match(hit.get("artist_name").and_then(Value::as_str).unwrap_or(""));
            let Some(url) = hit.get("lyricsUrl").and_then(Value::as_str) else {
                continue;
            };
            let mut score = 0;
            if tn == req_t {
                score += 3;
            } else if tn.contains(&req_t) || req_t.contains(&tn) {
                score += 1;
            }
            if an == req_a || an.contains(&req_a) || req_a.contains(&an) {
                score += 2;
            }
            if score < 3 {
                continue;
            }
            let word = hit
                .get("timing_type")
                .and_then(Value::as_str)
                .map(|s| s.eq_ignore_ascii_case("word"))
                .unwrap_or(false);
            if best_url.as_ref().map(|b| score > b.0).unwrap_or(true) {
                best_url = Some((score, word, url.to_string()));
            }
        }
        let (_, word_hint, doc_url) = best_url?;
        let ttml = self.http.get(&doc_url).send().await.ok()?.text().await.ok()?;
        let lines = parse_ttml(&ttml);
        if lines.is_empty() {
            return None;
        }
        let word = word_hint || lines.iter().any(|l| !l.syllables.is_empty());
        Some(LyricsResult {
            plain_lyrics: lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n"),
            lines,
            is_synced: true,
            is_word_synced: word,
            is_instrumental: false,
            source: format!(
                "{source_prefix} ({})",
                if word { "Word-Sync" } else { "Line-Sync" }
            ),
        })
    }

    async fn fetch_lyrics_plus(
        &self,
        title: &str,
        artist: &str,
        album: &str,
        duration_sec: Option<u64>,
    ) -> Option<LyricsResult> {
        const MIRRORS: &[&str] = &[
            "https://lyricsplus.prjktla.my.id",
            "https://lyricsplus.atomix.one",
            "https://lyricsplus.binimum.org",
            "https://lyricsplus.prjktla.workers.dev",
            "https://lyricsplus-seven.vercel.app",
            "https://lyrics-plus-backend.vercel.app",
        ];
        for host in MIRRORS {
            let mut qp = vec![("title", title.to_string()), ("artist", artist.to_string())];
            if let Some(d) = duration_sec.filter(|&x| x > 0) {
                qp.push(("duration", d.to_string()));
            }
            if !album.is_empty() {
                qp.push(("album", album.to_string()));
            }
            let Ok(resp) = self.http.get(format!("{host}/v2/lyrics/get")).query(&qp).send().await else {
                continue;
            };
            let Ok(data) = resp.json::<Value>().await else {
                continue;
            };
            let Some(arr) = data.get("lyrics").and_then(Value::as_array) else {
                continue;
            };
            let mut lines = Vec::new();
            for item in arr {
                let Some(time) = item.get("time").and_then(Value::as_i64) else {
                    continue;
                };
                let dur = item.get("duration").and_then(Value::as_i64).unwrap_or(0);
                let mut syllables = Vec::new();
                if let Some(syls) = item.get("syllabus").and_then(Value::as_array) {
                    for s in syls {
                        let txt = s.get("text").and_then(Value::as_str).unwrap_or("").to_string();
                        let st = s.get("time").and_then(Value::as_i64).unwrap_or(time);
                        let sd = s.get("duration").and_then(Value::as_i64).unwrap_or(0);
                        if !txt.trim().is_empty() {
                            syllables.push(LyricSyllable {
                                time_ms: st,
                                duration_ms: sd,
                                text: txt,
                                is_background: false,
                            });
                        }
                    }
                }
                let text = item
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let line_text = if !text.is_empty() {
                    text
                } else {
                    syllables.iter().map(|s| s.text.as_str()).collect::<Vec<_>>().join(" ")
                };
                if !line_text.is_empty() {
                    lines.push(LyricLine {
                        time_ms: time,
                        duration_ms: dur,
                        text: line_text,
                        syllables,
                        transliteration: String::new(),
                        agent: None,
                    });
                }
            }
            if !lines.is_empty() {
                let word = lines.iter().any(|l| !l.syllables.is_empty());
                return Some(LyricsResult {
                    plain_lyrics: lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n"),
                    lines,
                    is_synced: true,
                    is_word_synced: word,
                    is_instrumental: false,
                    source: if word {
                        "LyricsPlus (Word-Sync)"
                    } else {
                        "LyricsPlus (Line-Sync)"
                    }
                    .into(),
                });
            }
        }
        None
    }

    async fn fetch_unison(
        &self,
        title: &str,
        artist: &str,
        album: &str,
        duration_sec: Option<u64>,
    ) -> Option<LyricsResult> {
        let mut qp = vec![("song", title.to_string()), ("artist", artist.to_string())];
        if !album.is_empty() {
            qp.push(("album", album.to_string()));
        }
        if let Some(d) = duration_sec.filter(|&x| x > 0) {
            qp.push(("duration", d.to_string()));
        }
        let data: Value = self
            .http
            .get("https://unison.boidu.dev/lyrics")
            .query(&qp)
            .send()
            .await
            .ok()?
            .json()
            .await
            .ok()?;
        if data.get("success").and_then(Value::as_bool) != Some(true) {
            return None;
        }
        let entry = data.get("data")?;
        let raw = entry.get("lyrics").and_then(Value::as_str)?;
        let (lines, word) = parse_better_document(raw)?;
        Some(LyricsResult {
            plain_lyrics: lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n"),
            lines,
            is_synced: true,
            is_word_synced: word,
            is_instrumental: false,
            source: if word {
                "Unison (Word-Sync)"
            } else {
                "Unison (Line-Sync)"
            }
            .into(),
        })
    }

    async fn fetch_kugou(
        &self,
        title: &str,
        artist: &str,
        duration_sec: Option<u64>,
    ) -> Option<LyricsResult> {
        let dur_ms = duration_sec.map(|d| (d * 1000).to_string()).unwrap_or_default();
        let search: Value = self
            .http
            .get("https://lyrics.kugou.com/search")
            .query(&[
                ("ver", "1"),
                ("man", "yes"),
                ("client", "pc"),
                ("keyword", &format!("{artist} - {title}")),
                ("duration", &dur_ms),
                ("hash", ""),
            ])
            .send()
            .await
            .ok()?
            .json()
            .await
            .ok()?;
        let cands = search.get("candidates").and_then(Value::as_array)?;
        for c in cands.iter().take(3) {
            let id = c.get("id").and_then(Value::as_str).or_else(|| c.get("id").and_then(Value::as_i64).map(|_| ""))?;
            let id_str = if id.is_empty() {
                c.get("id").and_then(Value::as_i64)?.to_string()
            } else {
                id.to_string()
            };
            let key = c.get("accesskey").and_then(Value::as_str)?;
            let Ok(dl) = self
                .http
                .get("https://lyrics.kugou.com/download")
                .query(&[
                    ("ver", "1"),
                    ("client", "pc"),
                    ("id", &id_str),
                    ("accesskey", key),
                    ("fmt", "krc"),
                    ("charset", "utf8"),
                ])
                .send()
                .await
            else {
                continue;
            };
            let Ok(dl_json) = dl.json::<Value>().await else {
                continue;
            };
            let Some(b64) = dl_json.get("content").and_then(Value::as_str) else {
                continue;
            };
            let Some(krc_text) = decrypt_kugou_krc(b64) else {
                continue;
            };
            let lines = parse_kugou_krc(&krc_text);
            if !lines.is_empty() {
                let word = lines.iter().any(|l| !l.syllables.is_empty());
                return Some(LyricsResult {
                    plain_lyrics: lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n"),
                    lines,
                    is_synced: true,
                    is_word_synced: word,
                    is_instrumental: false,
                    source: "Kugou KRC (Word-Sync)".into(),
                });
            }
        }
        None
    }

    fn mxm_sign(unsigned_url: &str) -> String {
        const MXM_SECRET: &[u8] = b"RJDefUswhwjkZDeM";
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        // UTC YYYYMMDD without chrono dependency
        let days = (secs / 86400) as i64;
        let (y, m, d) = civil_from_days(days);
        let stamp = format!("{y:04}{m:02}{d:02}");
        let mut mac = HmacSha256::new_from_slice(MXM_SECRET).expect("HMAC");
        mac.update(format!("{unsigned_url}{stamp}").as_bytes());
        let sig = BASE64.encode(mac.finalize().into_bytes());
        let encoded_sig = url::form_urlencoded::byte_serialize(sig.as_bytes()).collect::<String>();
        format!("{unsigned_url}&signature={encoded_sig}&signature_protocol=sha256")
    }

    async fn mxm_token(&self) -> Option<String> {
        if let Some(tok) = self.mxm_token.lock().clone() {
            return Some(tok);
        }
        let url = Self::mxm_sign("https://apic.musixmatch.com/ws/1.1/token.get?app_id=web-desktop-app-v1.0");
        let json: Value = self.http.get(url).send().await.ok()?.json().await.ok()?;
        let tok = json
            .pointer("/message/body/user_token")
            .and_then(Value::as_str)?
            .to_string();
        if !tok.is_empty() {
            *self.mxm_token.lock() = Some(tok.clone());
            Some(tok)
        } else {
            None
        }
    }

    async fn fetch_musixmatch(
        &self,
        title: &str,
        artist: &str,
        _duration_sec: Option<u64>,
    ) -> Option<LyricsResult> {
        let tok = self.mxm_token().await?;
        let qt = url::form_urlencoded::byte_serialize(title.as_bytes()).collect::<String>();
        let qa = url::form_urlencoded::byte_serialize(artist.as_bytes()).collect::<String>();
        let search_url = Self::mxm_sign(&format!(
            "https://apic.musixmatch.com/ws/1.1/track.search?app_id=web-desktop-app-v1.0&q_track={qt}&q_artist={qa}&f_has_lyrics=1&s_track_rating=desc&page_size=5&page=1&usertoken={tok}"
        ));
        let search: Value = self.http.get(search_url).send().await.ok()?.json().await.ok()?;
        let list = search.pointer("/message/body/track_list")?.as_array()?;
        let tid = list
            .first()?
            .pointer("/track/track_id")
            .and_then(Value::as_i64)?;
        let sub_url = Self::mxm_sign(&format!(
            "https://apic.musixmatch.com/ws/1.1/track.subtitle.get?app_id=web-desktop-app-v1.0&track_id={tid}&subtitle_format=mxm&usertoken={tok}"
        ));
        let sub: Value = self.http.get(sub_url).send().await.ok()?.json().await.ok()?;
        let sub_body = sub
            .pointer("/message/body/subtitle/subtitle_body")
            .and_then(Value::as_str)?;
        let items: Vec<Value> = serde_json::from_str(sub_body).ok()?;
        let mut lines = Vec::new();
        for item in items {
            let txt = item.get("text").and_then(Value::as_str).unwrap_or("").trim().to_string();
            let total_sec = item
                .pointer("/time/total")
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            if !txt.is_empty() {
                lines.push(LyricLine {
                    time_ms: (total_sec * 1000.0).round() as i64,
                    duration_ms: 0,
                    text: txt,
                    syllables: Vec::new(),
                    transliteration: String::new(),
                    agent: None,
                });
            }
        }
        if lines.is_empty() {
            return None;
        }
        Some(LyricsResult {
            plain_lyrics: lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n"),
            lines,
            is_synced: true,
            is_word_synced: false,
            is_instrumental: false,
            source: "Catalog (Line-Sync)".into(),
        })
    }

    async fn fetch_megalobiz(&self, title: &str, artist: &str) -> Option<LyricsResult> {
        static LINK_RE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r#"(?i)href=["'](/lrc/maker/download/[^"']+)["']"#).unwrap()
        });
        static BODY_RE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r#"(?is)id=["']lrc_[^"']*_details["'][^>]*>(.*?)</span>"#).unwrap()
        });
        static BR_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<br\s*/?>").unwrap());

        let html = self
            .http
            .get("https://www.megalobiz.com/searchall")
            .query(&[("qry", format!("{artist} {title}"))])
            .send()
            .await
            .ok()?
            .text()
            .await
            .ok()?;
        let path = LINK_RE.captures(&html)?[1].replace("&amp;", "&");
        let page = self
            .http
            .get(format!("https://www.megalobiz.com{path}"))
            .send()
            .await
            .ok()?
            .text()
            .await
            .ok()?;
        let raw = &BODY_RE.captures(&page)?[1];
        let clean = unescape_xml(&XML_TAG_RE.replace_all(&BR_RE.replace_all(raw, "\n"), ""));
        let lines = parse_lrc(&clean);
        if lines.is_empty() {
            return None;
        }
        Some(LyricsResult {
            plain_lyrics: lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n"),
            lines,
            is_synced: true,
            is_word_synced: false,
            is_instrumental: false,
            source: "Megalobiz (Line-Sync)".into(),
        })
    }

    async fn fetch_genius(&self, title: &str, artist: &str) -> Option<LyricsResult> {
        static CONT_RE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r#"(?is)<div[^>]*data-lyrics-container=["']true["'][^>]*>(.*?)</div>"#)
                .unwrap()
        });
        static BR_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<br\s*/?>").unwrap());

        let q = if artist.is_empty() {
            title.to_string()
        } else {
            format!("{artist} {title}")
        };
        let search: Value = self
            .http
            .get("https://genius.com/api/search/multi")
            .query(&[("q", q)])
            .send()
            .await
            .ok()?
            .json()
            .await
            .ok()?;
        let sections = search.pointer("/response/sections")?.as_array()?;
        let song_url = sections
            .iter()
            .find(|s| s.get("type").and_then(Value::as_str) == Some("song"))?
            .get("hits")?
            .as_array()?
            .first()?
            .pointer("/result/url")
            .and_then(Value::as_str)?;
        let html = self.http.get(song_url).send().await.ok()?.text().await.ok()?;
        let mut chunks = Vec::new();
        for cap in CONT_RE.captures_iter(&html) {
            let clean = unescape_xml(&XML_TAG_RE.replace_all(&BR_RE.replace_all(&cap[1], "\n"), ""));
            if !clean.trim().is_empty() {
                chunks.push(clean.trim().to_string());
            }
        }
        let plain = chunks.join("\n\n");
        if plain.is_empty() {
            return None;
        }
        let lines = plain
            .lines()
            .map(|l| l.trim())
            .filter(|l| !l.is_empty())
            .map(|l| LyricLine {
                time_ms: 0,
                duration_ms: 0,
                text: l.to_string(),
                syllables: Vec::new(),
                transliteration: String::new(),
                agent: None,
            })
            .collect();
        Some(LyricsResult {
            lines,
            is_synced: false,
            is_word_synced: false,
            plain_lyrics: plain,
            is_instrumental: false,
            source: "Genius (Plain)".into(),
        })
    }
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    let y = y + if m <= 2 { 1 } else { 0 };
    (y, m, d)
}

fn parse_apple_paxsenix(json: &Value) -> Option<LyricsResult> {
    let content = json.get("content")?.as_array()?;
    let typ = json
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_lowercase();
    let mut lines = Vec::new();
    let mut saw_multi = false;
    for item in content {
        let start = parse_paxsenix_ms(item.get("timestamp"));
        let end = parse_paxsenix_ms(item.get("endtime"));
        let pdur = parse_paxsenix_ms(item.get("duration"));
        let dur = if pdur > 0 { pdur } else { (end - start).max(0) };
        let is_bg = item.get("background").and_then(Value::as_bool) == Some(true);
        let Some(words) = item.get("text").and_then(Value::as_array) else {
            continue;
        };
        if words.len() > 1 {
            saw_multi = true;
        }
        let mut syllables = Vec::new();
        let mut buf = String::new();
        for (i, w) in words.iter().enumerate() {
            let wt = w.get("text").and_then(Value::as_str).unwrap_or("");
            if wt.is_empty() {
                continue;
            }
            let ws = if w.get("timestamp").is_some() {
                parse_paxsenix_ms(w.get("timestamp"))
            } else {
                start
            };
            let wd = parse_paxsenix_ms(w.get("duration"));
            let is_part = w.get("part").and_then(Value::as_bool) == Some(true);
            syllables.push(LyricSyllable {
                time_ms: ws,
                duration_ms: wd,
                text: wt.to_string(),
                is_background: is_bg,
            });
            buf.push_str(wt);
            if !is_part && i + 1 < words.len() {
                buf.push(' ');
            }
        }
        let text = buf.trim().to_string();
        if !text.is_empty() {
            lines.push(LyricLine {
                time_ms: start,
                duration_ms: dur,
                text,
                syllables,
                transliteration: String::new(),
                agent: None,
            });
        }
    }
    if lines.is_empty() {
        return None;
    }
    let timed = lines.iter().any(|l| l.time_ms > 0 || l.duration_ms > 0);
    let word_synced = timed
        && (typ == "syllable"
            || typ == "word"
            || saw_multi
            || lines.iter().any(|l| l.syllables.len() > 1));
    if !word_synced {
        for l in &mut lines {
            l.syllables.clear();
        }
    }
    Some(LyricsResult {
        plain_lyrics: lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n"),
        lines,
        is_synced: timed,
        is_word_synced: word_synced,
        is_instrumental: false,
        source: "Apple Music".into(),
    })
}

fn parse_paxsenix_ms(val: Option<&Value>) -> i64 {
    let Some(v) = val else {
        return 0;
    };
    if let Some(n) = v.as_i64() {
        return n;
    }
    if let Some(f) = v.as_f64() {
        return f.round() as i64;
    }
    if let Some(s) = v.as_str() {
        if let Ok(n) = s.trim().parse::<i64>() {
            return n;
        }
        return parse_ttml_time(s);
    }
    0
}

fn parse_lrclib_entry(json: &Value) -> LyricsResult {
    let instrumental = json
        .get("instrumental")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let synced = json
        .get("syncedLyrics")
        .and_then(Value::as_str)
        .unwrap_or("");
    let plain = json
        .get("plainLyrics")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    let enhanced = if !synced.is_empty() {
        parse_enhanced_lrc(synced)
    } else {
        Vec::new()
    };
    let (lines, is_word_synced) = if !enhanced.is_empty() {
        (enhanced, true)
    } else if !synced.is_empty() {
        (parse_lrc(synced), false)
    } else {
        (Vec::new(), false)
    };
    let is_synced = !lines.is_empty();

    LyricsResult {
        lines,
        is_synced,
        is_word_synced,
        plain_lyrics: plain,
        is_instrumental: instrumental,
        source: "LRCLIB".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lrc_and_assembles_stanzas() {
        let raw = "[00:01.50]Line one\n[00:03.00](Background vocal)\n[00:10.00]New stanza";
        let lines = parse_lrc(raw);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].time_ms, 1500);
        let stanzas = assemble_stanzas(&lines);
        assert_eq!(stanzas.len(), 2);
        assert_eq!(stanzas[0].groups[0].background_sublines.len(), 1);
    }

    #[test]
    fn parses_ttml_and_qq_karaoke() {
        let ttml = r#"<tt><body><div><p begin="00:01.000" end="00:03.000"><span begin="00:01.000" end="00:02.000">Hello </span><span begin="00:02.000" end="00:03.000">world</span></p></div></body></tt>"#;
        let lines = parse_ttml(ttml);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].syllables.len(), 2);

        let qq = "[1000,2000](1000,500)Hello (1500,500)world";
        let klines = parse_better_karaoke(qq);
        assert_eq!(klines.len(), 1);
        assert_eq!(klines[0].text, "Hello world");
    }

    #[test]
    fn provider_display_and_char_progress() {
        assert_eq!(LyricsProviderId::LyricsPlus.to_string(), "LyricsPlus");
        assert_eq!(LyricsProviderId::Auto.to_string(), "Auto");

        let mut line = LyricLine {
            time_ms: 1000,
            duration_ms: 0,
            text: "hello world".into(),
            syllables: vec![
                LyricSyllable {
                    time_ms: 1000,
                    duration_ms: 0,
                    text: "hello".into(),
                    is_background: false,
                },
                LyricSyllable {
                    time_ms: 1500,
                    duration_ms: 0,
                    text: "world".into(),
                    is_background: false,
                },
            ],
            transliteration: String::new(),
            agent: None,
        };
        line.normalize_syllable_durations(Some(2200));
        assert_eq!(line.syllables[0].duration_ms, 500);
        assert_eq!(line.syllables[1].duration_ms, 700);
        assert!((line.syllable_progress(0, 1250) - 0.5).abs() < 0.01);

        let (done, active, rest, _) = split_syllable_chars("hello", 0.5);
        assert_eq!(done, "he");
        assert_eq!(active, "l");
        assert_eq!(rest, "lo");
    }
}
