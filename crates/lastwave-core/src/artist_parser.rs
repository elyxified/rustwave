use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use unicode_normalization::UnicodeNormalization;

pub const KNOWN_BANDS_WITH_DELIMITERS: &[&str] = &[
    "tyler, the creator",
    "earth, wind & fire",
    "earth, wind and fire",
    "simon & garfunkel",
    "simon and garfunkel",
    "crosby, stills & nash",
    "crosby, stills, nash & young",
    "of monsters and men",
    "florence + the machine",
    "florence and the machine",
    "kool & the gang",
    "kool and the gang",
    "hall & oates",
    "daryl hall & john oates",
    "ac/dc",
];

pub const VERSION_WORDS: &[&str] = &[
    "live", "remix", "karaoke", "cover", "instrumental", "slowed", "sped", "nightcore",
    "acoustic", "demo", "edit", "remaster", "remastered", "mono", "stereo", "version",
    "deluxe", "bonus", "mix", "extended", "radio", "clean", "explicit", "original",
    "orchestral", "unplugged", "rerecorded", "anniversary", "edition", "remixes", "rmx",
    "refix", "flip", "bootleg", "mashup", "medley", "concert", "vocals", "vocal",
    "acapella", "acappella", "backing", "stems", "stem", "reprise", "remake", "rework",
    "reverb", "lofi", "symphonic", "part", "pt", "chapter", "atmos", "dolby", "spatial",
    "tribute", "chopped", "screwed", "boosted", "8d", "session", "unreleased",
    "instrumentals", "offvocal", "minus", "bgm", "piano", "guitar", "violin", "cello",
    "lullaby", "ringtone", "8bit", "dub", "dubbed",
];

pub const LANGUAGE_TOKENS: &[&str] = &[
    "telugu", "tamil", "hindi", "kannada", "malayalam", "punjabi", "marathi", "gujarati",
    "bengali", "bhojpuri", "odia", "oriya", "assamese", "urdu", "sanskrit", "haryanvi",
    "rajasthani", "nepali", "sinhala", "sinhalese", "english", "spanish", "espanol",
    "french", "francais", "german", "deutsch", "italian", "italiano", "portuguese",
    "portugues", "japanese", "korean", "chinese", "mandarin", "cantonese", "arabic",
    "turkish", "persian", "farsi", "russian", "indonesian", "malay", "thai", "vietnamese",
    "tagalog", "filipino",
];

pub const NEUTRAL_WORDS: &[&str] = &[
    "explicit", "clean", "official", "audio", "video", "visualizer", "lyrics", "lyric",
    "lyrical", "hd", "hq", "4k", "track", "music", "song", "songs", "full", "mv", "ost",
    "soundtrack", "feat", "ft",
];

static FEAT_SPLIT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\s+[\(\[]?(?:feat\.?|ft\.?|featuring)\b").unwrap());
static COMMA_THE_AND_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i),\s*(?:the|and)\b").unwrap());
static PRIMARY_CUT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\s*[,;&/]\s*|\s+[xX]\s+|\s+and\s+").unwrap());
static COLLAB_DELIM_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:\s*[,;]\s*|\s+&\s+|\s+and\s+|\s+/\s+|\s+[xX]\s+|\s+[\(\[]?(?:feat\b\.?|ft\b\.?|featuring\b|with\b)[\)\]]?\s*)").unwrap()
});
static LEADING_BRACKETS_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[\(\[]+|[\)\]]+$").unwrap());
static LEADING_FEAT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(?:feat\.?|ft\.?|featuring|with)\s+").unwrap());

