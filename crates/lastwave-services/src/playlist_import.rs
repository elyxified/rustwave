use std::collections::HashSet;
use std::sync::LazyLock;
use std::time::Duration;

use anyhow::{Result, bail};
use regex::Regex;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use lastwave_core::{AppDatabase, PlayableTrack};
use lastwave_innertube::{InnerTubeClient, score_track_candidate};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlaylistLinkSource {
    YouTube,
    Spotify,
    AppleMusic,
}

impl PlaylistLinkSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::YouTube => "YouTube",
            Self::Spotify => "Spotify",
            Self::AppleMusic => "Apple Music",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaylistLinkRow {
    pub title: String,
    pub artist: String,
    #[serde(default)]
    pub album: String,
    #[serde(default)]
    pub artwork_url: String,
    #[serde(default)]
    pub duration_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaylistLinkPage {
    pub source: PlaylistLinkSource,
    pub title: String,
    pub rows: Vec<PlaylistLinkRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportedPlaylistReport {
    pub playlist_id: i64,
    pub title: String,
    pub source: PlaylistLinkSource,
    pub total_rows: usize,
    pub matched_count: usize,
}

static SPOTIFY_ID_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"spotify\.com/(?:[a-z]{2,4}(?:-[a-z]{2})?/)?playlist/([A-Za-z0-9]+)").unwrap()
});
static SPOTIFY_URI_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"spotify:playlist:([A-Za-z0-9]+)").unwrap());
static APPLE_ID_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"music\.apple\.com/[a-z]{2}(?:-[a-z]{2})?/playlist/(?:[^/]+/)?(pl\.[A-Za-z0-9]+)").unwrap()
});
static NEXT_DATA_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?is)<script[^>]*\bid=["']__NEXT_DATA__["'][^>]*>(.*?)</script>"#).unwrap()
});
static APPLE_SERVER_DATA_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?is)<script[^>]*\bid\s*=\s*["']?serialized-server-data["']?[^>]*>(.*?)</script>"#)
        .unwrap()
});
static APPLE_SCHEMA_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?is)<script[^>]*\bid\s*=\s*["']?schema:music-playlist["']?[^>]*>(.*?)</script>"#)
        .unwrap()
});
static TITLE_TAG_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?is)<title[^>]*>(.*?)</title>").unwrap());
static LINK_IMPORT_HTTP: LazyLock<Client> = LazyLock::new(|| {
    Client::builder()
        .timeout(Duration::from_secs(20))
        .pool_max_idle_per_host(4)
        .build()
        .unwrap_or_else(|_| Client::new())
});

const DESKTOP_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36";

pub fn detect_playlist_link(raw: &str) -> Option<PlaylistLinkSource> {
    let v = raw.trim().to_lowercase();
    if v.is_empty() {
        return None;
    }
    if v.contains("spotify.com") || v.contains("spotify.link") || v.starts_with("spotify:") {
        return Some(PlaylistLinkSource::Spotify);
    }
    if v.contains("music.apple.com") || v.starts_with("pl.") {
        return Some(PlaylistLinkSource::AppleMusic);
    }
    if v.contains("list=")
        || v.contains("playlist/")
        || v.contains("youtu.be")
        || v.contains("youtube.com")
        || v.contains("music.youtube.com")
    {
        return Some(PlaylistLinkSource::YouTube);
    }
    None
}

pub fn extract_playlist_id(raw: &str, source: PlaylistLinkSource) -> Option<String> {
    let v = raw.trim();
    if v.is_empty() {
        return None;
    }
    match source {
        PlaylistLinkSource::Spotify => SPOTIFY_ID_RE
            .captures(v)
            .or_else(|| SPOTIFY_URI_RE.captures(v))
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().to_string()),
        PlaylistLinkSource::AppleMusic => APPLE_ID_RE
            .captures(v)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().to_string())
            .or_else(|| v.starts_with("pl.").then(|| v.to_string())),
        PlaylistLinkSource::YouTube => {
            if let Some((_, rest)) = v.split_once("list=") {
                let id = rest.split(['&', '#']).next().unwrap_or("").trim();
                return (!id.is_empty()).then(|| id.to_string());
            }
            if let Some((_, rest)) = v.split_once("playlist/") {
                let id = rest.split(['?', '/']).next().unwrap_or("").trim();
                return (!id.is_empty()).then(|| id.to_string());
            }
            Some(v.to_string())
        }
    }
}

fn unescape_html(value: &str) -> String {
    value
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
}

