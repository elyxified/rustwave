//! Native JioSaavn 320 kbps playback source (ported from LastWave-Desktop).
//!
//! Searches JioSaavn, scores candidates rejecting unrequested remixes/covers/far-off durations,
//! decrypts `encrypted_media_url` (DES ECB / PKCS5), and upgrades `.saavncdn.com` streams
//! to `_320.mp4` when `320kbps=true` (or respects Data Saver max 96 kbps).

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use regex::Regex;
use serde_json::Value;
use unicode_normalization::UnicodeNormalization;

use lastwave_core::{ResolvedStream, shared_http_client};

const BASE_URL: &str = "https://www.jiosaavn.com/api.php";
const DES_KEY: &[u8; 8] = b"38346591";
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) \
    AppleWebKit/537.36 (KHTML, like Gecko) Chrome/135.0.0.0 Safari/537.36";
const MIN_MATCH_SCORE: f64 = 36.0;
const CONFIDENT_MATCH_SCORE: f64 = 78.0;
pub const DATA_SAVER_MAX_KBPS: u32 = 96;

const VERSION_TERMS: &[&str] = &[
    "live",
    "remix",
    "cover",
    "karaoke",
    "instrumental",
    "slowed",
    "reverb",
    "sped",
    "nightcore",
    "8d",
    "lofi",
    "lo fi",
    "tribute",
    "version",
    "female",
    "male",
    "gender swap",
    "female version",
    "male version",
    "mashup",
    "acoustic",
    "remastered",
    "radio edit",
    "extended",
];