static CLEAN_TITLE_PAREN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\s*\([^)]*(?:official|video|audio|remaster|feat\b|ft\.?|featuring\b|live|version|edit|visualizer|lyrics?|hd|hq|4k|1080p|mv|m/v|full\s*song|full\s*video|full\s*audio|explicit|clean|deluxe|bonus|with|prod)[^)]*\)").unwrap()
});
static CLEAN_TITLE_BRACKET_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\s*\[[^\]]*(?:official|video|audio|remaster|feat\b|ft\.?|featuring\b|live|version|edit|visualizer|lyrics?|hd|hq|4k|1080p|mv|m/v|full\s*song|full\s*video|full\s*audio|explicit|clean|deluxe|bonus|with|prod)[^\]]*\]").unwrap()
});
static CLEAN_TITLE_TAIL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\s*[-–—|/:]\s*(?:official|video|audio|remaster|live|remastered|lyrics?|hd|hq|4k|1080p|mv|m/v|deluxe|bonus|visualizer|music\s*video|lyric\s*video|full\s*(?:song|video|audio)|prod).*$").unwrap()
});
static CLEAN_TITLE_FEAT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\s+(?:feat\.?|ft\.?|featuring)\b.*$").unwrap());
static CLEAN_ARTIST_TOPIC_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\s*-\s*Topic$").unwrap());
static CLEAN_ARTIST_PAREN_FEAT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\s*[\(\[]\s*(?:feat\.?|ft\.?|featuring\b|with\b|prod\.?|produced by\b)[^\)\]]*[\)\]]").unwrap()
});
static CLEAN_ARTIST_FEAT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(?:^|\s+)(?:feat\.?|ft\.?|featuring\b|with\b).*$").unwrap());
static NON_WORD_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[^\p{L}\p{N}]+").unwrap());
static MULTI_SPACE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());

pub fn primary_artist_name(artist: &str) -> String {
    let s = artist.trim();
    if s.is_empty() {
        return String::new();
    }
    let lower = s.to_lowercase();
    if KNOWN_BANDS_WITH_DELIMITERS.contains(&lower.as_str()) {
        return s.to_string();
    }
    let cut = FEAT_SPLIT_RE
        .split(s)
        .next()
        .unwrap_or(s)
        .trim()
        .to_string();
    if COMMA_THE_AND_RE.is_match(&cut)
        && !cut.contains(" & ")
        && !cut.to_lowercase().contains(" feat")
        && !cut.to_lowercase().contains(" ft")
    {
        return cut;
    }
    let first = PRIMARY_CUT_RE
        .split(&cut)
        .next()
        .unwrap_or(&cut)
        .trim()
        .to_string();
    if first.is_empty() { cut } else { first }
}

pub fn split_artist_credits(artist: &str) -> Vec<String> {
    let s = artist.trim();
    if s.is_empty() {
        return Vec::new();
    }
    let lower = s.to_lowercase();
    if lower == "unknown artist" || lower == "various artists" {
        return Vec::new();
    }
    if KNOWN_BANDS_WITH_DELIMITERS.contains(&lower.as_str()) {
        return vec![s.to_string()];
    }
    if COMMA_THE_AND_RE.is_match(s)
        && !s.contains(" & ")
        && !lower.contains(" feat")
        && !lower.contains(" ft")
    {
        return vec![s.to_string()];
    }

    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for raw in COLLAB_DELIM_RE.split(s) {
        let mut p = LEADING_BRACKETS_RE.replace_all(raw.trim(), "").trim().to_string();
        p = LEADING_FEAT_RE.replace(&p, "").trim().to_string();
        if p.is_empty() {
            continue;
        }
        let p_low = p.to_lowercase();
        if p_low == "the" || p_low == "and" || p_low == "&" {
            continue;
        }
        if seen.insert(p_low) {
            out.push(p);
        }
    }
    out
}

pub fn clean_song_title(title: &str) -> String {
    let mut t = CLEAN_TITLE_PAREN_RE.replace_all(title, "").to_string();
    t = CLEAN_TITLE_BRACKET_RE.replace_all(&t, "").to_string();
    t = CLEAN_TITLE_TAIL_RE.replace_all(&t, "").to_string();
    t = CLEAN_TITLE_FEAT_RE.replace_all(&t, "").to_string();
    let t = t.trim_end_matches(|c: char| c.is_whitespace() || "-–—|/:".contains(c)).trim();
    if t.is_empty() {
        title.to_string()
    } else {
        t.to_string()
    }
}

