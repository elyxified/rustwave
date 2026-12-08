use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Result;
use hmac::{Hmac, Mac};
use parking_lot::Mutex;
use regex::Regex;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha1::Sha1;

use lastwave_core::{AppDatabase, PlayableTrack, shared_http_client};
use lastwave_innertube::{InnerTubeClient, is_disallowed_music_title, score_track_candidate};

use crate::playlist_import::{
    ImportedPlaylistReport, PlaylistLinkPage, PlaylistLinkRow, PlaylistLinkSource,
    import_playlist_page,
};

type HmacSha1 = Hmac<Sha1>;

const ORIGIN: &str = "https://open.spotify.com";
const APP_VERSION: &str = "1.2.62.476.g2ad6e7f3";
const CLIENT_ID: &str = "d8a5ed958d274c2e8ee717e6a4b0971d";
const CLIENT_TOKEN_URL: &str = "https://clienttoken.spotify.com/v1/clienttoken";
const SERVER_TIME_URL: &str = "https://open.spotify.com/api/server-time";
const SESSION_TOKEN_URL: &str = "https://open.spotify.com/api/token";
const PATHFINDER_V1_URL: &str = "https://api-partner.spotify.com/pathfinder/v1/query";
const PATHFINDER_V2_URL: &str = "https://api-partner.spotify.com/pathfinder/v2/query";
const HOME_OPERATION: &str = "home";

const WEB_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
    (KHTML, like Gecko) Chrome/135.0.0.0 Safari/537.36";
const CLIENT_TOKEN_UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 \
    (KHTML, like Gecko) Chrome/135.0.0.0 Safari/537.36";

const SECRETS_DICT_URLS: &[&str] = &[
    "https://raw.githubusercontent.com/xyloflake/spot-secrets-go/refs/heads/main/secrets/secretDict.json",
    "https://cdn.jsdelivr.net/gh/xyloflake/spot-secrets-go@main/secrets/secretDict.json",
];

const KNOWN_LIBRARY_HASH: &str = "390c78e5b951029bad359785e69b07b536a509c581cbcd0aded5e5067f187455";
const KNOWN_PLAYLIST_HASH: &str = "21ea11a6ac75a5f3e01fd365d29c18e0a4a8b7dc09f89bbb5d73910190c6acaf";
const KNOWN_LIKED_HASH: &str = "087278b20b743578a6262c2b0b4bcd20d879c503cc359a2285baf083ef944240";
const SEARCH_TRACKS_HASH: &str = "bc1ca2fcd0ba1013a0fc88e6cc4f190af501851e3dafd3e1ef85840297694428";
const SONG_RADIO_ENDPOINT: &str = "https://spclient.wg.spotify.com/inspiredby-mix/v2/seed_to_playlist";

const MIN_PERSONAL_TOKEN_LEN: usize = 100;
const TOKEN_GRACE_MS: u64 = 60_000;
const MAX_SECRET_ATTEMPTS: usize = 4;