fn headers() -> HashMap<String, String> {
    [
        ("User-Agent", USER_AGENT),
        ("Accept", "application/json"),
        ("Accept-Language", "en-IN,en;q=0.9"),
        ("X-Requested-With", "XMLHttpRequest"),
        ("Referer", "https://www.jiosaavn.com/"),
        ("Origin", "https://www.jiosaavn.com"),
        ("Cookie", "explicit_content=1"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect()
}

fn norm(raw: &str) -> String {
    let s: String = raw
        .nfkd()
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c))
        .collect::<String>()
        .to_lowercase()
        .replace('&', " and ")
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect();
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn words(normed: &str) -> Vec<&str> {
    normed
        .split(' ')
        .filter(|w| w.chars().count() > 1)
        .collect()
}

fn has_term(text: &str, term: &str) -> bool {
    format!(" {text} ").contains(&format!(" {} ", norm(term)))
}

#[allow(clippy::too_many_arguments)]
pub fn score_match(
    wanted_title: &str,
    wanted_artist: &str,
    cand_title: &str,
    cand_artist: &str,
    cand_album: &str,
    expected_album: &str,
    expected_secs: Option<i64>,
    cand_secs: Option<i64>,
) -> Option<f64> {
    let query = norm(&format!("{wanted_title} {wanted_artist}"));
    let title = norm(cand_title);
    let artist = norm(cand_artist);
    let album = norm(cand_album);
    if query.is_empty() || title.is_empty() || artist.is_empty() {
        return None;
    }
    let mut qwords = words(&query);
    let mut seen = HashSet::new();
    qwords.retain(|w| seen.insert(*w));
    if qwords.is_empty() {
        return None;
    }
    let title_words: HashSet<_> = words(&title).into_iter().collect();
    let artist_words: HashSet<_> = words(&artist).into_iter().collect();
    let searchable = [title.as_str(), artist.as_str(), album.as_str()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let n = qwords.len() as f64;
    let coverage = qwords.iter().filter(|w| searchable.contains(**w)).count() as f64 / n;
    let title_cov = qwords.iter().filter(|w| title_words.contains(*w)).count() as f64 / n;
    let artist_cov = qwords.iter().filter(|w| artist_words.contains(*w)).count() as f64 / n;

    let mut score = coverage * 45.0 + title_cov * 28.0 + artist_cov * 22.0;
    if title == norm(wanted_title) {
        score += 45.0;
    }
    if searchable.contains(&query) {
        score += 28.0;
    }
    if query.contains(&title) && title.chars().count() >= 4 {
        score += 16.0;
    }
    if query.contains(&artist) {
        score += 20.0;
    }

    let requested = norm(&format!("{wanted_title} {expected_album}"));
    let candidate = norm(&format!("{cand_title} {cand_album}"));
    if VERSION_TERMS
        .iter()
        .any(|t| has_term(&candidate, t) && !has_term(&requested, t))
    {
        return None;
    }
    if coverage < 0.40 || title_cov < 0.25 || artist_cov < 0.05 {
        return None;
    }

    if !expected_album.trim().is_empty() && !album.is_empty() {
        let expected = norm(expected_album);
        let album_tokens: HashSet<_> = words(&album).into_iter().collect();
        let expected_tokens: HashSet<_> = words(&expected).into_iter().collect();
        if album == expected {
            score += 12.0;
        } else if album.contains(&expected) || expected.contains(&album) {
            score += 7.0;
        } else if expected_tokens.intersection(&album_tokens).count() >= 2 {
            score += 3.0;
        } else if expected_tokens.len() >= 2 {
            score -= 8.0;
        }
    }

    if let (Some(e), Some(c)) = (expected_secs, cand_secs) {
        if e > 0 && c > 0 {
            match (e - c).abs() {
                d if d <= 5 => score += 10.0,
                d if d <= 12 => score += 4.0,
                d if d > 60 => return None,
                d if d > 25 => score -= 12.0,
                _ => score -= 5.0,
            }
        }
    }
    (score >= MIN_MATCH_SCORE).then_some(score)
}

async fn request_json(url: &str) -> Option<Value> {
    let http = shared_http_client();
    for attempt in 0..2 {
        let mut req = http.get(url).timeout(Duration::from_secs(5));
        for (k, v) in headers() {
            req = req.header(k, v);
        }
        match req.send().await {
            Ok(resp) if resp.status().is_success() => return resp.json::<Value>().await.ok(),
            Ok(resp) => {
                let code = resp.status().as_u16();
                if attempt == 0 && (code == 408 || code == 429 || code >= 500) {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                    continue;
                }
                return None;
            }
            Err(_) if attempt == 0 => tokio::time::sleep(Duration::from_millis(250)).await,
            Err(_) => return None,
        }
    }
    None
}

fn enc(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

async fn search_songs(query: &str) -> Vec<Value> {
    let url = format!(
        "{BASE_URL}?__call=search.getResults&_format=json&_marker=0&api_version=4&ctx=wap6dot0&q={}&p=1&n=40",
        enc(query)
    );
    let Some(root) = request_json(&url).await else {
        return Vec::new();
    };
    root.get("results")
        .and_then(|r| {
            r.as_array()
                .or_else(|| r.get("results").and_then(Value::as_array))
        })
        .or_else(|| root.get("songs").and_then(Value::as_array))
        .map(|a| a.iter().filter(|v| v.is_object()).cloned().collect())
        .unwrap_or_default()
}

async fn song_details(song_id: &str) -> Option<Value> {
    let url = format!(
        "{BASE_URL}?__call=song.getDetails&_format=json&_marker=0&api_version=4&ctx=android&pids={}",
        enc(song_id)
    );
    let root = request_json(&url).await?;
    if let Some(s) = root
        .get("songs")
        .and_then(|s| s.get(0))
        .filter(|v| v.is_object())
    {
        return Some(s.clone());
    }
    if let Some(songs) = root.get("songs").and_then(Value::as_object) {
        if let Some(s) = songs.get(song_id) {
            return Some(s.clone());
        }
        if songs.len() == 1 {
            return songs.values().next().cloned();
        }
    }
    if let Some(s) = root.get(song_id).filter(|v| v.is_object()) {
        return Some(s.clone());
    }
    if let Some(obj) = root.as_object() {
        if let Some(v) = obj
            .values()
            .find(|v| v.get("more_info").is_some() || v.get("encrypted_media_url").is_some())
        {
            return Some(v.clone());
        }
    }
    root.get("more_info").is_some().then_some(root)
}

fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

fn info<'a>(song: &'a Value, key: &str) -> &'a str {
    let m = song.get("more_info").map(|m| s(m, key)).unwrap_or("");
    if m.is_empty() {
        s(song, key)
    } else {
        m
    }
}

fn decode_html(v: &str) -> String {
    v.replace("&amp;", "&")
        .replace("&#039;", "'")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

// ---- Minimal self-contained FIPS 46-3 DES ECB decryption (zero extra Cargo deps) ----

const IP: [u8; 64] = [
    58, 50, 42, 34, 26, 18, 10, 2, 60, 52, 44, 36, 28, 20, 12, 4,
    62, 54, 46, 38, 30, 22, 14, 6, 64, 56, 48, 40, 32, 24, 16, 8,
    57, 49, 41, 33, 25, 17, 9, 1, 59, 51, 43, 35, 27, 19, 11, 3,
    61, 53, 45, 37, 29, 21, 13, 5, 63, 55, 47, 39, 31, 23, 15, 7,
];
const FP: [u8; 64] = [
    40, 8, 48, 16, 56, 24, 64, 32, 39, 7, 47, 15, 55, 23, 63, 31,
    38, 6, 46, 14, 54, 22, 62, 30, 37, 5, 45, 13, 53, 21, 61, 29,
    36, 4, 44, 12, 52, 20, 60, 28, 35, 3, 43, 11, 51, 19, 59, 27,
    34, 2, 42, 10, 50, 18, 58, 26, 33, 1, 41, 9, 49, 17, 57, 25,
];
const EXP: [u8; 48] = [
    32, 1, 2, 3, 4, 5, 4, 5, 6, 7, 8, 9,
    8, 9, 10, 11, 12, 13, 12, 13, 14, 15, 16, 17,
    16, 17, 18, 19, 20, 21, 20, 21, 22, 23, 24, 25,
    24, 25, 26, 27, 28, 29, 28, 29, 30, 31, 32, 1,
];
const P_PERM: [u8; 32] = [
    16, 7, 20, 21, 29, 12, 28, 17, 1, 15, 23, 26, 5, 18, 31, 10,
    2, 8, 24, 14, 32, 27, 3, 9, 19, 13, 30, 6, 22, 11, 4, 25,
];
const PC1: [u8; 56] = [
    57, 49, 41, 33, 25, 17, 9, 1, 58, 50, 42, 34, 26, 18,
    10, 2, 59, 51, 43, 35, 27, 19, 11, 3, 60, 52, 44, 36,
    63, 55, 47, 39, 31, 23, 15, 7, 62, 54, 46, 38, 30, 22,
    14, 6, 61, 53, 45, 37, 29, 21, 13, 5, 28, 20, 12, 4,
];
const PC2: [u8; 48] = [
    14, 17, 11, 24, 1, 5, 3, 28, 15, 6, 21, 10,
    23, 19, 12, 4, 26, 8, 16, 7, 27, 20, 13, 2,
    41, 52, 31, 37, 47, 55, 30, 40, 51, 45, 33, 48,
    44, 49, 39, 56, 34, 53, 46, 42, 50, 36, 29, 32,
];
const SHIFTS: [u32; 16] = [1, 1, 2, 2, 2, 2, 2, 2, 1, 2, 2, 2, 2, 2, 2, 1];
const SBOX: [[u8; 64]; 8] = [
    [14,4,13,1,2,15,11,8,3,10,6,12,5,9,0,7, 0,15,7,4,14,2,13,1,10,6,12,11,9,5,3,8, 4,1,14,8,13,6,2,11,15,12,9,7,3,10,5,0, 15,12,8,2,4,9,1,7,5,11,3,14,10,0,6,13],
    [15,1,8,14,6,11,3,4,9,7,2,13,12,0,5,10, 3,13,4,7,15,2,8,14,12,0,1,10,6,9,11,5, 0,14,7,11,10,4,13,1,5,8,12,6,9,3,2,15, 13,8,10,1,3,15,4,2,11,6,7,12,0,5,14,9],
    [10,0,9,14,6,3,15,5,1,13,12,7,11,4,2,8, 13,7,0,9,3,4,6,10,2,8,5,14,12,11,15,1, 13,6,4,9,8,15,3,0,11,1,2,12,5,10,14,7, 1,10,13,0,6,9,8,7,4,15,14,3,11,5,2,12],
    [7,13,14,3,0,6,9,10,1,2,8,5,11,12,4,15, 13,8,11,5,6,15,0,3,4,7,2,12,1,10,14,9, 10,6,9,0,12,11,7,13,15,1,3,14,5,2,8,4, 3,15,0,6,10,1,13,8,9,4,5,11,12,7,2,14],
    [2,12,4,1,7,10,11,6,8,5,3,15,13,0,14,9, 14,11,2,12,4,7,13,1,5,0,15,10,3,9,8,6, 4,2,1,11,10,13,7,8,15,9,12,5,6,3,0,14, 11,8,12,7,1,14,2,13,6,15,0,9,10,4,5,3],
    [12,1,10,15,9,2,6,8,0,13,3,4,14,7,5,11, 10,15,4,2,7,12,9,5,6,1,13,14,0,11,3,8, 9,14,15,5,2,8,12,3,7,0,4,10,1,13,11,6, 4,3,2,12,9,5,15,10,11,14,1,7,6,0,8,13],
    [4,11,2,14,15,0,8,13,3,12,9,7,5,10,6,1, 13,0,11,7,4,9,1,10,14,3,5,12,2,15,8,6, 1,4,11,13,12,3,7,14,10,15,6,8,0,5,9,2, 6,11,13,8,1,4,10,7,9,5,0,15,14,2,3,12],
    [13,2,8,4,6,15,11,1,10,9,3,14,5,0,12,7, 1,15,13,8,10,3,7,4,12,5,6,11,0,14,9,2, 7,11,4,1,9,12,14,2,0,6,10,13,15,3,5,8, 2,1,14,7,4,10,8,13,15,12,9,0,3,5,6,11],
];

fn permute_u64(input: u64, table: &[u8], in_bits: u32) -> u64 {
    let mut out = 0u64;
    for &pos in table {
        let bit = (input >> (in_bits - pos as u32)) & 1;
        out = (out << 1) | bit;
    }
    out
}

fn des_subkeys(key_bytes: &[u8; 8]) -> [u64; 16] {
    let key = u64::from_be_bytes(*key_bytes);
    let k56 = permute_u64(key, &PC1, 64);
    let mut c = ((k56 >> 28) & 0x0FFF_FFFF) as u32;
    let mut d = (k56 & 0x0FFF_FFFF) as u32;
    let mut keys = [0u64; 16];
    for (i, &sh) in SHIFTS.iter().enumerate() {
        c = ((c << sh) | (c >> (28 - sh))) & 0x0FFF_FFFF;
        d = ((d << sh) | (d >> (28 - sh))) & 0x0FFF_FFFF;
        let cd = ((c as u64) << 28) | (d as u64);
        keys[i] = permute_u64(cd, &PC2, 56);
    }
    keys
}

fn des_feistel(r: u32, subkey: u64) -> u32 {
    let expanded = permute_u64(r as u64, &EXP, 32) ^ subkey;
    let mut s_out = 0u32;
    for box_idx in 0..8 {
        let six = ((expanded >> ((7 - box_idx) * 6)) & 0x3F) as usize;
        let row = ((six & 0x20) >> 4) | (six & 0x01);
        let col = (six >> 1) & 0x0F;
        let val = SBOX[box_idx][row * 16 + col] as u32;
        s_out = (s_out << 4) | val;
    }
    permute_u64(s_out as u64, &P_PERM, 32) as u32
}

fn des_crypt_block(block: [u8; 8], subkeys: &[u64; 16], decrypt: bool) -> [u8; 8] {
    let ip = permute_u64(u64::from_be_bytes(block), &IP, 64);
    let mut l = (ip >> 32) as u32;
    let mut r = ip as u32;
    for i in 0..16 {
        let k = if decrypt { subkeys[15 - i] } else { subkeys[i] };
        let next_r = l ^ des_feistel(r, k);
        l = r;
        r = next_r;
    }
    let pre = ((r as u64) << 32) | (l as u64);
    permute_u64(pre, &FP, 64).to_be_bytes()
}

pub fn decrypt_media_url(encrypted: &str) -> Option<String> {
    let cleaned: String = encrypted.chars().filter(|c| !c.is_whitespace()).collect();
    let mut data = STANDARD.decode(cleaned).ok()?;
    if data.is_empty() || data.len() % 8 != 0 {
        return None;
    }
    let subkeys = des_subkeys(DES_KEY);
    for chunk in data.chunks_exact_mut(8) {
        let mut arr = [0u8; 8];
        arr.copy_from_slice(chunk);
        chunk.copy_from_slice(&des_crypt_block(arr, &subkeys, true));
    }
    let pad = *data.last()? as usize;
    if pad == 0 || pad > 8 || pad > data.len() {
        return None;
    }
    data.truncate(data.len() - pad);
    Some(
        String::from_utf8(data)
            .ok()?
            .trim()
            .replacen("http://", "https://", 1),
    )
}

/// Upgrades rendition to `_320` when supported, or caps cleanly for Data Saver (`96 kbps`).
pub fn select_rendition(
    url: &str,
    supports_320: bool,
    max_kbps: Option<u32>,
) -> Option<(String, Option<u32>)> {
    let parsed = url::Url::parse(url).ok()?;
    if parsed.scheme() != "https" || !parsed.host_str()?.to_lowercase().ends_with(".saavncdn.com") {
        return None;
    }
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"(?i)_(48|96|160|320)\.(mp4|aac|mp3)([?#]|$)").unwrap());
    let Some(c) = re.captures(url) else {
        return max_kbps.is_none().then(|| (url.to_string(), None));
    };
    let orig: u32 = c[1].parse().ok()?;
    let target = match max_kbps {
        Some(m) if m <= DATA_SAVER_MAX_KBPS => orig.min(DATA_SAVER_MAX_KBPS),
        _ if supports_320 => 320,
        _ => orig,
    };
    let whole = c.get(0)?;
    let rewritten = format!(
        "{}_{target}.{}{}{}",
        &url[..whole.start()],
        &c[2],
        &c[3],
        &url[whole.end()..]
    );
    Some((rewritten, Some(target)))
}