pub fn clean_song_artist(artist: &str) -> String {
    let mut a = CLEAN_ARTIST_TOPIC_RE.replace_all(artist, "").to_string();
    a = CLEAN_ARTIST_PAREN_FEAT_RE.replace_all(&a, "").to_string();
    a = CLEAN_ARTIST_FEAT_RE.replace_all(&a, "").to_string();
    let trimmed = a.trim();
    if trimmed.is_empty() {
        artist.to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn normalize_for_match(input: &str) -> String {
    let decomposed: String = input
        .nfd()
        .filter(|c| !unicode_normalization::char::is_combining_mark(*c))
        .collect();
    let lower = decomposed.to_lowercase();
    let spaced = NON_WORD_RE.replace_all(&lower, " ");
    MULTI_SPACE_RE.replace_all(spaced.trim(), " ").trim().to_string()
}

pub fn languages_of(raw: &str) -> HashSet<String> {
    if raw.trim().is_empty() {
        return HashSet::new();
    }
    let mut out = HashSet::new();
    for ch in raw.chars() {
        let cp = ch as u32;
        match cp {
            0x0C00..=0x0C7F => { out.insert("telugu".to_string()); }
            0x0B80..=0x0BFF => { out.insert("tamil".to_string()); }
            0x0C80..=0x0CFF => { out.insert("kannada".to_string()); }
            0x0D00..=0x0D7F => { out.insert("malayalam".to_string()); }
            0x0A00..=0x0A7F => { out.insert("punjabi".to_string()); }
            0x0980..=0x09FF => { out.insert("bengali".to_string()); }
            0x0A80..=0x0AFF => { out.insert("gujarati".to_string()); }
            0x0900..=0x097F => { out.insert("hindi".to_string()); }
            0xAC00..=0xD7AF | 0x1100..=0x11FF | 0x3130..=0x318F => {
                out.insert("korean".to_string());
            }
            0x3040..=0x30FF => { out.insert("japanese".to_string()); }
            _ => {}
        }
    }
    let norm = raw
        .to_lowercase()
        .replace(|c: char| !c.is_ascii_alphanumeric() && !c.is_whitespace(), " ");
    for w in norm.split_whitespace() {
        if LANGUAGE_TOKENS.contains(&w) {
            out.insert(w.to_string());
        }
        match w {
            "panjabi" => { out.insert("punjabi".to_string()); }
            "bangla" => { out.insert("bengali".to_string()); }
            "espanol" => { out.insert("spanish".to_string()); }
            "francais" => { out.insert("french".to_string()); }
            "deutsch" => { out.insert("german".to_string()); }
            "italiano" => { out.insert("italian".to_string()); }
            "portugues" => { out.insert("portuguese".to_string()); }
            "farsi" => { out.insert("persian".to_string()); }
            "sinhalese" => { out.insert("sinhala".to_string()); }
            "filipino" => { out.insert("tagalog".to_string()); }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_collaborations_preserving_known_bands() {
        assert_eq!(
            split_artist_credits("Tyler, The Creator"),
            vec!["Tyler, The Creator"]
        );
        assert_eq!(
            split_artist_credits("Drake, Future & Metro Boomin"),
            vec!["Drake", "Future", "Metro Boomin"]
        );
        assert_eq!(primary_artist_name("Drake, Future & Metro Boomin"), "Drake");
    }

    #[test]
    fn cleans_titles_and_artists() {
        assert_eq!(
            clean_song_title("Blinding Lights (Official Audio)"),
            "Blinding Lights"
        );
        assert_eq!(clean_song_artist("Daft Punk - Topic"), "Daft Punk");
    }
}