static SPDC_KV_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"sp_dc\s*=\s*([^;\s]+)").unwrap());
static SPDC_TABLE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:^|\s)sp_dc\s+(\S+)").unwrap());
static PLAYER_BUNDLE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"https://open\.spotifycdn\.com/cdn/build/web-player/[A-Za-z0-9._~-]+\.(?:js|mjs)")
        .unwrap()
});
static OP_HASH_TUPLE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"["'](\w+)["']\s*,\s*["']query["']\s*,\s*["']([0-9a-f]{64})["']"#).unwrap()
});
static OP_HASH_NAMED_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"name:\s*["'](\w+)["']\s*,\s*operation:\s*["']query["']\s*,\s*sha256Hash:\s*["']([0-9a-f]{64})["']"#).unwrap()
});
static SECRET_EXTRACT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"secret:\s*(?:'((?:[^'\\]|\\.)*)'|"((?:[^"\\]|\\.)*)")\s*,\s*version:\s*(\d+)"#)
        .unwrap()
});

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpotifySessionCheck {
    Ok,
    Missing,
    Refused,
    Unreachable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpotifySecret {
    pub value: String,
    pub version: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpotifyPlaylistSummary {
    pub id: String,
    pub name: String,
    pub description: String,
    pub artwork_url: String,
    pub track_count: usize,
    pub owner: String,
}

impl SpotifyPlaylistSummary {
    pub const LIKED_ID: &'static str = "__liked__";
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpotifyTrackRow {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub artwork_url: String,
    pub duration_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpotifyPlaylistContent {
    pub title: String,
    pub owner: String,
    pub artwork_url: String,
    pub tracks: Vec<SpotifyTrackRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpotifyHomeItem {
    pub kind: String,
    pub id: String,
    pub name: String,
    pub subtitle: String,
    pub artwork_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpotifyHomeSection {
    pub title: String,
    pub items: Vec<SpotifyHomeItem>,
}

impl SpotifyPlaylistContent {
    pub fn into_link_page(&self) -> PlaylistLinkPage {
        PlaylistLinkPage {
            source: PlaylistLinkSource::Spotify,
            title: self.title.clone(),
            rows: self
                .tracks
                .iter()
                .map(|t| PlaylistLinkRow {
                    title: t.title.clone(),
                    artist: t.artist.clone(),
                    album: t.album.clone(),
                    artwork_url: t.artwork_url.clone(),
                    duration_secs: t.duration_secs,
                })
                .collect(),
        }
    }
}

/// Accepts `sp_dc=...`, a full Cookie header, the bare token value, or a row pasted
/// from browser DevTools cookie tables.
pub fn new_spotify_device_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

pub fn clean_sp_dc(raw: &str) -> String {
    let mut v = raw.trim().to_string();
    if let Some(cap) = SPDC_KV_RE.captures(&v) {
        if let Some(m) = cap.get(1) {
            v = m.as_str().to_string();
        }
    } else if let Some(cap) = SPDC_TABLE_RE.captures(&v) {
        if let Some(m) = cap.get(1) {
            v = m.as_str().to_string();
        }
    }
    v = v.replace(['"', '\''], "");
    v.retain(|c| !c.is_whitespace() && !matches!(c, '\u{200B}'..='\u{200D}' | '\u{FEFF}'));
    if v.contains('%') {
        if let Ok(decoded) = percent_decode(&v) {
            v = decoded;
        }
    }
    v
}

fn percent_decode(s: &str) -> Result<String, std::string::FromUtf8Error> {
    let mut bytes = Vec::with_capacity(s.len());
    let raw = s.as_bytes();
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%' && i + 2 < raw.len() {
            if let Ok(hex_str) = std::str::from_utf8(&raw[i + 1..i + 3]) {
                if let Ok(b) = u8::from_str_radix(hex_str, 16) {
                    bytes.push(b);
                    i += 3;
                    continue;
                }
            }
        }
        bytes.push(raw[i]);
        i += 1;
    }
    String::from_utf8(bytes)
}

/// RFC 4226 / RFC 6238 HMAC-SHA1 TOTP (6 digits, 30-second step).
pub fn generate_otp(key: &[u8], timestamp_secs: u64) -> String {
    let counter = timestamp_secs / 30;
    let mut mac = HmacSha1::new_from_slice(key).expect("HMAC accepts any key length");
    mac.update(&counter.to_be_bytes());
    let digest = mac.finalize().into_bytes();
    let offset = (digest[digest.len() - 1] & 0x0f) as usize;
    let binary = ((digest[offset] as u32 & 0x7f) << 24)
        | ((digest[offset + 1] as u32 & 0xff) << 16)
        | ((digest[offset + 2] as u32 & 0xff) << 8)
        | (digest[offset + 3] as u32 & 0xff);
    format!("{:06}", binary % 1_000_000)
}

fn fallback_secrets() -> Vec<SpotifySecret> {
    let specs: &[(&[u8], i32)] = &[
        (
            &[
                44, 55, 47, 42, 70, 40, 34, 114, 76, 74, 50, 111, 120, 97, 75, 76, 94, 102, 43, 69,
                49, 120, 118, 80, 64, 78,
            ],
            61,
        ),
        (
            &[
                79, 109, 69, 123, 90, 65, 46, 74, 94, 34, 58, 48, 70, 71, 92, 85, 122, 63, 91, 64,
                87, 87,
            ],
            60,
        ),
        (
            &[
                123, 105, 79, 70, 110, 59, 52, 125, 60, 49, 80, 70, 89, 75, 80, 86, 63, 53, 123, 37,
                117, 49, 52, 93, 77, 62, 47, 86, 48, 104, 68, 72,
            ],
            59,
        ),
    ];
    specs
        .iter()
        .map(|(codes, ver)| SpotifySecret {
            value: codes.iter().map(|&b| b as char).collect(),
            version: *ver,
        })
        .collect()
}

pub fn parse_secret_dict(body: &str) -> Vec<SpotifySecret> {
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(body) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (k, v) in map {
        let Ok(version) = k.parse::<i32>() else {
            continue;
        };
        let Some(arr) = v.as_array() else {
            continue;
        };
        if arr.is_empty() {
            continue;
        }
        let mut s = String::with_capacity(arr.len());
        for item in arr {
            if let Some(code) = item.as_u64() {
                if let Some(ch) = char::from_u32(code as u32) {
                    s.push(ch);
                }
            }
        }
        if !s.is_empty() {
            out.push(SpotifySecret { value: s, version });
        }
    }
    out.sort_by(|a, b| b.version.cmp(&a.version));
    out
}

pub fn decode_stored_secret(raw: &str) -> Option<SpotifySecret> {
    if raw.trim().is_empty() {
        return None;
    }
    let val: Value = serde_json::from_str(raw).ok()?;
    let version = val.get("v")?.as_i64()? as i32;
    let codes = val.get("c")?.as_array()?;
    if codes.is_empty() {
        return None;
    }
    let value: String = codes
        .iter()
        .filter_map(|n| n.as_u64().and_then(|c| char::from_u32(c as u32)))
        .collect();
    if value.is_empty() {
        None
    } else {
        Some(SpotifySecret { value, version })
    }
}

pub fn encode_stored_secret(secret: &SpotifySecret) -> String {
    let codes: Vec<u32> = secret.value.chars().map(|c| c as u32).collect();
    json!({ "v": secret.version, "c": codes }).to_string()
}

fn xor_secret_key(secret: &SpotifySecret) -> Vec<u8> {
    let mut key_text = String::new();
    for (i, ch) in secret.value.chars().enumerate() {
        let code = (ch as u32) ^ (((i as u32) % 33) + 9);
        key_text.push_str(&code.to_string());
    }
    key_text.into_bytes()
}

fn unescape_js_string(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\\' && i + 1 < chars.len() {
            match chars[i + 1] {
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                other => out.push(other),
            }
            i += 2;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

fn extract_player_secrets_from_script(script: &str) -> Vec<SpotifySecret> {
    let mut out = Vec::new();
    for cap in SECRET_EXTRACT_RE.captures_iter(script) {
        let raw = cap.get(1).or_else(|| cap.get(2)).map(|m| m.as_str()).unwrap_or("");
        let ver = cap.get(3).and_then(|m| m.as_str().parse::<i32>().ok());
        if let (false, Some(version)) = (raw.is_empty(), ver) {
            out.push(SpotifySecret {
                value: unescape_js_string(raw),
                version,
            });
        }
    }
    out.sort_by(|a, b| b.version.cmp(&a.version));
    out
}

fn extract_query_hashes_from_script(script: &str, out: &mut HashMap<String, String>) {
    for cap in OP_HASH_TUPLE_RE.captures_iter(script) {
        if let (Some(op), Some(hash)) = (cap.get(1), cap.get(2)) {
            out.entry(op.as_str().to_string())
                .or_insert_with(|| hash.as_str().to_string());
        }
    }
    for cap in OP_HASH_NAMED_RE.captures_iter(script) {
        if let (Some(op), Some(hash)) = (cap.get(1), cap.get(2)) {
            out.entry(op.as_str().to_string())
                .or_insert_with(|| hash.as_str().to_string());
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Default)]
struct AuthCache {
    sp_dc: String,
    personal_token: Option<String>,
    personal_exp_ms: u64,
    guest_token: Option<String>,
    guest_exp_ms: u64,
    client_token: Option<String>,
    client_exp_ms: u64,
    remembered_secret: String,
    live_secrets: Option<(u64, Vec<SpotifySecret>)>,
    live_hashes: HashMap<String, String>,
}

/// Pure-Rust Spotify Web session client authenticating via user `sp_dc` cookie +
/// RFC 6238 TOTP token exchange and `clienttoken` minting.
#[derive(Clone)]
pub struct SpotifyAuth {
    http: Client,
    cache: Arc<Mutex<AuthCache>>,
}

impl Default for SpotifyAuth {
    fn default() -> Self {
        Self::new()
    }
}

impl SpotifyAuth {
    pub fn new() -> Self {
        Self {
            http: shared_http_client().clone(),
            cache: Arc::new(Mutex::new(AuthCache::default())),
        }
    }

    pub fn invalidate(&self) {
        let mut g = self.cache.lock();
        g.personal_token = None;
        g.personal_exp_ms = 0;
        g.live_hashes.clear();
    }

    fn web_headers(sp_dc: &str) -> reqwest::header::HeaderMap {
        let mut h = reqwest::header::HeaderMap::new();
        let cookie = format!("sp_dc={sp_dc}");
        let entries = [
            ("User-Agent", WEB_UA),
            ("Accept", "application/json"),
            ("Cookie", cookie.as_str()),
            ("App-platform", "WebPlayer"),
            ("Spotify-App-Version", APP_VERSION),
            ("Origin", ORIGIN),
            ("Referer", "https://open.spotify.com/"),
        ];
        for (k, v) in entries {
            if let (Ok(name), Ok(val)) = (
                reqwest::header::HeaderName::from_bytes(k.as_bytes()),
                reqwest::header::HeaderValue::from_str(v),
            ) {
                h.insert(name, val);
            }
        }
        h
    }

    async fn server_seconds(&self, sp_dc: &str) -> u64 {
        let resp = self
            .http
            .get(SERVER_TIME_URL)
            .headers(Self::web_headers(sp_dc))
            .send()
            .await;
        if let Ok(r) = resp {
            if r.status().is_success() {
                if let Ok(json) = r.json::<Value>().await {
                    if let Some(ts) = json.get("serverTime").and_then(Value::as_u64) {
                        return ts;
                    }
                }
            }
        }
        now_ms() / 1000
    }

    fn push_unique_secret(
        out: &mut Vec<SpotifySecret>,
        seen: &mut HashSet<String>,
        s: SpotifySecret,
    ) {
        let k = format!("{}:{}", s.version, s.value);
        if seen.insert(k) {
            out.push(s);
        }
    }

    /// Streams web-player JS bundles one by one, extracting hashes and TOTP secrets
    /// without buffering multiple megabyte scripts in RAM simultaneously.
    async fn scan_player_bundles(&self, max_bundles: usize, stop_when_ready: bool) -> Vec<SpotifySecret> {
        let Ok(page_resp) = self
            .http
            .get(ORIGIN)
            .header("User-Agent", WEB_UA)
            .header(
                "Accept",
                "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
            )
            .send()
            .await
        else {
            return Vec::new();
        };
        if !page_resp.status().is_success() {
            return Vec::new();
        }
        let Ok(html) = page_resp.text().await else {
            return Vec::new();
        };
        let mut urls = Vec::new();
        let mut seen = HashSet::new();
        for m in PLAYER_BUNDLE_RE.find_iter(&html) {
            let u = m.as_str().to_string();
            if seen.insert(u.clone()) {
                urls.push(u);
                if urls.len() >= max_bundles {
                    break;
                }
            }
        }
        drop(html);

        let mut secrets = Vec::new();
        for u in urls {
            if let Ok(r) = self
                .http
                .get(&u)
                .header("User-Agent", WEB_UA)
                .header("Referer", ORIGIN)
                .send()
                .await
            {
                if r.status().is_success() {
                    if let Ok(txt) = r.text().await {
                        {
                            let mut g = self.cache.lock();
                            extract_query_hashes_from_script(&txt, &mut g.live_hashes);
                        }
                        secrets.extend(extract_player_secrets_from_script(&txt));
                    }
                }
            }
            if stop_when_ready && !secrets.is_empty() {
                let g = self.cache.lock();
                let has_core_hashes = g.live_hashes.contains_key("fetchPlaylist")
                    && g.live_hashes.contains_key("libraryV3")
                    && g.live_hashes.contains_key(HOME_OPERATION);
                if has_core_hashes {
                    break;
                }
            }
        }
        secrets.sort_by(|a, b| b.version.cmp(&a.version));
        secrets
    }

    async fn player_secrets(&self) -> Vec<SpotifySecret> {
        let t = now_ms();
        if let Some((fetched_at, cached)) = self.cache.lock().live_secrets.clone() {
            if t.saturating_sub(fetched_at) < 6 * 3600 * 1000 && !cached.is_empty() {
                return cached;
            }
        }
        let secrets = self.scan_player_bundles(8, true).await;
        if !secrets.is_empty() {
            self.cache.lock().live_secrets = Some((now_ms(), secrets.clone()));
        }
        secrets
    }

    async fn read_remote_secret_dict(&self) -> Vec<SpotifySecret> {
        for url in SECRETS_DICT_URLS {
            if let Ok(resp) = self.http.get(*url).send().await {
                if resp.status().is_success() {
                    if let Ok(txt) = resp.text().await {
                        let parsed = parse_secret_dict(&txt);
                        if !parsed.is_empty() {
                            return parsed;
                        }
                    }
                }
            }
        }
        Vec::new()
    }

    fn fast_secret_candidates(remembered_raw: &str) -> (Vec<SpotifySecret>, HashSet<String>) {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        if let Some(s) = decode_stored_secret(remembered_raw) {
            Self::push_unique_secret(&mut out, &mut seen, s);
        }
        for s in fallback_secrets() {
            Self::push_unique_secret(&mut out, &mut seen, s);
        }
        (out, seen)
    }

    async fn request_personal_token(
        &self,
        sp_dc: &str,
        otp_client: &str,
        otp_server: &str,
        version: i32,
        reason: &str,
    ) -> Option<Value> {
        let url = format!(
            "{SESSION_TOKEN_URL}?reason={reason}&productType=web-player\
             &totp={otp_client}&totpServer={otp_server}&totpVer={version}"
        );
        let resp = self
            .http
            .get(&url)
            .headers(Self::web_headers(sp_dc))
            .send()
            .await
            .ok()?;
        if !resp.status().is_success() {
            return None;
        }
        resp.json::<Value>().await.ok()
    }

    async fn try_secrets(
        &self,
        cookie: &str,
        client_secs: u64,
        server_secs: u64,
        secrets: Vec<SpotifySecret>,
        saw_answer: &mut bool,
    ) -> Option<String> {
        for secret in secrets {
            let key = xor_secret_key(&secret);
            let otp_client = generate_otp(&key, client_secs);
            let otp_server = generate_otp(&key, server_secs);
            for reason in ["transport", "init"] {
                let Some(json) = self
                    .request_personal_token(cookie, &otp_client, &otp_server, secret.version, reason)
                    .await
                else {
                    continue;
                };
                *saw_answer = true;
                let is_anon = json.get("isAnonymous").and_then(Value::as_bool) == Some(true);
                let token = json.get("accessToken").and_then(Value::as_str).unwrap_or("");
                if !is_anon && token.len() >= MIN_PERSONAL_TOKEN_LEN {
                    let exp_ms = json
                        .get("accessTokenExpirationTimestampMs")
                        .and_then(Value::as_u64)
                        .unwrap_or_else(|| now_ms() + 3_600_000);
                    let encoded_secret = encode_stored_secret(&secret);
                    let mut g = self.cache.lock();
                    g.sp_dc = cookie.to_string();
                    g.personal_token = Some(token.to_string());
                    g.personal_exp_ms = exp_ms;
                    g.remembered_secret = encoded_secret.clone();
                    return Some(encoded_secret);
                }
            }
        }
        None
    }

    /// Exchanges `sp_dc` for a personal Web Player token and reports status plus any updated OTP secret JSON.
    pub async fn verify_and_connect(
        &self,
        raw_sp_dc: &str,
        remembered_secret: &str,
    ) -> (SpotifySessionCheck, Option<String>) {
        let cookie = clean_sp_dc(raw_sp_dc);
        if cookie.is_empty() {
            return (SpotifySessionCheck::Missing, None);
        }

        let server_secs = self.server_seconds(&cookie).await;
        let client_secs = now_ms() / 1000;
        let mut saw_answer = false;

        // Try remembered and built-in secrets first so cold starts skip downloading multi-MB JS bundles.
        let (fast_list, mut tried) = Self::fast_secret_candidates(remembered_secret);
        let fast_batch: Vec<SpotifySecret> = fast_list.into_iter().take(MAX_SECRET_ATTEMPTS).collect();
        if let Some(encoded_secret) = self
            .try_secrets(&cookie, client_secs, server_secs, fast_batch, &mut saw_answer)
            .await
        {
            return (SpotifySessionCheck::Ok, Some(encoded_secret));
        }

        // Only fetch remote web-player bundles or secret dict when fast secrets failed.
        let mut fallback_remote = Vec::new();
        for s in self.player_secrets().await {
            Self::push_unique_secret(&mut fallback_remote, &mut tried, s);
        }
        if fallback_remote.is_empty() {
            for s in self.read_remote_secret_dict().await {
                Self::push_unique_secret(&mut fallback_remote, &mut tried, s);
            }
        }
        if let Some(encoded_secret) = self
            .try_secrets(
                &cookie,
                client_secs,
                server_secs,
                fallback_remote.into_iter().take(MAX_SECRET_ATTEMPTS).collect(),
                &mut saw_answer,
            )
            .await
        {
            return (SpotifySessionCheck::Ok, Some(encoded_secret));
        }

        if saw_answer {
            (SpotifySessionCheck::Refused, None)
        } else {
            (SpotifySessionCheck::Unreachable, None)
        }
    }

    pub async fn personal_token(
        &self,
        raw_sp_dc: &str,
        remembered_secret: &str,
    ) -> Result<(String, Option<String>)> {
        let cookie = clean_sp_dc(raw_sp_dc);
        if cookie.is_empty() {
            anyhow::bail!("Spotify sp_dc cookie is not configured.");
        }
        {
            let g = self.cache.lock();
            if g.sp_dc == cookie {
                if let Some(ref tok) = g.personal_token {
                    if now_ms() + TOKEN_GRACE_MS < g.personal_exp_ms {
                        return Ok((tok.clone(), None));
                    }
                }
            }
        }
        let sec = if remembered_secret.is_empty() {
            self.cache.lock().remembered_secret.clone()
        } else {
            remembered_secret.to_string()
        };
        let (check, updated_secret) = self.verify_and_connect(&cookie, &sec).await;
        match check {
            SpotifySessionCheck::Ok => {
                let tok = self
                    .cache
                    .lock()
                    .personal_token
                    .clone()
                    .ok_or_else(|| anyhow::anyhow!("Spotify token missing after verify"))?;
                Ok((tok, updated_secret))
            }
            SpotifySessionCheck::Refused => anyhow::bail!(
                "Spotify refused the sp_dc cookie (guest session returned — copy a fresh sp_dc from open.spotify.com)."
            ),
            SpotifySessionCheck::Missing => anyhow::bail!("Spotify sp_dc cookie is empty."),
            SpotifySessionCheck::Unreachable => {
                anyhow::bail!("Could not reach Spotify auth servers.")
            }
        }
    }

    pub async fn public_or_personal_token(
        &self,
        raw_sp_dc: &str,
        remembered_secret: &str,
    ) -> Result<String> {
        let cookie = clean_sp_dc(raw_sp_dc);
        if !cookie.is_empty() {
            if let Ok((tok, _)) = self.personal_token(&cookie, remembered_secret).await {
                return Ok(tok);
            }
        }
        {
            let g = self.cache.lock();
            if let Some(ref tok) = g.guest_token {
                if now_ms() + TOKEN_GRACE_MS < g.guest_exp_ms {
                    return Ok(tok.clone());
                }
            }
        }
        let server_secs = self.server_seconds("").await;
        let client_secs = now_ms() / 1000;
        let (fast_list, _) = Self::fast_secret_candidates(remembered_secret);
        for secret in fast_list.into_iter().take(MAX_SECRET_ATTEMPTS) {
            let key = xor_secret_key(&secret);
            let otp_client = generate_otp(&key, client_secs);
            let otp_server = generate_otp(&key, server_secs);
            for reason in ["init", "transport"] {
                let Some(json) = self
                    .request_personal_token("", &otp_client, &otp_server, secret.version, reason)
                    .await
                else {
                    continue;
                };
                let token = json.get("accessToken").and_then(Value::as_str).unwrap_or("");
                if token.len() >= 60 {
                    let exp_ms = json
                        .get("accessTokenExpirationTimestampMs")
                        .and_then(Value::as_u64)
                        .unwrap_or_else(|| now_ms() + 1_800_000);
                    let mut g = self.cache.lock();
                    g.guest_token = Some(token.to_string());
                    g.guest_exp_ms = exp_ms;
                    return Ok(token.to_string());
                }
            }
        }
        anyhow::bail!("Could not acquire Spotify public Web Player token.")
    }

    pub async fn client_token(&self, device_id: &str) -> Option<String> {
        {
            let g = self.cache.lock();
            if let Some(ref tok) = g.client_token {
                if now_ms() + TOKEN_GRACE_MS < g.client_exp_ms {
                    return Some(tok.clone());
                }
            }
        }
        let did = if device_id.trim().is_empty() {
            uuid::Uuid::new_v4().to_string()
        } else {
            device_id.to_string()
        };
        let body = json!({
            "client_data": {
                "client_version": APP_VERSION,
                "client_id": CLIENT_ID,
                "js_sdk_data": {
                    "device_brand": "Apple",
                    "device_model": "unknown",
                    "os": "macos",
                    "os_version": "10.15.7",
                    "device_id": did,
                    "device_type": "computer"
                }
            }
        });
        let resp = self
            .http
            .post(CLIENT_TOKEN_URL)
            .header("User-Agent", CLIENT_TOKEN_UA)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json")
            .json(&body)
            .send()
            .await
            .ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let json = resp.json::<Value>().await.ok()?;
        let granted = json.get("granted_token")?;
        let token = granted.get("token")?.as_str()?.to_string();
        let ttl_secs = granted
            .get("expires_after_seconds")
            .and_then(Value::as_u64)
            .unwrap_or(7200);
        let mut g = self.cache.lock();
        g.client_token = Some(token.clone());
        g.client_exp_ms = now_ms() + ttl_secs * 1000;
        Some(token)
    }

    async fn query_hash(&self, operation: &str, known_default: &str, force_refresh: bool) -> String {
        if !force_refresh {
            if let Some(h) = self.cache.lock().live_hashes.get(operation).cloned() {
                return h;
            }
        }
        if force_refresh || known_default.is_empty() {
            let _ = self.scan_player_bundles(12, false).await;
            if let Some(h) = self.cache.lock().live_hashes.get(operation).cloned() {
                return h;
            }
        }
        known_default.to_string()
    }
}

/// High-level Spotify Web Player Pathfinder GraphQL client powered by [`SpotifyAuth`].
#[derive(Clone)]
pub struct SpotifyWebApi {
    pub auth: SpotifyAuth,
}

impl Default for SpotifyWebApi {
    fn default() -> Self {
        Self::new(SpotifyAuth::new())
    }
}

impl SpotifyWebApi {
    pub fn new(auth: SpotifyAuth) -> Self {
        Self { auth }
    }

    async fn pathfinder_query(
        &self,
        sp_dc: &str,
        remembered_secret: &str,
        device_id: &str,
        operation: &str,
        known_hash: &str,
        variables: &Value,
    ) -> Result<Value> {
        let mut refreshed_auth = false;
        let (mut personal, _) = self.auth.personal_token(sp_dc, remembered_secret).await?;
        let mut client_tok = self.auth.client_token(device_id).await;
        let vars_str = serde_json::to_string(variables)?;

        for refresh in [false, true] {
            let hash = self.auth.query_hash(operation, known_hash, refresh).await;
            let ext_str = serde_json::to_string(&json!({
                "persistedQuery": {
                    "version": 1,
                    "sha256Hash": hash
                }
            }))?;

            let mut req = self
                .auth
                .http
                .get(PATHFINDER_V1_URL)
                .query(&[
                    ("operationName", operation),
                    ("variables", vars_str.as_str()),
                    ("extensions", ext_str.as_str()),
                ])
                .header("Authorization", format!("Bearer {personal}"))
                .header("User-Agent", WEB_UA)
                .header("Accept", "application/json");
            if let Some(ref ct) = client_tok {
                req = req.header("Client-Token", ct);
            }
            let resp = req.send().await?;
            let status = resp.status();
            if status.is_success() {
                let json: Value = resp.json().await?;
                if let Some(errs) = json.get("errors") {
                    if !refresh {
                        continue;
                    }
                    anyhow::bail!("Spotify Pathfinder {operation} GraphQL error: {errs}");
                }
                return Ok(json);
            }
            if status.as_u16() == 401 {
                self.auth.invalidate();
                if !refreshed_auth {
                    refreshed_auth = true;
                    personal = self.auth.personal_token(sp_dc, remembered_secret).await?.0;
                    client_tok = self.auth.client_token(device_id).await;
                    continue;
                }
                anyhow::bail!("Spotify access token expired or unauthorized (HTTP 401).");
            }
            if !refresh {
                continue;
            }
            anyhow::bail!("Spotify Pathfinder {operation} failed (HTTP {status}).");
        }
        anyhow::bail!("Spotify Pathfinder query failed for {operation}")
    }

    async fn pathfinder_post_query(
        &self,
        sp_dc: &str,
        remembered_secret: &str,
        device_id: &str,
        operation: &str,
        known_hash: &str,
        variables: &Value,
    ) -> Result<Value> {
        let (personal, _) = self.auth.personal_token(sp_dc, remembered_secret).await?;
        let client_tok = self.auth.client_token(device_id).await;
        let hash = self.auth.query_hash(operation, known_hash, false).await;
        if hash.is_empty() {
            anyhow::bail!("No Pathfinder hash available for {operation}");
        }
        let body = json!({
            "operationName": operation,
            "variables": variables,
            "extensions": {
                "persistedQuery": {
                    "version": 1,
                    "sha256Hash": hash
                }
            }
        });
        let mut req = self
            .auth
            .http
            .post(PATHFINDER_V2_URL)
            .header("Authorization", format!("Bearer {personal}"))
            .header("User-Agent", WEB_UA)
            .header("Accept", "application/json")
            .header("Content-Type", "application/json")
            .json(&body);
        if let Some(ref ct) = client_tok {
            req = req.header("Client-Token", ct);
        }
        let resp = req.send().await?;
        let status = resp.status();
        if !status.is_success() {
            anyhow::bail!("Spotify Pathfinder POST {operation} failed (HTTP {status}).");
        }
        let json: Value = resp.json().await?;
        if let Some(errs) = json.get("errors") {
            anyhow::bail!("Spotify Pathfinder POST {operation} GraphQL error: {errs}");
        }
        Ok(json)
    }

    /// Executes a public-capable Pathfinder query (uses personal `sp_dc` token when signed in,
    /// falling back transparently to an anonymous Spotify Web Player token).
    async fn pathfinder_public_query(
        &self,
        sp_dc: &str,
        remembered_secret: &str,
        device_id: &str,
        operation: &str,
        hash: &str,
        variables: &Value,
    ) -> Result<Value> {
        let token = self
            .auth
            .public_or_personal_token(sp_dc, remembered_secret)
            .await?;
        let client_tok = self.auth.client_token(device_id).await;
        let vars_str = serde_json::to_string(variables)?;
        let ext_str = serde_json::to_string(&json!({
            "persistedQuery": {
                "version": 1,
                "sha256Hash": hash
            }
        }))?;
        let mut req = self
            .auth
            .http
            .get(PATHFINDER_V1_URL)
            .query(&[
                ("operationName", operation),
                ("variables", vars_str.as_str()),
                ("extensions", ext_str.as_str()),
            ])
            .header("Authorization", format!("Bearer {token}"))
            .header("App-Platform", "WebPlayer")
            .header("User-Agent", WEB_UA)
            .header("Accept", "application/json");
        if let Some(ref ct) = client_tok {
            req = req.header("Client-Token", ct);
        }
        let resp = req.send().await?;
        let status = resp.status();
        if status.as_u16() == 401 {
            let mut g = self.auth.cache.lock();
            g.guest_token = None;
            g.guest_exp_ms = 0;
        }
        if !status.is_success() {
            anyhow::bail!("Spotify Pathfinder {operation} failed (HTTP {status}).");
        }
        let json: Value = resp.json().await?;
        if let Some(errs) = json.get("errors") {
            anyhow::bail!("Spotify Pathfinder {operation} GraphQL error: {errs}");
        }
        Ok(json)
    }

    /// Searches Spotify's clean studio track catalog (official titles, artists, albums,
    /// durations, and square cover art) without requiring user login.
    pub async fn search_tracks_catalog(
        &self,
        sp_dc: &str,
        remembered_secret: &str,
        device_id: &str,
        query: &str,
        limit: usize,
    ) -> Result<Vec<(String, PlayableTrack)>> {
        let q = query.trim();
        if q.is_empty() {
            return Ok(Vec::new());
        }
        let vars = json!({
            "searchTerm": q,
            "offset": 0,
            "limit": limit.clamp(1, 30),
            "numberOfTopResults": 5,
            "includeAudiobooks": false,
            "includePreReleases": false,
        });
        let root = self
            .pathfinder_public_query(
                sp_dc,
                remembered_secret,
                device_id,
                "searchTracks",
                SEARCH_TRACKS_HASH,
                &vars,
            )
            .await?;
        Ok(parse_search_tracks_v2(&root, q))
    }

    /// Spotify's own Song Radio ("Go to song radio"): maps a matched track seed
    /// to Spotify's inspired-by-mix playlist and loads its tracks.
    pub async fn song_radio(
        &self,
        sp_dc: &str,
        remembered_secret: &str,
        device_id: &str,
        title: &str,
        artist: &str,
        duration_ms: u64,
    ) -> Vec<PlayableTrack> {
        let Ok((personal, _)) = self.auth.personal_token(sp_dc, remembered_secret).await else {
            return Vec::new();
        };
        let q = format!("{} {}", title.trim(), artist.trim()).trim().to_string();
        let Ok(hits) = self
            .search_tracks_catalog(sp_dc, remembered_secret, device_id, &q, 8)
            .await
        else {
            return Vec::new();
        };
        let Some((track_id, _)) = hits.into_iter().max_by_key(|(_, cand)| {
            score_track_candidate(title, artist, duration_ms, cand)
        }) else {
            return Vec::new();
        };
        let client_tok = self.auth.client_token(device_id).await;
        let url = format!("{SONG_RADIO_ENDPOINT}/spotify:track:{track_id}");
        let mut req = self
            .auth
            .http
            .get(&url)
            .query(&[("response-format", "json")])
            .header("Authorization", format!("Bearer {personal}"))
            .header("App-Platform", "WebPlayer")
            .header("User-Agent", WEB_UA)
            .header("Accept", "application/json");
        if let Some(ref ct) = client_tok {
            req = req.header("Client-Token", ct);
        }
        let Ok(resp) = req.send().await else {
            return Vec::new();
        };
        if !resp.status().is_success() {
            return Vec::new();
        }
        let Ok(json) = resp.json::<Value>().await else {
            return Vec::new();
        };
        let Some(playlist_id) = song_radio_playlist_id(&json) else {
            return Vec::new();
        };
        let Ok(content) = self
            .fetch_playlist_content(sp_dc, remembered_secret, device_id, &playlist_id)
            .await
        else {
            return Vec::new();
        };
        content
            .tracks
            .into_iter()
            .filter(|r| !is_disallowed_music_title(&r.title, ""))
            .map(|r| PlayableTrack {
                title: r.title,
                artist: r.artist,
                album: r.album,
                artwork_url: r.artwork_url,
                video_id: String::new(),
                playback_url: String::new(),
                playback_mime_type: String::new(),
                duration_ms: r.duration_secs.saturating_mul(1000),
                album_browse_id: String::new(),
            })
            .collect()
    }

    /// Lists the signed-in Spotify account's Liked Songs (if non-empty) and playlists.
    pub async fn user_playlists(
        &self,
        sp_dc: &str,
        remembered_secret: &str,
        device_id: &str,
    ) -> Result<Vec<SpotifyPlaylistSummary>> {
        let mut out = Vec::new();

        // Probe Liked Songs count first so it leads the list when non-empty.
        if let Ok(liked_head) = self
            .pathfinder_query(
                sp_dc,
                remembered_secret,
                device_id,
                "fetchLibraryTracks",
                KNOWN_LIKED_HASH,
                &json!({ "offset": 0, "limit": 1 }),
            )
            .await
        {
            let liked_total = liked_head
                .pointer("/data/me/library/tracks/totalCount")
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize;
            if liked_total > 0 {
                out.push(SpotifyPlaylistSummary {
                    id: SpotifyPlaylistSummary::LIKED_ID.to_string(),
                    name: "Liked Songs".to_string(),
                    description: "Your Spotify Liked Songs library".to_string(),
                    artwork_url: String::new(),
                    track_count: liked_total,
                    owner: "Spotify".to_string(),
                });
            }
        }

        let mut offset = 0usize;
        for _page in 0..6 {
            let vars = json!({
                "filters": ["Playlists"],
                "order": Value::Null,
                "textFilter": Value::Null,
                "features": [],
                "limit": 50,
                "offset": offset,
                "flatten": false,
                "expandedFolders": [],
                "folderUri": Value::Null,
                "includeFoldersWhenFlattening": true
            });
            let root = self
                .pathfinder_query(
                    sp_dc,
                    remembered_secret,
                    device_id,
                    "libraryV3",
                    KNOWN_LIBRARY_HASH,
                    &vars,
                )
                .await?;
            let Some(lib) = root.pointer("/data/me/libraryV3") else {
                break;
            };
            let Some(items) = lib.get("items").and_then(Value::as_array) else {
                break;
            };
            if items.is_empty() {
                break;
            }
            for it in items {
                let Some(wrapper) = it.get("item") else {
                    continue;
                };
                if wrapper.get("__typename").and_then(Value::as_str)
                    != Some("PlaylistResponseWrapper")
                {
                    continue;
                }
                let Some(data) = wrapper.get("data") else {
                    continue;
                };
                let uri = data.get("uri").and_then(Value::as_str).unwrap_or("");
                let Some(id) = uri.strip_prefix("spotify:playlist:") else {
                    continue;
                };
                if id.is_empty() {
                    continue;
                }
                let track_count = data
                    .pointer("/content/totalCount")
                    .or_else(|| data.pointer("/tracks/total"))
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as usize;
                out.push(SpotifyPlaylistSummary {
                    id: id.to_string(),
                    name: data
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("Spotify playlist")
                        .to_string(),
                    description: data
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    artwork_url: first_spotify_image(data.get("images")),
                    track_count,
                    owner: data
                        .pointer("/ownerV2/data/name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                });
            }
            let total = lib.get("totalCount").and_then(Value::as_u64).unwrap_or(0) as usize;
            offset += items.len();
            if offset >= total {
                break;
            }
        }

        Ok(out)
    }

    pub async fn fetch_playlist_content(
        &self,
        sp_dc: &str,
        remembered_secret: &str,
        device_id: &str,
        playlist_id: &str,
    ) -> Result<SpotifyPlaylistContent> {
        if playlist_id == SpotifyPlaylistSummary::LIKED_ID {
            self.fetch_liked_songs(sp_dc, remembered_secret, device_id)
                .await
        } else {
            self.fetch_playlist_by_id(sp_dc, remembered_secret, device_id, playlist_id)
                .await
        }
    }

    async fn fetch_playlist_by_id(
        &self,
        sp_dc: &str,
        remembered_secret: &str,
        device_id: &str,
        playlist_id: &str,
    ) -> Result<SpotifyPlaylistContent> {
        let mut tracks = Vec::new();
        let mut title = "Spotify playlist".to_string();
        let mut owner = String::new();
        let mut artwork_url = String::new();
        let mut offset = 0usize;
        let mut total = usize::MAX;

        for page in 0..30 {
            if offset >= total {
                break;
            }
            let vars = json!({
                "uri": format!("spotify:playlist:{playlist_id}"),
                "offset": offset,
                "limit": 100,
                "enableWatchFeedEntrypoint": false
            });
            let root = self
                .pathfinder_query(
                    sp_dc,
                    remembered_secret,
                    device_id,
                    "fetchPlaylist",
                    KNOWN_PLAYLIST_HASH,
                    &vars,
                )
                .await?;
            let Some(pl) = root.pointer("/data/playlistV2") else {
                if page == 0 {
                    anyhow::bail!("Spotify returned no playlistV2 data for {playlist_id}");
                }
                break;
            };
            if page == 0 {
                title = pl
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("Spotify playlist")
                    .to_string();
                owner = pl
                    .pointer("/ownerV2/data/name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                artwork_url = first_spotify_image(pl.get("images"));
            }
            total = pl
                .pointer("/content/totalCount")
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize;
            let Some(items) = pl.pointer("/content/items").and_then(Value::as_array) else {
                break;
            };
            if items.is_empty() {
                break;
            }
            for it in items {
                let data = it.pointer("/itemV2/data").or_else(|| it.get("track"));
                if let Some(row) = data.and_then(parse_spotify_track_row) {
                    tracks.push(row);
                }
            }
            offset += items.len();
        }

        Ok(SpotifyPlaylistContent {
            title,
            owner,
            artwork_url,
            tracks,
        })
    }

    async fn fetch_liked_songs(
        &self,
        sp_dc: &str,
        remembered_secret: &str,
        device_id: &str,
    ) -> Result<SpotifyPlaylistContent> {
        const PAGE_SIZE: usize = 50;
        const MAX_PAGES: usize = 40;
        let first = self
            .pathfinder_query(
                sp_dc,
                remembered_secret,
                device_id,
                "fetchLibraryTracks",
                KNOWN_LIKED_HASH,
                &json!({ "offset": 0, "limit": PAGE_SIZE }),
            )
            .await?;
        let lib_tracks = first
            .pointer("/data/me/library/tracks")
            .ok_or_else(|| anyhow::anyhow!("Spotify returned no library tracks data."))?;
        let total = lib_tracks
            .get("totalCount")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize;
        let capped_total = total.min(PAGE_SIZE * MAX_PAGES);
        let mut tracks = Vec::with_capacity(capped_total);
        if let Some(items) = lib_tracks.get("items").and_then(Value::as_array) {
            for it in items {
                let data = it.pointer("/track/data").or_else(|| it.get("track"));
                if let Some(row) = data.and_then(parse_spotify_track_row) {
                    tracks.push(row);
                }
            }
        }

        // Fetch remaining pages with bounded concurrency (3 pages in flight) in order.
        let mut next_offset = tracks.len().max(PAGE_SIZE);
        let offsets: Vec<usize> = (next_offset..capped_total).step_by(PAGE_SIZE).collect();
        for batch in offsets.chunks(3) {
            let mut set = tokio::task::JoinSet::new();
            for &off in batch {
                let api = Self {
                    auth: self.auth.clone(),
                };
                let sp_dc = sp_dc.to_string();
                let rem = remembered_secret.to_string();
                let did = device_id.to_string();
                set.spawn(async move {
                    let root = api
                        .pathfinder_query(
                            &sp_dc,
                            &rem,
                            &did,
                            "fetchLibraryTracks",
                            KNOWN_LIKED_HASH,
                            &json!({ "offset": off, "limit": PAGE_SIZE }),
                        )
                        .await?;
                    let mut rows = Vec::with_capacity(PAGE_SIZE);
                    if let Some(items) = root
                        .pointer("/data/me/library/tracks/items")
                        .and_then(Value::as_array)
                    {
                        for it in items {
                            let data = it.pointer("/track/data").or_else(|| it.get("track"));
                            if let Some(row) = data.and_then(parse_spotify_track_row) {
                                rows.push(row);
                            }
                        }
                    }
                    Ok::<(usize, Vec<SpotifyTrackRow>), anyhow::Error>((off, rows))
                });
            }
            let mut page_results = Vec::with_capacity(batch.len());
            while let Some(res) = set.join_next().await {
                if let Ok(Ok(pair)) = res {
                    page_results.push(pair);
                }
            }
            page_results.sort_by_key(|(off, _)| *off);
            for (_, rows) in page_results {
                tracks.extend(rows);
            }
            next_offset += batch.len() * PAGE_SIZE;
            let _ = next_offset;
        }

        Ok(SpotifyPlaylistContent {
            title: "Liked Songs".to_string(),
            owner: "Spotify".to_string(),
            artwork_url: String::new(),
            tracks,
        })
    }

    /// Fetches a connected Spotify playlist (or Liked Songs) and imports it into `db`
    /// by matching tracks against YouTube Music via `InnerTubeClient`.
    pub async fn import_playlist_to_db(
        &self,
        sp_dc: &str,
        remembered_secret: &str,
        device_id: &str,
        playlist_id: &str,
        innertube: &InnerTubeClient,
        db: &AppDatabase,
    ) -> Result<ImportedPlaylistReport> {
        let content = self
            .fetch_playlist_content(sp_dc, remembered_secret, device_id, playlist_id)
            .await?;
        let page = content.into_link_page();
        drop(content);
        import_playlist_page(innertube, db, page).await
    }

    /// Fetches personalized Spotify Home sections (`Made For You`, `Daily Mix`, `Discover Weekly`,
    /// `Your top mixes`, `Jump back in`, etc.) using the user's `sp_dc` cookie via Pathfinder.
    pub async fn home(
        &self,
        sp_dc: &str,
        remembered_secret: &str,
        device_id: &str,
    ) -> Result<Vec<SpotifyHomeSection>> {
        let sp_t = device_id.replace('-', "");
        let vars = json!({
            "homeEndUserIntegration": "INTEGRATION_WEB_PLAYER",
            "timeZone": detect_local_iana_timezone(),
            "sp_t": sp_t,
            "facet": "",
            "sectionItemsLimit": 12,
        });
        let root = match self
            .pathfinder_query(
                sp_dc,
                remembered_secret,
                device_id,
                HOME_OPERATION,
                "",
                &vars,
            )
            .await
        {
            Ok(v) => v,
            Err(_) => {
                self.pathfinder_post_query(
                    sp_dc,
                    remembered_secret,
                    device_id,
                    HOME_OPERATION,
                    "",
                    &vars,
                )
                .await?
            }
        };
        Ok(parse_spotify_home(&root))
    }
}

fn detect_local_iana_timezone() -> String {
    if let Ok(tz) = std::env::var("TZ") {
        let cleaned = tz.trim().trim_start_matches(':');
        if !cleaned.is_empty() && cleaned.contains('/') {
            return cleaned.to_string();
        }
    }
    if let Ok(target) = std::fs::read_link("/etc/localtime") {
        let s = target.to_string_lossy();
        if let Some(idx) = s.find("zoneinfo/") {
            let zone = &s[idx + "zoneinfo/".len()..];
            if !zone.is_empty() {
                return zone.to_string();
            }
        }
    }
    "UTC".to_string()
}

pub fn parse_spotify_home(root: &Value) -> Vec<SpotifyHomeSection> {
    let Some(sections) = root
        .pointer("/data/home/sectionContainer/sections/items")
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };

    let mut order: Vec<String> = Vec::new();
    let mut grouped: HashMap<String, (String, Vec<SpotifyHomeItem>, HashSet<String>)> =
        HashMap::new();

    for s in sections {
        let raw_title = s
            .pointer("/data/title/transformedLabel")
            .or_else(|| s.pointer("/data/title/text"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let title = if raw_title.is_empty() {
            "Made for you".to_string()
        } else {
            raw_title.to_string()
        };
        let key = title.to_lowercase();

        let Some(items) = s.pointer("/sectionItems/items").and_then(Value::as_array) else {
            continue;
        };
        let mut cards = Vec::new();
        for it in items {
            if let Some(card) = parse_spotify_home_item(it.pointer("/content/data")) {
                cards.push(card);
            }
        }
        if cards.is_empty() {
            continue;
        }

        if !grouped.contains_key(&key) {
            order.push(key.clone());
            grouped.insert(key.clone(), (title, Vec::new(), HashSet::new()));
        }
        let entry = grouped.get_mut(&key).unwrap();
        for card in cards {
            let card_key = format!("{}:{}", card.kind, card.id);
            if entry.2.insert(card_key) {
                entry.1.push(card);
            }
        }
    }

    order
        .into_iter()
        .filter_map(|k| grouped.remove(&k))
        .filter(|(_, items, _)| !items.is_empty())
        .map(|(title, items, _)| SpotifyHomeSection { title, items })
        .collect()
}

fn parse_spotify_home_item(data: Option<&Value>) -> Option<SpotifyHomeItem> {
    let data = data?;
    let uri = data.get("uri").and_then(Value::as_str).unwrap_or("");
    let mut parts = uri.split(':');
    if parts.next() != Some("spotify") {
        return None;
    }
    let kind = parts.next()?;
    let id = parts.next()?.trim().to_string();
    if id.is_empty() || parts.next().is_some() {
        return None;
    }

    let name = data
        .get("name")
        .or_else(|| data.pointer("/profile/name"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if name.is_empty() {
        return None;
    }

    match kind {
        "playlist" => Some(SpotifyHomeItem {
            kind: kind.to_string(),
            id,
            name,
            subtitle: data
                .pointer("/ownerV2/data/name")
                .and_then(Value::as_str)
                .unwrap_or("Playlist")
                .trim()
                .to_string(),
            artwork_url: first_spotify_image(data.get("images")),
        }),
        "album" => {
            let subtitle = data
                .pointer("/artists/items/0/profile/name")
                .and_then(Value::as_str)
                .unwrap_or("Album")
                .trim()
                .to_string();
            Some(SpotifyHomeItem {
                kind: kind.to_string(),
                id,
                name,
                subtitle,
                artwork_url: first_spotify_source(data.pointer("/coverArt/sources")),
            })
        }
        "artist" => Some(SpotifyHomeItem {
            kind: kind.to_string(),
            id,
            name,
            subtitle: "Artist".to_string(),
            artwork_url: first_spotify_source(data.pointer("/visuals/avatarImage/sources")),
        }),
        _ => None,
    }
}

fn first_spotify_image(val: Option<&Value>) -> String {
    val.and_then(|v| v.pointer("/items/0/sources/0/url"))
        .or_else(|| val.and_then(|v| v.pointer("/0/url")))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn first_spotify_source(val: Option<&Value>) -> String {
    val.and_then(|v| v.pointer("/0/url"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn parse_spotify_track_row(data: &Value) -> Option<SpotifyTrackRow> {
    let title = data.get("name").and_then(Value::as_str)?.trim().to_string();
    if title.is_empty() {
        return None;
    }
    let artists: Vec<String> = data
        .pointer("/artists/items")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|a| {
                    a.pointer("/profile/name")
                        .or_else(|| a.get("name"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(ToString::to_string)
                })
                .collect()
        })
        .unwrap_or_default();
    let album_val = data.get("albumOfTrack").or_else(|| data.get("album"));
    let album = album_val
        .and_then(|a| a.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let artwork_url = album_val
        .map(|a| {
            let src = first_spotify_source(a.pointer("/coverArt/sources"));
            if !src.is_empty() {
                src
            } else {
                first_spotify_image(a.get("images"))
            }
        })
        .unwrap_or_default();
    let dur_ms = data
        .pointer("/trackDuration/totalMilliseconds")
        .or_else(|| data.pointer("/duration/totalMilliseconds"))
        .or_else(|| data.get("duration_ms"))
        .and_then(Value::as_u64)
        .unwrap_or(0);

    Some(SpotifyTrackRow {
        title,
        artist: artists.join(", "),
        album,
        artwork_url,
        duration_secs: dur_ms / 1000,
    })
}

fn song_radio_playlist_id(root: &Value) -> Option<String> {
    let items = root.get("mediaItems")?.as_array()?;
    for it in items {
        let uri = it.get("uri").and_then(Value::as_str).unwrap_or("");
        if let Some(id) = uri.strip_prefix("spotify:playlist:") {
            if !id.is_empty() {
                return Some(id.to_string());
            }
        }
    }
    None
}

fn parse_search_tracks_v2(root: &Value, query: &str) -> Vec<(String, PlayableTrack)> {
    let mut out = Vec::new();
    let Some(items) = root
        .pointer("/data/searchV2/tracksV2/items")
        .and_then(Value::as_array)
    else {
        return out;
    };
    for it in items {
        let Some(data) = it.pointer("/item/data") else {
            continue;
        };
        let uri = data.get("uri").and_then(Value::as_str).unwrap_or("");
        let id = uri
            .strip_prefix("spotify:track:")
            .unwrap_or("")
            .to_string();
        if id.is_empty() {
            continue;
        }
        let Some(row) = parse_spotify_track_row(data) else {
            continue;
        };
        if is_disallowed_music_title(&row.title, query) {
            continue;
        }
        let dur_ms = data
            .pointer("/duration/totalMilliseconds")
            .or_else(|| data.pointer("/trackDuration/totalMilliseconds"))
            .and_then(Value::as_u64)
            .unwrap_or(row.duration_secs.saturating_mul(1000));
        out.push((
            id,
            PlayableTrack {
                title: row.title,
                artist: row.artist,
                album: row.album,
                artwork_url: row.artwork_url,
                video_id: String::new(),
                playback_url: String::new(),
                playback_mime_type: String::new(),
                duration_ms: dur_ms,
                album_browse_id: String::new(),
            },
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_sp_dc_from_cookie_headers_and_table_rows() {
        assert_eq!(clean_sp_dc("sp_dc=AQD123_abc; Path=/"), "AQD123_abc");
        assert_eq!(clean_sp_dc("sp_dc\tAQD123_abc\t.spotify.com"), "AQD123_abc");
        assert_eq!(
            clean_sp_dc("  \"AQD%3D123\u{200B}\"  "),
            "AQD=123"
        );
    }

    #[test]
    fn generates_rfc6238_sha1_totp() {
        // RFC 6238 Appendix B test vector (20-byte ASCII key "12345678901234567890").
        let key = b"12345678901234567890";
        assert_eq!(generate_otp(key, 59), "287082");
        assert_eq!(generate_otp(key, 1_111_111_109), "081804");
    }

    #[test]
    fn parses_secret_dict_newest_first_and_roundtrips_stored() {
        let json = r#"{"59":[123,105],"61":[44,55,47]}"#;
        let list = parse_secret_dict(json);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].version, 61);
        assert_eq!(list[1].version, 59);
        let encoded = encode_stored_secret(&list[0]);
        assert_eq!(decode_stored_secret(&encoded), Some(list[0].clone()));
    }

    #[test]
    fn parses_spotify_search_v2_and_radio_seed_uri() {
        let sample = json!({
            "data": {
                "searchV2": {
                    "tracksV2": {
                        "items": [{
                            "item": {
                                "data": {
                                    "uri": "spotify:track:0VjIjW4GlUZAMYd2vXMi3b",
                                    "name": "Blinding Lights",
                                    "artists": { "items": [{ "profile": { "name": "The Weeknd" } }] },
                                    "albumOfTrack": {
                                        "name": "After Hours",
                                        "coverArt": { "sources": [{ "url": "https://i.scdn.co/image/abc", "width": 300 }] }
                                    },
                                    "duration": { "totalMilliseconds": 200040 }
                                }
                            }
                        }]
                    }
                }
            }
        });
        let tracks = parse_search_tracks_v2(&sample, "blinding lights");
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].0, "0VjIjW4GlUZAMYd2vXMi3b");
        assert_eq!(tracks[0].1.title, "Blinding Lights");
        assert_eq!(tracks[0].1.artist, "The Weeknd");
        assert_eq!(tracks[0].1.album, "After Hours");
        assert_eq!(tracks[0].1.duration_ms, 200040);

        let radio = json!({ "mediaItems": [{ "uri": "spotify:playlist:37i9dQZF1E8abc" }] });
        assert_eq!(song_radio_playlist_id(&radio).as_deref(), Some("37i9dQZF1E8abc"));
    }

    #[test]
    fn parses_spotify_home_sections_for_playlists_albums_and_artists() {
        let sample = json!({
            "data": {
                "home": {
                    "sectionContainer": {
                        "sections": {
                            "items": [
                                {
                                    "data": { "title": { "transformedLabel": "Made For elyxified" } },
                                    "sectionItems": {
                                        "items": [
                                            {
                                                "content": {
                                                    "data": {
                                                        "uri": "spotify:playlist:37i9dQZEVXcDailyMix1",
                                                        "name": "Daily Mix 01",
                                                        "ownerV2": { "data": { "name": "Made for you" } },
                                                        "images": { "items": [{ "sources": [{ "url": "https://i.scdn.co/image/dm1" }] }] }
                                                    }
                                                }
                                            },
                                            {
                                                "content": {
                                                    "data": {
                                                        "uri": "spotify:album:4aawyAB9vmqN3uQ7FjRGTy",
                                                        "name": "Global",
                                                        "artists": { "items": [{ "profile": { "name": "Pitbull" } }] },
                                                        "coverArt": { "sources": [{ "url": "https://i.scdn.co/image/alb1" }] }
                                                    }
                                                }
                                            },
                                            {
                                                "content": {
                                                    "data": {
                                                        "uri": "spotify:artist:1uNFoZAHBGtllmzznpCI3s",
                                                        "profile": { "name": "Justin Bieber" },
                                                        "visuals": { "avatarImage": { "sources": [{ "url": "https://i.scdn.co/image/art1" }] } }
                                                    }
                                                }
                                            }
                                        ]
                                    }
                                }
                            ]
                        }
                    }
                }
            }
        });
        let sections = parse_spotify_home(&sample);
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].title, "Made For elyxified");
        assert_eq!(sections[0].items.len(), 3);
        assert_eq!(sections[0].items[0].kind, "playlist");
        assert_eq!(sections[0].items[1].kind, "album");
        assert_eq!(sections[0].items[1].subtitle, "Pitbull");
        assert_eq!(sections[0].items[2].kind, "artist");
        assert_eq!(sections[0].items[2].name, "Justin Bieber");
    }
}