struct Candidate {
    id: String,
    song: Value,
    score: f64,
}

fn score_candidate(
    song: &Value,
    title: &str,
    artist: &str,
    album: &str,
    secs: Option<i64>,
) -> Option<Candidate> {
    let id = s(song, "id");
    if id.is_empty() {
        return None;
    }
    let mut names: Vec<String> = Vec::new();
    if let Some(map) = song.get("more_info").and_then(|m| m.get("artistMap")) {
        for key in ["primary_artists", "featured_artists"] {
            for a in map.get(key).and_then(Value::as_array).into_iter().flatten() {
                let n = s(a, "name");
                if !n.is_empty() {
                    names.push(decode_html(n));
                }
            }
        }
    }
    for v in [
        info(song, "singers"),
        info(song, "primary_artists"),
        s(song, "subtitle"),
        s(song, "artist"),
    ] {
        if !v.is_empty() {
            names.push(decode_html(v));
        }
    }
    let mut seen = HashSet::new();
    names.retain(|n| seen.insert(n.clone()));
    let cand_secs = info(song, "duration").parse::<i64>().ok();
    let score = score_match(
        title,
        artist,
        &decode_html(s(song, "title")),
        &names.join(", "),
        &decode_html(info(song, "album")),
        album,
        secs,
        cand_secs,
    )?;
    Some(Candidate {
        id: id.to_string(),
        song: song.clone(),
        score,
    })
}