pub fn parse_spotify_embed(html: &str, fallback_title: &str) -> PlaylistLinkPage {
    let mut page = PlaylistLinkPage {
        source: PlaylistLinkSource::Spotify,
        title: fallback_title.to_string(),
        rows: Vec::new(),
    };
    let Some(caps) = NEXT_DATA_RE.captures(html) else {
        return page;
    };
    let payload = unescape_html(caps[1].trim());
    let Ok(root) = serde_json::from_str::<Value>(&payload) else {
        return page;
    };

    let mut queue = std::collections::VecDeque::new();
    queue.push_back(&root);
    let mut seen_uris = HashSet::new();
    let mut resolved_title: Option<String> = None;

    while let Some(cur) = queue.pop_front() {
        match cur {
            Value::Object(map) => {
                if let (Some(uri), Some(name)) = (
                    map.get("uri").and_then(Value::as_str),
                    map.get("title").and_then(Value::as_str),
                ) {
                    let clean_name = name.replace('\u{00a0}', " ").trim().to_string();
                    if uri.starts_with("spotify:playlist:") && resolved_title.is_none() && !clean_name.is_empty() {
                        resolved_title = Some(clean_name);
                    } else if uri.starts_with("spotify:track:") && !clean_name.is_empty() && seen_uris.insert(uri.to_string()) {
                        let artist = map
                            .get("subtitle")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .replace('\u{00a0}', " ")
                            .trim()
                            .to_string();
                        page.rows.push(PlaylistLinkRow {
                            title: clean_name,
                            artist,
                            album: String::new(),
                            artwork_url: String::new(),
                            duration_secs: 0,
                        });
                    }
                }
                for v in map.values() {
                    queue.push_back(v);
                }
            }
            Value::Array(arr) => {
                for v in arr {
                    queue.push_back(v);
                }
            }
            _ => {}
        }
    }

    if let Some(t) = resolved_title {
        page.title = t;
    }
    page
}