fn best_candidate(
    cands: &[Value],
    title: &str,
    artist: &str,
    album: &str,
    secs: Option<i64>,
) -> Option<Candidate> {
    let mut seen = HashSet::new();
    cands
        .iter()
        .filter(|c| seen.insert(s(c, "id").to_string()))
        .filter_map(|c| score_candidate(c, title, artist, album, secs))
        .max_by(|a, b| a.score.total_cmp(&b.score))
}

/// Resolves a direct JioSaavn CDN stream (`_320.mp4` when supported) for the track, or `None`.
pub async fn resolve_stream(
    title: &str,
    artist: &str,
    album: &str,
    expected_secs: Option<i64>,
    max_kbps: Option<u32>,
) -> Option<ResolvedStream> {
    if title.trim().is_empty() || artist.trim().is_empty() {
        return None;
    }
    tokio::time::timeout(
        Duration::from_millis(9_500),
        resolve_inner(title, artist, album, expected_secs, max_kbps),
    )
    .await
    .ok()
    .flatten()
}

async fn resolve_inner(
    title: &str,
    artist: &str,
    album: &str,
    expected_secs: Option<i64>,
    max_kbps: Option<u32>,
) -> Option<ResolvedStream> {
    let primary = search_songs(&format!("{title} {artist}")).await;
    let m = match best_candidate(&primary, title, artist, album, expected_secs) {
        Some(m) if m.score >= CONFIDENT_MATCH_SCORE => m,
        _ => {
            let mut all = primary;
            all.extend(search_songs(title).await);
            best_candidate(&all, title, artist, album, expected_secs)?
        }
    };
    let details = song_details(&m.id).await.unwrap_or(m.song);
    let encrypted = info(&details, "encrypted_media_url");
    let direct = info(&details, "media_url");
    let url = if encrypted.starts_with("http") {
        encrypted.replacen("http://", "https://", 1)
    } else if !encrypted.is_empty() {
        decrypt_media_url(encrypted)?
    } else if direct.starts_with("http") {
        direct.replacen("http://", "https://", 1)
    } else {
        return None;
    };
    let supports_320 = info(&details, "320kbps").eq_ignore_ascii_case("true");
    let (url, kbps) = select_rendition(&url, supports_320, max_kbps)?;
    let ext = url
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_lowercase();
    let (mime, codec) = match ext.as_str() {
        "mp3" => ("audio/mpeg", "MP3"),
        _ => ("audio/mp4", "AAC"),
    };
    Some(ResolvedStream {
        url,
        mime_type: mime.to_string(),
        bitrate_kbps: kbps.unwrap_or(160),
        audio_codec: codec.to_string(),
        cache_key: format!("jiosaavn:{}:{}", m.id, kbps.unwrap_or(0)),
        request_headers: headers(),
        is_lossless: false,
        bit_depth: 0,
        sampling_rate_khz: 0.0,
        artwork_url: String::new(),
        album_title: String::new(),
        expires_at_ms: None,
        watchtime_url: String::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encrypt_for_test(plain: &str) -> String {
        let mut bytes = plain.as_bytes().to_vec();
        let pad = 8 - (bytes.len() % 8);
        bytes.extend(std::iter::repeat_n(pad as u8, pad));
        let subkeys = des_subkeys(DES_KEY);
        for chunk in bytes.chunks_exact_mut(8) {
            let mut arr = [0u8; 8];
            arr.copy_from_slice(chunk);
            chunk.copy_from_slice(&des_crypt_block(arr, &subkeys, false));
        }
        STANDARD.encode(bytes)
    }

    #[test]
    fn scoring_and_version_filtering() {
        assert!(score_match(
            "Kesariya",
            "Arijit Singh",
            "Kesariya",
            "Pritam, Arijit Singh",
            "Brahmastra",
            "",
            Some(268),
            Some(268),
        )
        .is_some());
        assert!(score_match(
            "Kesariya",
            "Arijit Singh",
            "Kesariya (Remix)",
            "Arijit Singh",
            "",
            "",
            None,
            None,
        )
        .is_none());
        assert!(score_match(
            "Kesariya",
            "Arijit Singh",
            "Kesariya",
            "Arijit Singh",
            "",
            "",
            Some(268),
            Some(400),
        )
        .is_none());
    }

    #[test]
    fn rendition_upgrade_and_data_saver_cap() {
        let u = "https://aac.saavncdn.com/123/abc_160.mp4";
        assert_eq!(
            select_rendition(u, true, None),
            Some(("https://aac.saavncdn.com/123/abc_320.mp4".to_string(), Some(320)))
        );
        assert_eq!(
            select_rendition(u, true, Some(96)),
            Some(("https://aac.saavncdn.com/123/abc_96.mp4".to_string(), Some(96)))
        );
        assert_eq!(
            select_rendition("https://evil.com/abc_160.mp4", true, None),
            None
        );
    }

    #[test]
    fn des_decrypt_media_url_roundtrips() {
        let raw = "http://aac.saavncdn.com/999/test_160.mp4";
        let enc_b64 = encrypt_for_test(raw);
        assert_eq!(
            decrypt_media_url(&enc_b64).as_deref(),
            Some("https://aac.saavncdn.com/999/test_160.mp4")
        );
    }
}