pub fn parse_apple_page(html: &str) -> PlaylistLinkPage {
    let mut title = "Apple Music Playlist".to_string();
    if let Some(caps) = TITLE_TAG_RE.captures(html) {
        let cleaned = unescape_html(caps[1].trim())
            .replace(['\u{200E}', '\u{200F}', '\u{FEFF}'], "")
            .trim()
            .to_string();
        if !cleaned.is_empty() {
            title = cleaned
                .trim_end_matches(" - Apple Music")
                .trim_end_matches(" — Apple Music")
                .trim()
                .to_string();
        }
    }

    let mut rows = Vec::new();
    let mut seen = HashSet::new();

    if let Some(caps) = APPLE_SERVER_DATA_RE.captures(html) {
        if let Ok(root) = serde_json::from_str::<Value>(caps[1].trim()) {
            let mut stack = vec![&root];
            while let Some(cur) = stack.pop() {
                match cur {
                    Value::Object(map) => {
                        if let (Some(t), Some(a)) = (
                            map.get("title").and_then(Value::as_str),
                            map.get("artistName").and_then(Value::as_str),
                        ) {
                            let tt = t.trim().to_string();
                            let aa = a.trim().to_string();
                            if !tt.is_empty() && seen.insert(format!("{}|{}", tt.to_lowercase(), aa.to_lowercase())) {
                                rows.push(PlaylistLinkRow {
                                    title: tt,
                                    artist: aa,
                                    album: String::new(),
                                    artwork_url: String::new(),
                                    duration_secs: 0,
                                });
                            }
                        }
                        for v in map.values() {
                            stack.push(v);
                        }
                    }
                    Value::Array(arr) => {
                        for v in arr {
                            stack.push(v);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    if rows.is_empty() {
        if let Some(caps) = APPLE_SCHEMA_RE.captures(html) {
            if let Ok(root) = serde_json::from_str::<Value>(caps[1].trim()) {
                if let Some(arr) = root.get("track").and_then(Value::as_array) {
                    for item in arr {
                        if let Some(t) = item.get("name").and_then(Value::as_str) {
                            let tt = t.trim().to_string();
                            if !tt.is_empty() && seen.insert(tt.to_lowercase()) {
                                rows.push(PlaylistLinkRow {
                                    title: tt,
                                    artist: String::new(),
                                    album: String::new(),
                                    artwork_url: String::new(),
                                    duration_secs: 0,
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    PlaylistLinkPage {
        source: PlaylistLinkSource::AppleMusic,
        title,
        rows,
    }
}

pub async fn fetch_spotify_playlist(url_or_id: &str) -> Result<PlaylistLinkPage> {
    if url_or_id.trim().to_uppercase().starts_with("RD") {
        bail!("Mixes and radio cannot be imported. Paste a playlist link instead.");
    }
    let http = &*LINK_IMPORT_HTTP;

    let mut id = extract_playlist_id(url_or_id, PlaylistLinkSource::Spotify);
    if id.is_none() && url_or_id.to_lowercase().contains("spotify.link") {
        let target = if url_or_id.to_lowercase().starts_with("http") {
            url_or_id.trim().to_string()
        } else {
            format!("https://{}", url_or_id.trim())
        };
        if let Ok(resp) = http.get(&target).header("User-Agent", DESKTOP_UA).send().await {
            id = extract_playlist_id(resp.url().as_str(), PlaylistLinkSource::Spotify);
        }
    }

    let Some(playlist_id) = id.filter(|s| !s.is_empty()) else {
        bail!("That does not look like a public Spotify playlist link.");
    };

    let embed_url = format!("https://open.spotify.com/embed/playlist/{playlist_id}");
    let resp = http
        .get(&embed_url)
        .header("User-Agent", DESKTOP_UA)
        .header("Accept", "text/html")
        .send()
        .await?;
    if !resp.status().is_success() {
        bail!("Spotify playlist returned HTTP {}", resp.status().as_u16());
    }
    let html = resp.text().await?;
    let page = parse_spotify_embed(&html, "Spotify Playlist");
    if page.rows.is_empty() {
        bail!("No tracks found in that Spotify playlist. Ensure it is public.");
    }
    Ok(page)
}

pub async fn fetch_apple_playlist(url_or_id: &str) -> Result<PlaylistLinkPage> {
    let input = url_or_id.trim();
    let target = if input.to_lowercase().starts_with("http") {
        input.to_string()
    } else if let Some(id) = extract_playlist_id(input, PlaylistLinkSource::AppleMusic) {
        format!("https://music.apple.com/us/playlist/{id}")
    } else {
        bail!("That does not look like a public Apple Music playlist link.");
    };

    let http = &*LINK_IMPORT_HTTP;
    let html = http
        .get(&target)
        .header("User-Agent", DESKTOP_UA)
        .header("Accept-Language", "en-US,en;q=0.9")
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;

    let page = parse_apple_page(&html);
    if page.rows.is_empty() {
        bail!("No tracks found in that Apple Music playlist.");
    }
    Ok(page)
}

pub async fn import_playlist_from_link(
    innertube: &InnerTubeClient,
    db: &AppDatabase,
    raw_link: &str,
) -> Result<ImportedPlaylistReport> {
    let Some(source) = detect_playlist_link(raw_link) else {
        bail!("Unrecognized playlist link. Paste a Spotify, Apple Music, or YouTube playlist URL.");
    };

    if source == PlaylistLinkSource::YouTube {
        let Some(id) = extract_playlist_id(raw_link, source) else {
            bail!("Could not extract YouTube playlist ID.");
        };
        if id.starts_with("RD") {
            bail!("Mixes and radio cannot be imported. Paste a playlist link instead.");
        }
        let yt_pl = innertube.browse_playlist(&id).await?;
        if yt_pl.tracks.is_empty() {
            bail!("No playable tracks found in that YouTube playlist.");
        }
        let title = if yt_pl.title.is_empty() {
            "YouTube Playlist".to_string()
        } else {
            yt_pl.title.clone()
        };
        let pid = db.create_playlist(&title, "Imported from YouTube", "imported", &yt_pl.tracks)?;
        return Ok(ImportedPlaylistReport {
            playlist_id: pid,
            title,
            source,
            total_rows: yt_pl.tracks.len(),
            matched_count: yt_pl.tracks.len(),
        });
    }

    let page = match source {
        PlaylistLinkSource::Spotify => fetch_spotify_playlist(raw_link).await?,
        PlaylistLinkSource::AppleMusic => fetch_apple_playlist(raw_link).await?,
        PlaylistLinkSource::YouTube => unreachable!(),
    };

    import_playlist_page(innertube, db, page).await
}

/// Matches a [`PlaylistLinkPage`] against YouTube Music and stores the playlist in `db`.
pub async fn import_playlist_page(
    innertube: &InnerTubeClient,
    db: &AppDatabase,
    page: PlaylistLinkPage,
) -> Result<ImportedPlaylistReport> {
    const MATCH_CACHE_TTL_MS: i64 = 30 * 24 * 3600 * 1000;
    let source = page.source;
    let total_rows = page.rows.len();
    let pairs: Vec<(String, String)> = page
        .rows
        .iter()
        .map(|r| (r.title.clone(), r.artist.clone()))
        .collect();
    let cached_map = db.lookup_match_cache_batch(&pairs, MATCH_CACHE_TTL_MS);

    let mut slots: Vec<Option<PlayableTrack>> = vec![None; total_rows];
    let mut uncached: Vec<(usize, PlaylistLinkRow)> = Vec::new();
    for (idx, row) in page.rows.into_iter().enumerate() {
        let key = AppDatabase::match_cache_key(&row.title, &row.artist);
        if let Some(mut hit) = cached_map.get(&key).cloned() {
            if !row.title.is_empty() {
                hit.title = row.title;
            }
            if !row.artist.is_empty() {
                hit.artist = row.artist;
            }
            if hit.album.is_empty() && !row.album.is_empty() {
                hit.album = row.album;
            }
            if hit.artwork_url.is_empty() && !row.artwork_url.is_empty() {
                hit.artwork_url = row.artwork_url;
            }
            if hit.duration_ms == 0 && row.duration_secs > 0 {
                hit.duration_ms = row.duration_secs * 1000;
            }
            slots[idx] = Some(hit);
        } else {
            uncached.push((idx, row));
        }
    }

    let mut new_cache_rows: Vec<(String, String, PlayableTrack)> = Vec::new();

    // Continuous sliding-window concurrency (4 active tasks max; slow tracks never stall siblings).
    const MAX_IN_FLIGHT: usize = 4;
    let mut set = tokio::task::JoinSet::new();
    let mut iter = uncached.into_iter();

    let spawn_match = |set: &mut tokio::task::JoinSet<_>, slot_idx: usize, row: PlaylistLinkRow| {
        let yt = innertube.clone();
        set.spawn(async move {
            let query = if row.artist.is_empty() {
                row.title.clone()
            } else {
                format!("{} {}", row.artist, row.title)
            };
            let songs = yt.search_songs(&query).await.ok()?;
            let expected_ms = row.duration_secs.saturating_mul(1000);
            let (score, best) = songs
                .into_iter()
                .map(|cand| (score_track_candidate(&row.title, &row.artist, expected_ms, &cand), cand))
                .max_by_key(|(s, _)| *s)?;
            if score < 15 {
                return None;
            }
            let mut track = best;
            let cache_title = row.title.clone();
            let cache_artist = row.artist.clone();
            if !row.title.is_empty() {
                track.title = row.title;
            }
            if !row.artist.is_empty() {
                track.artist = row.artist;
            }
            if track.album.is_empty() && !row.album.is_empty() {
                track.album = row.album;
            }
            if track.artwork_url.is_empty() && !row.artwork_url.is_empty() {
                track.artwork_url = row.artwork_url;
            }
            Some((slot_idx, cache_title, cache_artist, track))
        });
    };

    for _ in 0..MAX_IN_FLIGHT {
        if let Some((slot_idx, row)) = iter.next() {
            spawn_match(&mut set, slot_idx, row);
        }
    }

    while let Some(res) = set.join_next().await {
        if let Some((slot_idx, row)) = iter.next() {
            spawn_match(&mut set, slot_idx, row);
        }
        if let Ok(Some((slot_idx, raw_t, raw_a, track))) = res {
            new_cache_rows.push((raw_t, raw_a, track.clone()));
            slots[slot_idx] = Some(track);
        }
    }

    db.save_match_cache_batch(&new_cache_rows);
    let matched_tracks: Vec<PlayableTrack> = slots.into_iter().flatten().collect();

    if matched_tracks.is_empty() {
        bail!("Could not match any tracks from {} playlist on YouTube Music.", source.label());
    }

    let subtitle = format!(
        "Imported from {} ({}/{})",
        source.label(),
        matched_tracks.len(),
        total_rows
    );
    let pid = db.create_playlist(&page.title, &subtitle, "imported", &matched_tracks)?;
    Ok(ImportedPlaylistReport {
        playlist_id: pid,
        title: page.title,
        source,
        total_rows,
        matched_count: matched_tracks.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_and_extracts_spotify_links() {
        let url = "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M?si=abc";
        assert_eq!(detect_playlist_link(url), Some(PlaylistLinkSource::Spotify));
        assert_eq!(
            extract_playlist_id(url, PlaylistLinkSource::Spotify).as_deref(),
            Some("37i9dQZF1DXcBWIGoYBM5M")
        );
    }

    #[test]
    fn parses_spotify_embed_next_data() {
        let html = r#"
        <html><body>
        <script id="__NEXT_DATA__" type="application/json">
        {"props":{"pageProps":{"state":{"data":{"entity":{
            "uri":"spotify:playlist:123",
            "title":"Night Drive",
            "trackList":[
                {"uri":"spotify:track:aaa","title":"Midnight City","subtitle":"M83"},
                {"uri":"spotify:track:bbb","title":"Nightcall","subtitle":"Kavinsky"}
            ]
        }}}}}}
        </script></body></html>"#;
        let page = parse_spotify_embed(html, "Fallback");
        assert_eq!(page.title, "Night Drive");
        assert_eq!(page.rows.len(), 2);
        assert_eq!(page.rows[0].title, "Midnight City");
        assert_eq!(page.rows[0].artist, "M83");
    }
}
