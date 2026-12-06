use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use reqwest::Client;
use serde_json::Value;
use thiserror::Error;
use url::Url;

use lastwave_core::database::StreamCacheEntry;
use lastwave_core::{
    AppDatabase, AudioQualityTier, PlayableTrack, ResolvedStream, ResolvedStreamCache,
    clean_song_title, primary_artist_name,
};

use crate::matcher::{is_disallowed_music_title, score_track_candidate};

use crate::clients::{
    ALBUM_SEARCH_FILTER, ARTIST_SEARCH_FILTER, HOME_BROWSE_ID, MUSIC_API, PLAYER_CLIENTS,
    PLAYLIST_SEARCH_FILTER, PlayerClient, SONGS_SEARCH_FILTER, WEB_REMIX_CLIENT, YOUTUBE_API,
};
use crate::models::{
    SearchResults, YouTubeAlbumResult, YouTubeEntityKind, YouTubeMusicEntity,
    YouTubePlaylistResult, YtArtistPage, YtHomeShelf,
};

#[derive(Debug, Error)]
pub enum InnerTubeError {
    #[error("HTTP request failed: {0}")]
    Http(#[from] reqwest::Error),
    #[error("InnerTube HTTP {0}")]
    Status(u16),
    #[error("Stream unplayable: {0}")]
    Unplayable(String),
    #[error("No playable audio stream found")]
    NoStream,
}

#[derive(Clone)]
pub struct InnerTubeClient {
    http: Client,
    stream_cache: Arc<Mutex<ResolvedStreamCache>>,
    visitor_data: Arc<Mutex<Option<String>>>,
}

impl Default for InnerTubeClient {
    fn default() -> Self {
        Self::new()
    }
}

impl InnerTubeClient {
    pub fn new() -> Self {
        Self {
            http: lastwave_core::shared_http_client().clone(),
            stream_cache: Arc::new(Mutex::new(ResolvedStreamCache::new(32))),
            visitor_data: Arc::new(Mutex::new(None)),
        }
    }

    async fn post_json(
        &self,
        base: &str,
        endpoint: &str,
        client: &PlayerClient,
        mut body: Value,
    ) -> Result<Value, InnerTubeError> {
        let url = format!("{base}/{endpoint}?key={}&prettyPrint=false", client.api_key);
        for attempt in 0..2 {
            let mut req = self.http.post(&url).json(&body);
            for (k, v) in client.stream_headers() {
                req = req.header(k, v);
            }
            req = req.header("Content-Type", "application/json");
            let resp = req.send().await?;
            let status = resp.status().as_u16();
            if status >= 400 {
                // Clear stale visitorData and retry once without it on first failure.
                if attempt == 0 && (status == 400 || status == 403 || status >= 500) {
                    *self.visitor_data.lock() = None;
                    if let Some(obj) = body
                        .pointer_mut("/context/client")
                        .and_then(Value::as_object_mut)
                    {
                        obj.remove("visitorData");
                    }
                    continue;
                }
                return Err(InnerTubeError::Status(status));
            }
            let json: Value = resp.json().await?;
            if let Some(vd) = json
                .pointer("/responseContext/visitorData")
                .and_then(Value::as_str)
            {
                *self.visitor_data.lock() = Some(vd.to_string());
            }
            return Ok(json);
        }
        Err(InnerTubeError::NoStream)
    }

    pub async fn fetch_home(&self) -> Result<Vec<YtHomeShelf>, InnerTubeError> {
        let vd = self.visitor_data.lock().clone();
        let body = serde_json::json!({
            "context": WEB_REMIX_CLIENT.context_json(vd.as_deref()),
            "browseId": HOME_BROWSE_ID,
        });
        let json = self
            .post_json(MUSIC_API, "browse", &WEB_REMIX_CLIENT, body)
            .await?;
        Ok(parse_home_shelves(&json))
    }

    pub async fn search(
        &self,
        query: &str,
        filter: Option<&str>,
    ) -> Result<SearchResults, InnerTubeError> {
        let vd = self.visitor_data.lock().clone();
        let mut body = serde_json::json!({
            "context": WEB_REMIX_CLIENT.context_json(vd.as_deref()),
            "query": query,
        });
        if let Some(f) = filter {
            body["params"] = Value::String(f.to_string());
        }
        let json = self
            .post_json(MUSIC_API, "search", &WEB_REMIX_CLIENT, body)
            .await?;
        let mut res = parse_search_results(&json);
        res.songs
            .retain(|t| !is_disallowed_music_title(&t.title, query));
        Ok(res)
    }

    /// Clean multi-tab YouTube Music search (`Songs`, `Artists`, `Albums`, `Playlists`)
    /// matching LastWave Desktop instead of unfiltered YouTube mixed spam.
    pub async fn search_all_filtered(&self, query: &str) -> Result<SearchResults, InnerTubeError> {
        let (songs_res, artists_res, albums_res, playlists_res) = tokio::join!(
            self.search_songs(query),
            self.search_artists(query),
            self.search_albums(query),
            self.search_playlists(query),
        );
        let songs = songs_res?;
        let mut entities = Vec::new();
        if let Ok(a) = artists_res {
            entities.extend(a.into_iter().take(6));
        }
        if let Ok(al) = albums_res {
            entities.extend(al.into_iter().take(8));
        }
        if let Ok(pl) = playlists_res {
            entities.extend(pl.into_iter().take(6));
        }
        Ok(SearchResults { songs, entities })
    }

    pub async fn search_songs(&self, query: &str) -> Result<Vec<PlayableTrack>, InnerTubeError> {
        Ok(self.search(query, Some(SONGS_SEARCH_FILTER)).await?.songs)
    }

    /// Finds the highest-scoring official YouTube Music audio track for metadata-only
    /// tracks (e.g. Spotify search results, Spotify radio, or imported playlists).
    pub async fn find_best_match(
        &self,
        title: &str,
        artist: &str,
        expected_duration_ms: u64,
    ) -> Option<PlayableTrack> {
        let clean_t = clean_song_title(title);
        let primary_a = primary_artist_name(artist);
        let q1 = format!("{} {}", clean_t.trim(), primary_a.trim())
            .trim()
            .to_string();
        let q2 = format!("{} {}", title.trim(), artist.trim())
            .trim()
            .to_string();

        let mut best: Option<(i32, PlayableTrack)> = None;
        for q in [q1, q2] {
            if q.is_empty() {
                continue;
            }
            if let Ok(candidates) = self.search_songs(&q).await {
                for cand in candidates.into_iter().take(12) {
                    let s = score_track_candidate(title, artist, expected_duration_ms, &cand);
                    if best.as_ref().map(|(bs, _)| s > *bs).unwrap_or(true) {
                        best = Some((s, cand));
                    }
                }
                if let Some((score, _)) = &best {
                    if *score >= 80 {
                        break;
                    }
                }
            }
        }
        best.map(|(_, t)| t)
    }

    pub async fn search_albums(
        &self,
        query: &str,
    ) -> Result<Vec<YouTubeMusicEntity>, InnerTubeError> {
        Ok(self
            .search(query, Some(ALBUM_SEARCH_FILTER))
            .await?
            .entities)
    }

    pub async fn search_artists(
        &self,
        query: &str,
    ) -> Result<Vec<YouTubeMusicEntity>, InnerTubeError> {
        Ok(self
            .search(query, Some(ARTIST_SEARCH_FILTER))
            .await?
            .entities)
    }

    pub async fn search_playlists(
        &self,
        query: &str,
    ) -> Result<Vec<YouTubeMusicEntity>, InnerTubeError> {
        Ok(self
            .search(query, Some(PLAYLIST_SEARCH_FILTER))
            .await?
            .entities)
    }

    pub async fn browse_album(&self, browse_id: &str) -> Result<YouTubeAlbumResult, InnerTubeError> {
        let vd = self.visitor_data.lock().clone();
        let body = serde_json::json!({
            "context": WEB_REMIX_CLIENT.context_json(vd.as_deref()),
            "browseId": browse_id,
        });
        let json = self
            .post_json(MUSIC_API, "browse", &WEB_REMIX_CLIENT, body)
            .await?;
        Ok(parse_album_browse(browse_id, &json))
    }

    async fn browse_raw(&self, browse_id: &str, params: Option<&str>) -> Result<Value, InnerTubeError> {
        let vd = self.visitor_data.lock().clone();
        let mut body = serde_json::json!({
            "context": WEB_REMIX_CLIENT.context_json(vd.as_deref()),
            "browseId": browse_id,
        });
        if let Some(p) = params {
            if !p.is_empty() {
                body["params"] = Value::String(p.to_string());
            }
        }
        self.post_json(MUSIC_API, "browse", &WEB_REMIX_CLIENT, body)
            .await
    }

    async fn browse_continuation(&self, token: &str) -> Result<Value, InnerTubeError> {
        let vd = self.visitor_data.lock().clone();
        let body = serde_json::json!({
            "context": WEB_REMIX_CLIENT.context_json(vd.as_deref()),
            "continuation": token,
        });
        self.post_json(MUSIC_API, "browse", &WEB_REMIX_CLIENT, body)
            .await
    }

    pub async fn browse_artist(&self, browse_id: &str) -> Result<YtArtistPage, InnerTubeError> {
        let overview_json = self.browse_raw(browse_id, None).await?;
        let (mut page, follow_ups) = parse_artist_overview(browse_id, &overview_json);

        let songs_fut = async {
            let Some((bid, params)) = follow_ups.songs_more else {
                return None;
            };
            let json = self
                .browse_raw(&bid, (!params.is_empty()).then_some(params.as_str()))
                .await
                .ok()?;
            let (mut tracks, mut plays, mut next) = extract_playlist_or_shelf_tracks(&json);
            if let Some(ctoken) = next.take() {
                if let Ok(cont_json) = self.browse_continuation(&ctoken).await {
                    let (more_t, more_p, _) = extract_playlist_or_shelf_tracks(&cont_json);
                    tracks.extend(more_t);
                    plays.extend(more_p);
                }
            }
            Some((tracks, plays))
        };

        let albums_fut = async {
            let Some((bid, params)) = follow_ups.albums_more else {
                return None;
            };
            let json = self
                .browse_raw(&bid, (!params.is_empty()).then_some(params.as_str()))
                .await
                .ok()?;
            let (mut ents, mut next) = extract_browse_entities(&json);
            for _ in 0..2 {
                let Some(ctoken) = next.take() else {
                    break;
                };
                let Ok(cont_json) = self.browse_continuation(&ctoken).await else {
                    break;
                };
                let (more_e, n2) = extract_browse_entities(&cont_json);
                ents.extend(more_e);
                next = n2;
            }
            Some(ents)
        };

        let singles_fut = async {
            let Some((bid, params)) = follow_ups.singles_more else {
                return None;
            };
            let json = self
                .browse_raw(&bid, (!params.is_empty()).then_some(params.as_str()))
                .await
                .ok()?;
            let (mut ents, mut next) = extract_browse_entities(&json);
            for _ in 0..2 {
                let Some(ctoken) = next.take() else {
                    break;
                };
                let Ok(cont_json) = self.browse_continuation(&ctoken).await else {
                    break;
                };
                let (more_e, n2) = extract_browse_entities(&cont_json);
                ents.extend(more_e);
                next = n2;
            }
            Some(ents)
        };

        let (songs_res, albums_res, singles_res) = tokio::join!(songs_fut, albums_fut, singles_fut);

        if let Some((full_songs, full_plays)) = songs_res {
            if !full_songs.is_empty() {
                // Preserve overview play counts if missing on playlist entries.
                let overview_plays: HashMap<String, String> = page
                    .songs
                    .iter()
                    .zip(page.song_play_counts.iter())
                    .map(|(t, p)| (t.video_id.clone(), p.clone()))
                    .collect();
                let merged_plays = full_songs
                    .iter()
                    .enumerate()
                    .map(|(idx, t)| {
                        let p = full_plays.get(idx).cloned().unwrap_or_default();
                        if !p.is_empty() {
                            p
                        } else {
                            overview_plays.get(&t.video_id).cloned().unwrap_or_default()
                        }
                    })
                    .collect();
                page.songs = full_songs;
                page.song_play_counts = merged_plays;
            }
        }

        if let Some(full_albums) = albums_res {
            if !full_albums.is_empty() {
                page.albums = dedup_entities(full_albums);
            }
        } else {
            page.albums = dedup_entities(page.albums);
        }

        if let Some(full_singles) = singles_res {
            if !full_singles.is_empty() {
                page.singles = dedup_entities(full_singles);
            }
        } else {
            page.singles = dedup_entities(page.singles);
        }

        for t in &mut page.songs {
            if t.artist.is_empty() {
                t.artist = page.name.clone();
            }
        }
        for v in &mut page.videos {
            if v.artist.is_empty() {
                v.artist = page.name.clone();
            }
        }

        Ok(page)
    }

    pub async fn browse_playlist(
        &self,
        playlist_id: &str,
    ) -> Result<YouTubePlaylistResult, InnerTubeError> {
        let browse_id = if playlist_id.starts_with("VL") {
            playlist_id.to_string()
        } else {
            format!("VL{playlist_id}")
        };
        let vd = self.visitor_data.lock().clone();
        let body = serde_json::json!({
            "context": WEB_REMIX_CLIENT.context_json(vd.as_deref()),
            "browseId": browse_id,
        });
        let json = self
            .post_json(MUSIC_API, "browse", &WEB_REMIX_CLIENT, body)
            .await?;
        Ok(parse_playlist_browse(playlist_id, &json))
    }

    pub async fn next_up_radio(&self, video_id: &str) -> Result<Vec<PlayableTrack>, InnerTubeError> {
        let vd = self.visitor_data.lock().clone();
        let body = serde_json::json!({
            "context": WEB_REMIX_CLIENT.context_json(vd.as_deref()),
            "videoId": video_id,
            "playlistId": format!("RDAMVM{video_id}"),
            "params": "wAEB",
            "isAudioOnly": true,
        });
        let json = self
            .post_json(MUSIC_API, "next", &WEB_REMIX_CLIENT, body)
            .await?;
        Ok(parse_next_tracks(&json)
            .into_iter()
            .filter(|t| t.video_id != video_id && !is_disallowed_music_title(&t.title, ""))
            .collect())
    }

    pub fn invalidate_stream(&self, video_id: &str, db: Option<&AppDatabase>) {
        self.stream_cache
            .lock()
            .invalidate_prefix(&format!("yt:{video_id}:"));
        if let Some(db) = db {
            db.delete_stream_entries(video_id);
        }
    }

    pub async fn resolve_stream(
        &self,
        video_id: &str,
        quality: AudioQualityTier,
        db: Option<&AppDatabase>,
    ) -> Result<ResolvedStream, InnerTubeError> {
        let cache_key = format!("yt:{}:{}", video_id, quality.code());
        if let Some(hit) = self.stream_cache.lock().get(&cache_key) {
            return Ok(hit);
        }
        let quality_scope = format!("anonymous:{}", quality.code());
        if let Some(db) = db {
            for entry in db.load_stream_entries(video_id) {
                // Prevent DataSaver/High/Lossless cache entries from cross-contaminating across tiers.
                if entry.auth_scope != quality_scope
                    && !(entry.auth_scope == "anonymous" && quality != AudioQualityTier::DataSaver)
                {
                    continue;
                }
                let headers: HashMap<String, String> =
                    serde_json::from_str(&entry.headers_json).unwrap_or_default();
                let candidate = ResolvedStream {
                    url: entry.url,
                    mime_type: entry.mime,
                    bitrate_kbps: entry.bitrate_kbps.max(0) as u32,
                    audio_codec: entry.codec,
                    cache_key: cache_key.clone(),
                    request_headers: headers,
                    is_lossless: false,
                    bit_depth: 16,
                    sampling_rate_khz: 48.0,
                    artwork_url: String::new(),
                    album_title: String::new(),
                    expires_at_ms: Some(entry.expires_at_ms),
                    watchtime_url: entry.watchtime_url,
                };
                if !candidate.is_expired()
                    && !candidate.url.is_empty()
                    && candidate.audio_codec != "OPUS"
                {
                    self.stream_cache.lock().put(&cache_key, candidate.clone());
                    return Ok(candidate);
                }
            }
        }

        let mut last_err = InnerTubeError::NoStream;
        for client in PLAYER_CLIENTS {
            let api_base = if client.name.contains("MUSIC") {
                MUSIC_API
            } else {
                YOUTUBE_API
            };
            let vd = self.visitor_data.lock().clone();
            let body = serde_json::json!({
                "context": client.context_json(vd.as_deref()),
                "videoId": video_id,
                "contentCheckOk": true,
                "racyCheckOk": true,
            });
            let Ok(json) = self.post_json(api_base, "player", client, body).await else {
                continue;
            };
            let status = json
                .pointer("/playabilityStatus/status")
                .and_then(Value::as_str)
                .unwrap_or("");
            if status == "ERROR" || status == "UNPLAYABLE" {
                let reason = json
                    .pointer("/playabilityStatus/reason")
                    .and_then(Value::as_str)
                    .unwrap_or("Unplayable")
                    .to_string();
                last_err = InnerTubeError::Unplayable(reason);
                continue;
            }
            if let Some((itag, stream)) = extract_best_audio_stream(&json, client, quality, &cache_key) {
                if let Some(db) = db {
                    let now_ms = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_millis() as i64)
                        .unwrap_or(0);
                    db.save_stream_entry(&StreamCacheEntry {
                        video_id: video_id.to_string(),
                        client_profile: client.key(),
                        itag,
                        url: stream.url.clone(),
                        headers_json: serde_json::to_string(&stream.request_headers)
                            .unwrap_or_else(|_| "{}".into()),
                        mime: stream.mime_type.clone(),
                        bitrate_kbps: stream.bitrate_kbps as i64,
                        codec: stream.audio_codec.clone(),
                        expires_at_ms: stream.expires_at_ms.unwrap_or(0),
                        cached_at_ms: now_ms,
                        auth_scope: quality_scope.clone(),
                        watchtime_url: stream.watchtime_url.clone(),
                    });
                }
                self.stream_cache.lock().put(&cache_key, stream.clone());
                return Ok(stream);
            }
        }
        Err(last_err)
    }
}

fn extract_best_audio_stream(
    json: &Value,
    client: &PlayerClient,
    quality: AudioQualityTier,
    cache_key: &str,
) -> Option<(i64, ResolvedStream)> {
    let adaptive = json
        .pointer("/streamingData/adaptiveFormats")
        .and_then(Value::as_array);
    let legacy = json
        .pointer("/streamingData/formats")
        .and_then(Value::as_array);

    let mut candidates: Vec<(i64, String, String, u32, String)> = Vec::new();
    for arr in [adaptive, legacy].into_iter().flatten() {
        for fmt in arr {
            let Some(url) = fmt.get("url").and_then(Value::as_str) else {
                continue;
            };
            let mime = fmt.get("mimeType").and_then(Value::as_str).unwrap_or("");
            if !mime.starts_with("audio/") {
                continue;
            }
            let itag = fmt.get("itag").and_then(Value::as_i64).unwrap_or(-1);
            let bitrate = fmt
                .get("averageBitrate")
                .or_else(|| fmt.get("bitrate"))
                .and_then(Value::as_u64)
                .unwrap_or(128_000) as u32
                / 1000;
            let codec = if mime.contains("opus") {
                "OPUS"
            } else if mime.contains("mp4a") {
                "AAC"
            } else {
                "AUDIO"
            };
            // Symphonia decodes AAC/MP4/MP3/FLAC natively, not WebM/Opus; exclude OPUS
            // unconditionally so DataSaver never selects an unplayable codec.
            if codec == "OPUS" {
                continue;
            }
            candidates.push((
                itag,
                url.to_string(),
                mime.to_string(),
                bitrate,
                codec.to_string(),
            ));
        }
    }
    if candidates.is_empty() {
        return None;
    }

    if quality == AudioQualityTier::DataSaver {
        candidates.sort_by_key(|c| c.3);
    } else {
        // Prefer AAC/MP4 over fallback codecs, and higher bitrate within the same codec.
        candidates.sort_by(|a, b| {
            let aac_a = i32::from(a.4 == "AAC");
            let aac_b = i32::from(b.4 == "AAC");
            aac_b.cmp(&aac_a).then_with(|| b.3.cmp(&a.3))
        });
    }

    let (itag, url, mime_type, bitrate_kbps, audio_codec) = candidates.into_iter().next()?;
    let expires_at_ms = parse_expire_param(&url);
    let watchtime_url = json
        .pointer("/playbackTracking/videostatsWatchtimeUrl/baseUrl")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    Some((
        itag,
        ResolvedStream {
            url,
            mime_type,
            bitrate_kbps,
            audio_codec,
            cache_key: cache_key.to_string(),
            request_headers: client.stream_headers(),
            is_lossless: false,
            bit_depth: 16,
            sampling_rate_khz: 48.0,
            artwork_url: String::new(),
            album_title: String::new(),
            expires_at_ms,
            watchtime_url,
        },
    ))
}

fn parse_expire_param(raw_url: &str) -> Option<i64> {
    let parsed = Url::parse(raw_url).ok()?;
    for (k, v) in parsed.query_pairs() {
        if k == "expire" {
            if let Ok(sec) = v.parse::<i64>() {
                return Some(sec * 1000);
            }
        }
    }
    None
}

// -- JSON traversal helpers ---------------------------------------------------

fn collect_runs_text(val: Option<&Value>) -> String {
    let Some(v) = val else {
        return String::new();
    };
    if let Some(simple) = v.get("simpleText").and_then(Value::as_str) {
        return simple.to_string();
    }
    if let Some(runs) = v.get("runs").and_then(Value::as_array) {
        return runs
            .iter()
            .filter_map(|r| r.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("");
    }
    String::new()
}

fn pick_best_thumbnail(val: Option<&Value>) -> String {
    let Some(thumbs) = val
        .and_then(|v| v.get("thumbnails").or_else(|| v.pointer("/thumbnail/thumbnails")))
        .and_then(Value::as_array)
    else {
        return String::new();
    };
    thumbs
        .last()
        .and_then(|t| t.get("url").and_then(Value::as_str))
        .unwrap_or("")
        .to_string()
}

fn parse_duration_text_ms(text: &str) -> u64 {
    let parts: Vec<u64> = text
        .trim()
        .split(':')
        .filter_map(|p| p.trim().parse::<u64>().ok())
        .collect();
    let secs = match parts.as_slice() {
        [m, s] => m * 60 + s,
        [h, m, s] => h * 3600 + m * 60 + s,
        _ => 0,
    };
    secs * 1000
}

fn parse_responsive_track(item: &Value) -> Option<PlayableTrack> {
    parse_responsive_track_with_plays(item).map(|(track, _)| track)
}

fn parse_responsive_track_with_plays(item: &Value) -> Option<(PlayableTrack, String)> {
    let r = item.get("musicResponsiveListItemRenderer").unwrap_or(item);
    let video_id = r
        .pointer("/playlistItemData/videoId")
        .or_else(|| r.pointer("/overlay/musicItemThumbnailOverlayRenderer/content/musicPlayButtonRenderer/playNavigationEndpoint/watchEndpoint/videoId"))
        .or_else(|| r.pointer("/navigationEndpoint/watchEndpoint/videoId"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if video_id.is_empty() {
        return None;
    }

    let cols = r.get("flexColumns").and_then(Value::as_array)?;
    let title = cols
        .first()
        .map(|c| collect_runs_text(c.pointer("/musicResponsiveListItemFlexColumnRenderer/text")))
        .unwrap_or_default();
    if title.is_empty() {
        return None;
    }

    let mut artist = String::new();
    let mut album = String::new();
    let mut duration_ms = 0u64;
    let mut album_browse_id = String::new();
    let mut play_count = String::new();

    for col in cols.iter().skip(1) {
        if let Some(sub_runs) = col
            .pointer("/musicResponsiveListItemFlexColumnRenderer/text/runs")
            .and_then(Value::as_array)
        {
            for run in sub_runs {
                let txt = run.get("text").and_then(Value::as_str).unwrap_or("").trim();
                if txt.is_empty() || txt == "•" || txt == "·" {
                    continue;
                }
                if let Some(bid) = run
                    .pointer("/navigationEndpoint/browseEndpoint/browseId")
                    .and_then(Value::as_str)
                {
                    if bid.starts_with("UC") || bid.starts_with("FE") {
                        if !artist.is_empty() {
                            artist.push_str(", ");
                        }
                        artist.push_str(txt);
                    } else if bid.starts_with("MPRE") && album_browse_id.is_empty() {
                        album = txt.to_string();
                        album_browse_id = bid.to_string();
                    }
                } else if txt.contains(':') && txt.chars().all(|c| c.is_ascii_digit() || c == ':') {
                    duration_ms = parse_duration_text_ms(txt);
                } else if txt.ends_with("plays") || txt.ends_with("play") {
                    if play_count.is_empty() {
                        play_count = txt.to_string();
                    }
                } else if artist.is_empty()
                    && !matches!(txt, "Song" | "Video" | "Single" | "EP" | "Album")
                    && !txt.chars().all(|c| c.is_ascii_digit())
                {
                    artist = txt.to_string();
                }
            }
        }
    }

    if duration_ms == 0 {
        if let Some(fixed) = r.get("fixedColumns").and_then(Value::as_array) {
            for col in fixed {
                let txt = collect_runs_text(
                    col.pointer("/musicResponsiveListItemFixedColumnRenderer/text"),
                );
                let trimmed = txt.trim();
                if trimmed.contains(':')
                    && trimmed.chars().all(|c| c.is_ascii_digit() || c == ':')
                {
                    duration_ms = parse_duration_text_ms(trimmed);
                    if duration_ms > 0 {
                        break;
                    }
                }
            }
        }
    }

    let artwork_url = pick_best_thumbnail(
        r.pointer("/thumbnail/musicThumbnailRenderer/thumbnail")
            .or_else(|| r.get("thumbnail")),
    );

    Some((
        PlayableTrack {
            title,
            artist,
            album,
            artwork_url,
            video_id,
            playback_url: String::new(),
            playback_mime_type: String::new(),
            duration_ms,
            album_browse_id,
        },
        play_count,
    ))
}

fn parse_two_row_item(item: &Value) -> (Option<PlayableTrack>, Option<YouTubeMusicEntity>) {
    let Some(r) = item.get("musicTwoRowItemRenderer") else {
        return (None, None);
    };
    let title = collect_runs_text(r.get("title"));
    let subtitle = collect_runs_text(r.get("subtitle"));
    let artwork_url = pick_best_thumbnail(
        r.pointer("/thumbnailRenderer/musicThumbnailRenderer/thumbnail"),
    );

    if let Some(video_id) = r
        .pointer("/navigationEndpoint/watchEndpoint/videoId")
        .and_then(Value::as_str)
    {
        return (
            Some(PlayableTrack {
                title,
                artist: subtitle,
                album: String::new(),
                artwork_url,
                video_id: video_id.to_string(),
                playback_url: String::new(),
                playback_mime_type: String::new(),
                duration_ms: 0,
                album_browse_id: String::new(),
            }),
            None,
        );
    }

    let browse_id = r
        .pointer("/navigationEndpoint/browseEndpoint/browseId")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let playlist_id = r
        .pointer("/navigationEndpoint/watchPlaylistEndpoint/playlistId")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    let kind = if browse_id.starts_with("UC") {
        YouTubeEntityKind::Artist
    } else if browse_id.starts_with("MPRE") {
        YouTubeEntityKind::Album
    } else if !playlist_id.is_empty() || browse_id.starts_with("VL") {
        YouTubeEntityKind::Playlist
    } else {
        YouTubeEntityKind::Mix
    };

    if title.is_empty() && browse_id.is_empty() && playlist_id.is_empty() {
        return (None, None);
    }

    (
        None,
        Some(YouTubeMusicEntity {
            kind,
            name: title,
            artist: subtitle.clone(),
            subtitle,
            browse_id,
            playlist_id,
            artwork_url,
        }),
    )
}

fn parse_home_shelves(json: &Value) -> Vec<YtHomeShelf> {
    let mut shelves = Vec::new();
    let Some(sections) = json
        .pointer("/contents/singleColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents")
        .and_then(Value::as_array)
    else {
        return shelves;
    };

    for sec in sections {
        if let Some(carousel) = sec.get("musicCarouselShelfRenderer") {
            let title = collect_runs_text(
                carousel.pointer("/header/musicCarouselShelfBasicHeaderRenderer/title"),
            );
            let subtitle = collect_runs_text(
                carousel.pointer("/header/musicCarouselShelfBasicHeaderRenderer/strapline"),
            );
            let mut shelf = YtHomeShelf {
                title,
                subtitle,
                ..Default::default()
            };
            if let Some(contents) = carousel.get("contents").and_then(Value::as_array) {
                for item in contents {
                    if let Some(track) = parse_responsive_track(item) {
                        shelf.tracks.push(track);
                    } else {
                        let (tc, ent) = parse_two_row_item(item);
                        if let Some(t) = tc {
                            shelf.track_cards.push(t);
                        }
                        if let Some(e) = ent {
                            shelf.entities.push(e);
                        }
                    }
                }
            }
            if shelf.is_renderable() {
                shelves.push(shelf);
            }
        } else if let Some(ms) = sec.get("musicShelfRenderer") {
            let title = collect_runs_text(ms.get("title"));
            let mut shelf = YtHomeShelf {
                title,
                ..Default::default()
            };
            if let Some(contents) = ms.get("contents").and_then(Value::as_array) {
                for item in contents {
                    if let Some(track) = parse_responsive_track(item) {
                        shelf.tracks.push(track);
                    }
                }
            }
            if shelf.is_renderable() {
                shelves.push(shelf);
            }
        }
    }
    shelves
}

fn parse_search_results(json: &Value) -> SearchResults {
    let mut out = SearchResults::default();
    let Some(sections) = json
        .pointer("/contents/tabbedSearchResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents")
        .and_then(Value::as_array)
    else {
        return out;
    };

    for sec in sections {
        let Some(contents) = sec
            .pointer("/musicShelfRenderer/contents")
            .and_then(Value::as_array)
        else {
            continue;
        };
        for item in contents {
            if let Some(track) = parse_responsive_track(item) {
                out.songs.push(track);
                continue;
            }
            if let Some(r) = item.get("musicResponsiveListItemRenderer") {
                let browse_id = r
                    .pointer("/navigationEndpoint/browseEndpoint/browseId")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                if browse_id.is_empty() {
                    continue;
                }
                let cols = r.get("flexColumns").and_then(Value::as_array);
                let name = cols
                    .and_then(|c| c.first())
                    .map(|c| collect_runs_text(c.pointer("/musicResponsiveListItemFlexColumnRenderer/text")))
                    .unwrap_or_default();
                let subtitle = cols
                    .and_then(|c| c.get(1))
                    .map(|c| collect_runs_text(c.pointer("/musicResponsiveListItemFlexColumnRenderer/text")))
                    .unwrap_or_default();
                let artwork_url = pick_best_thumbnail(
                    r.pointer("/thumbnail/musicThumbnailRenderer/thumbnail"),
                );
                let kind = if browse_id.starts_with("UC") {
                    YouTubeEntityKind::Artist
                } else if browse_id.starts_with("MPRE") {
                    YouTubeEntityKind::Album
                } else {
                    YouTubeEntityKind::Playlist
                };
                out.entities.push(YouTubeMusicEntity {
                    kind,
                    name,
                    artist: subtitle.clone(),
                    subtitle,
                    browse_id,
                    playlist_id: String::new(),
                    artwork_url,
                });
            }
        }
    }
    out
}

fn parse_album_browse(browse_id: &str, json: &Value) -> YouTubeAlbumResult {
    let header = json
        .pointer("/contents/twoColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents/0/musicResponsiveHeaderRenderer")
        .or_else(|| json.pointer("/header/musicDetailHeaderRenderer"));

    let title = header
        .map(|h| collect_runs_text(h.get("title")))
        .unwrap_or_default();
    let artist = header
        .map(|h| collect_runs_text(h.get("straplineTextOne").or_else(|| h.get("subtitle"))))
        .unwrap_or_default();
    let artwork_url = header
        .map(|h| {
            pick_best_thumbnail(
                h.pointer("/thumbnail/musicThumbnailRenderer/thumbnail"),
            )
        })
        .unwrap_or_default();

    let mut tracks = Vec::new();
    let sections = json
        .pointer("/contents/twoColumnBrowseResultsRenderer/secondaryContents/sectionListRenderer/contents")
        .or_else(|| json.pointer("/contents/singleColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents"))
        .and_then(Value::as_array);

    if let Some(secs) = sections {
        for sec in secs {
            if let Some(contents) = sec.pointer("/musicShelfRenderer/contents").and_then(Value::as_array) {
                for item in contents {
                    if let Some(mut track) = parse_responsive_track(item) {
                        if track.artist.is_empty() {
                            track.artist = artist.clone();
                        }
                        if track.album.is_empty() {
                            track.album = title.clone();
                        }
                        if track.artwork_url.is_empty() {
                            track.artwork_url = artwork_url.clone();
                        }
                        if track.album_browse_id.is_empty() {
                            track.album_browse_id = browse_id.to_string();
                        }
                        tracks.push(track);
                    }
                }
            }
        }
    }

    YouTubeAlbumResult {
        browse_id: browse_id.to_string(),
        title,
        artist,
        artwork_url,
        year: String::new(),
        tracks,
    }
}

#[derive(Default)]
struct ArtistFollowUpEndpoints {
    songs_more: Option<(String, String)>,
    albums_more: Option<(String, String)>,
    singles_more: Option<(String, String)>,
}

fn extract_browse_endpoint(val: Option<&Value>) -> Option<(String, String)> {
    let ep = val?.get("browseEndpoint").or(val)?;
    let bid = ep.get("browseId").and_then(Value::as_str)?.trim();
    if bid.is_empty() {
        return None;
    }
    let params = ep
        .get("params")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    Some((bid.to_string(), params))
}

fn dedup_entities(items: Vec<YouTubeMusicEntity>) -> Vec<YouTubeMusicEntity> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let key = if !item.browse_id.is_empty() {
            format!("b:{}", item.browse_id)
        } else if !item.playlist_id.is_empty() {
            format!("p:{}", item.playlist_id)
        } else {
            format!("n:{}:{}", item.name.to_lowercase(), item.subtitle.to_lowercase())
        };
        if seen.insert(key) {
            out.push(item);
        }
    }
    out
}

fn extract_continuation_token(container: &Value) -> Option<String> {
    container
        .pointer("/continuations/0/nextContinuationData/continuation")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn extract_playlist_or_shelf_tracks(json: &Value) -> (Vec<PlayableTrack>, Vec<String>, Option<String>) {
    let mut tracks = Vec::new();
    let mut plays = Vec::new();
    let mut next_token = None;

    if let Some(cont) = json.pointer("/continuationContents/musicPlaylistShelfContinuation") {
        next_token = extract_continuation_token(cont);
        if let Some(contents) = cont.get("contents").and_then(Value::as_array) {
            for item in contents {
                if let Some((t, p)) = parse_responsive_track_with_plays(item) {
                    tracks.push(t);
                    plays.push(p);
                }
            }
        }
        return (tracks, plays, next_token);
    }

    let sections = json
        .pointer("/contents/twoColumnBrowseResultsRenderer/secondaryContents/sectionListRenderer/contents")
        .or_else(|| json.pointer("/contents/singleColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents"))
        .and_then(Value::as_array);
    if let Some(secs) = sections {
        for sec in secs {
            let holder = sec
                .get("musicPlaylistShelfRenderer")
                .or_else(|| sec.get("musicShelfRenderer"));
            if let Some(h) = holder {
                if next_token.is_none() {
                    next_token = extract_continuation_token(h);
                }
                if let Some(contents) = h.get("contents").and_then(Value::as_array) {
                    for item in contents {
                        if let Some((t, p)) = parse_responsive_track_with_plays(item) {
                            tracks.push(t);
                            plays.push(p);
                        }
                    }
                }
            }
        }
    }

    (tracks, plays, next_token)
}

fn extract_browse_entities(json: &Value) -> (Vec<YouTubeMusicEntity>, Option<String>) {
    let mut entities = Vec::new();
    let mut next_token = None;

    if let Some(cont) = json.pointer("/continuationContents/gridContinuation") {
        next_token = extract_continuation_token(cont);
        if let Some(items) = cont.get("items").and_then(Value::as_array) {
            for item in items {
                let (_, ent) = parse_two_row_item(item);
                if let Some(e) = ent {
                    entities.push(e);
                }
            }
        }
        return (entities, next_token);
    }

    let sections = json
        .pointer("/contents/singleColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents")
        .or_else(|| json.pointer("/contents/twoColumnBrowseResultsRenderer/secondaryContents/sectionListRenderer/contents"))
        .and_then(Value::as_array);
    if let Some(secs) = sections {
        for sec in secs {
            if let Some(grid) = sec.get("gridRenderer") {
                if next_token.is_none() {
                    next_token = extract_continuation_token(grid);
                }
                if let Some(items) = grid.get("items").and_then(Value::as_array) {
                    for item in items {
                        let (_, ent) = parse_two_row_item(item);
                        if let Some(e) = ent {
                            entities.push(e);
                        }
                    }
                }
            } else if let Some(carousel) = sec.get("musicCarouselShelfRenderer") {
                if let Some(contents) = carousel.get("contents").and_then(Value::as_array) {
                    for item in contents {
                        let (_, ent) = parse_two_row_item(item);
                        if let Some(e) = ent {
                            entities.push(e);
                        }
                    }
                }
            } else if let Some(ms) = sec.get("musicShelfRenderer") {
                if next_token.is_none() {
                    next_token = extract_continuation_token(ms);
                }
                if let Some(contents) = ms.get("contents").and_then(Value::as_array) {
                    for item in contents {
                        let (_, ent) = parse_two_row_item(item);
                        if let Some(e) = ent {
                            entities.push(e);
                        }
                    }
                }
            }
        }
    }

    (entities, next_token)
}

fn parse_artist_overview(browse_id: &str, json: &Value) -> (YtArtistPage, ArtistFollowUpEndpoints) {
    let header = json
        .pointer("/header/musicImmersiveHeaderRenderer")
        .or_else(|| json.pointer("/header/musicVisualHeaderRenderer"));
    let name = header
        .map(|h| collect_runs_text(h.get("title")))
        .unwrap_or_default();
    let thumb_val = header.and_then(|h| h.pointer("/thumbnail/musicThumbnailRenderer/thumbnail"));
    let banner_url = pick_best_thumbnail(thumb_val);
    let artwork_url = thumb_val
        .and_then(|v| v.get("thumbnails").or_else(|| v.pointer("/thumbnail/thumbnails")))
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|t| t.get("url").and_then(Value::as_str))
        .map(str::to_string)
        .unwrap_or_else(|| banner_url.clone());
    let subscribers = header
        .map(|h| {
            collect_runs_text(
                h.pointer("/subscriptionButton/subscribeButtonRenderer/subscriberCountText")
                    .or_else(|| {
                        h.pointer("/subscriptionButton/subscribeButtonRenderer/longSubscriberCountText")
                    }),
            )
        })
        .unwrap_or_default();
    let monthly_listeners = header
        .map(|h| collect_runs_text(h.get("monthlyListenerCount")))
        .unwrap_or_default();
    let description = header
        .map(|h| collect_runs_text(h.get("description")))
        .unwrap_or_default();
    let shuffle_playlist_id = header
        .and_then(|h| {
            h.pointer("/playButton/buttonRenderer/navigationEndpoint/watchEndpoint/playlistId")
                .and_then(Value::as_str)
        })
        .unwrap_or("")
        .to_string();
    let radio_playlist_id = header
        .and_then(|h| {
            h.pointer("/startRadioButton/buttonRenderer/navigationEndpoint/watchEndpoint/playlistId")
                .and_then(Value::as_str)
        })
        .unwrap_or("")
        .to_string();

    let mut songs = Vec::new();
    let mut song_play_counts = Vec::new();
    let mut albums = Vec::new();
    let mut singles = Vec::new();
    let mut featured_on = Vec::new();
    let mut artist_playlists = Vec::new();
    let mut videos = Vec::new();
    let mut related_artists = Vec::new();
    let mut shelves = Vec::new();
    let mut follow_ups = ArtistFollowUpEndpoints::default();

    if let Some(sections) = json
        .pointer("/contents/singleColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents")
        .and_then(Value::as_array)
    {
        for sec in sections {
            if let Some(ms) = sec.get("musicShelfRenderer") {
                if follow_ups.songs_more.is_none() {
                    follow_ups.songs_more = extract_browse_endpoint(ms.get("bottomEndpoint"))
                        .or_else(|| {
                            extract_browse_endpoint(
                                ms.pointer("/title/runs/0/navigationEndpoint"),
                            )
                        });
                }
                if let Some(contents) = ms.get("contents").and_then(Value::as_array) {
                    for item in contents {
                        if let Some((t, plays)) = parse_responsive_track_with_plays(item) {
                            songs.push(t);
                            song_play_counts.push(plays);
                        }
                    }
                }
            } else if let Some(carousel) = sec.get("musicCarouselShelfRenderer") {
                let bh = carousel.pointer("/header/musicCarouselShelfBasicHeaderRenderer");
                let title = collect_runs_text(bh.and_then(|h| h.get("title")));
                let more_ep = bh.and_then(|h| {
                    extract_browse_endpoint(
                        h.pointer("/moreContentButton/buttonRenderer/navigationEndpoint"),
                    )
                    .or_else(|| extract_browse_endpoint(h.pointer("/title/runs/0/navigationEndpoint")))
                });

                let mut shelf = YtHomeShelf {
                    title: title.clone(),
                    ..Default::default()
                };
                if let Some(contents) = carousel.get("contents").and_then(Value::as_array) {
                    for item in contents {
                        if let Some((t, _)) = parse_responsive_track_with_plays(item) {
                            shelf.tracks.push(t);
                        } else {
                            let (tc, ent) = parse_two_row_item(item);
                            if let Some(t) = tc {
                                shelf.track_cards.push(t);
                            }
                            if let Some(e) = ent {
                                shelf.entities.push(e);
                            }
                        }
                    }
                }

                let lower = title.to_lowercase();
                if lower == "albums" || lower.contains("studio album") {
                    if follow_ups.albums_more.is_none() {
                        follow_ups.albums_more = more_ep;
                    }
                    albums.extend(shelf.entities);
                } else if lower.contains("single") || lower.contains("ep") {
                    if follow_ups.singles_more.is_none() {
                        follow_ups.singles_more = more_ep;
                    }
                    singles.extend(shelf.entities);
                } else if lower.contains("video") {
                    videos.extend(shelf.track_cards);
                    videos.extend(shelf.tracks);
                } else if lower.contains("featured on") {
                    featured_on.extend(shelf.entities);
                } else if lower.contains("playlist") {
                    artist_playlists.extend(shelf.entities);
                } else if lower.contains("fans") || lower.contains("similar") || lower.contains("related") {
                    related_artists.extend(shelf.entities);
                } else if shelf.is_renderable() {
                    shelves.push(shelf);
                }
            }
        }
    }

    (
        YtArtistPage {
            browse_id: browse_id.to_string(),
            name,
            artwork_url,
            banner_url,
            subscribers,
            monthly_listeners,
            description,
            shuffle_playlist_id,
            radio_playlist_id,
            songs,
            song_play_counts,
            albums,
            singles,
            featured_on,
            artist_playlists,
            videos,
            related_artists,
            shelves,
        },
        follow_ups,
    )
}

fn parse_playlist_browse(playlist_id: &str, json: &Value) -> YouTubePlaylistResult {
    let header = json
        .pointer("/contents/twoColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents/0/musicResponsiveHeaderRenderer")
        .or_else(|| json.pointer("/header/musicDetailHeaderRenderer"));

    let title = header
        .map(|h| collect_runs_text(h.get("title")))
        .unwrap_or_default();
    let author = header
        .map(|h| collect_runs_text(h.get("straplineTextOne").or_else(|| h.get("subtitle"))))
        .unwrap_or_default();
    let artwork_url = header
        .map(|h| pick_best_thumbnail(h.pointer("/thumbnail/musicThumbnailRenderer/thumbnail")))
        .unwrap_or_default();

    let mut tracks = Vec::new();
    let sections = json
        .pointer("/contents/twoColumnBrowseResultsRenderer/secondaryContents/sectionListRenderer/contents")
        .or_else(|| json.pointer("/contents/singleColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents"))
        .and_then(Value::as_array);
    if let Some(secs) = sections {
        for sec in secs {
            let list = sec
                .pointer("/musicPlaylistShelfRenderer/contents")
                .or_else(|| sec.pointer("/musicShelfRenderer/contents"))
                .and_then(Value::as_array);
            if let Some(contents) = list {
                for item in contents {
                    if let Some(t) = parse_responsive_track(item) {
                        tracks.push(t);
                    }
                }
            }
        }
    }

    let track_count = tracks.len();
    YouTubePlaylistResult {
        id: playlist_id.to_string(),
        title,
        author,
        artwork_url,
        track_count,
        tracks,
    }
}

fn parse_next_tracks(json: &Value) -> Vec<PlayableTrack> {
    let mut out = Vec::new();
    let Some(contents) = json
        .pointer("/contents/singleColumnMusicWatchNextResultsRenderer/tabbedRenderer/watchNextTabbedResultsRenderer/tabs/0/tabRenderer/content/musicQueueRenderer/content/playlistPanelRenderer/contents")
        .and_then(Value::as_array)
    else {
        return out;
    };
    for item in contents {
        let Some(r) = item.get("playlistPanelVideoRenderer") else {
            continue;
        };
        let video_id = r
            .get("videoId")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if video_id.is_empty() {
            continue;
        }
        let title = collect_runs_text(r.get("title"));
        let artist = collect_runs_text(r.get("shortBylineText").or_else(|| r.get("longBylineText")));
        let dur_txt = collect_runs_text(r.get("lengthText"));
        let duration_ms = parse_duration_text_ms(&dur_txt);
        let artwork_url = pick_best_thumbnail(r.get("thumbnail"));
        out.push(PlayableTrack {
            title,
            artist,
            album: String::new(),
            artwork_url,
            video_id,
            playback_url: String::new(),
            playback_mime_type: String::new(),
            duration_ms,
            album_browse_id: String::new(),
        });
    }
    out
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn extract_stream_skips_opus_even_in_data_saver() {
        let json = serde_json::json!({
            "streamingData": {
                "adaptiveFormats": [
                    {
                        "itag": 249,
                        "url": "https://example.com/opus-50k",
                        "mimeType": "audio/webm; codecs=\"opus\"",
                        "bitrate": 50000
                    },
                    {
                        "itag": 139,
                        "url": "https://example.com/aac-48k",
                        "mimeType": "audio/mp4; codecs=\"mp4a.40.5\"",
                        "bitrate": 48000
                    },
                    {
                        "itag": 140,
                        "url": "https://example.com/aac-128k",
                        "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                        "bitrate": 128000
                    }
                ]
            }
        });
        let client = &PLAYER_CLIENTS[0];
        let (_itag_saver, saver) =
            extract_best_audio_stream(&json, client, AudioQualityTier::DataSaver, "k1").unwrap();
        assert_eq!(saver.audio_codec, "AAC");
        assert_eq!(saver.bitrate_kbps, 48);

        let json_opus_lower = serde_json::json!({
            "streamingData": {
                "adaptiveFormats": [
                    {
                        "itag": 249,
                        "url": "https://example.com/opus-40k",
                        "mimeType": "audio/webm; codecs=\"opus\"",
                        "bitrate": 40000
                    },
                    {
                        "itag": 140,
                        "url": "https://example.com/aac-128k",
                        "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                        "bitrate": 128000
                    }
                ]
            }
        });
        let (_itag_saver2, saver2) =
            extract_best_audio_stream(&json_opus_lower, client, AudioQualityTier::DataSaver, "k2")
                .unwrap();
        assert_eq!(saver2.audio_codec, "AAC");
        assert_eq!(saver2.bitrate_kbps, 128);

        let (_itag_high, high) =
            extract_best_audio_stream(&json, client, AudioQualityTier::MaxHiRes, "k3").unwrap();
        assert_eq!(high.audio_codec, "AAC");
        assert_eq!(high.bitrate_kbps, 128);
    }

    #[test]
    fn parses_artist_overview_and_discography_grids() {
        let overview = serde_json::json!({
            "header": {
                "musicImmersiveHeaderRenderer": {
                    "title": {"runs": [{"text": "The 1975"}]},
                    "monthlyListenerCount": {"runs": [{"text": "18.4M monthly audience"}]},
                    "subscriptionButton": {"subscribeButtonRenderer": {"subscriberCountText": {"runs": [{"text": "3.84M"}]}}},
                    "description": {"runs": [{"text": "Manchester band."}]},
                    "thumbnail": {"musicThumbnailRenderer": {"thumbnail": {"thumbnails": [
                        {"url": "https://example.com/small=w540-h225", "width": 540, "height": 225},
                        {"url": "https://example.com/wide=w1440-h600", "width": 1440, "height": 600}
                    ]}}},
                    "playButton": {"buttonRenderer": {"navigationEndpoint": {"watchEndpoint": {"playlistId": "RDAOtest"}}}},
                    "startRadioButton": {"buttonRenderer": {"navigationEndpoint": {"watchEndpoint": {"playlistId": "RDEMtest"}}}}
                }
            },
            "contents": {
                "singleColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [
                                        {
                                            "musicShelfRenderer": {
                                                "bottomEndpoint": {"browseEndpoint": {"browseId": "VLOLAK123", "params": "ggMCCAI%3D"}},
                                                "contents": [{
                                                    "musicResponsiveListItemRenderer": {
                                                        "playlistItemData": {"videoId": "vid1"},
                                                        "flexColumns": [
                                                            {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "About You"}]}}},
                                                            {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "The 1975", "navigationEndpoint": {"browseEndpoint": {"browseId": "UC123"}}}]}}},
                                                            {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "429M plays"}]}}},
                                                            {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "Being Funny", "navigationEndpoint": {"browseEndpoint": {"browseId": "MPRE1"}}}]}}}
                                                        ],
                                                        "fixedColumns": [
                                                            {"musicResponsiveListItemFixedColumnRenderer": {"text": {"runs": [{"text": "5:27"}]}}}
                                                        ]
                                                    }
                                                }]
                                            }
                                        },
                                        {
                                            "musicCarouselShelfRenderer": {
                                                "header": {"musicCarouselShelfBasicHeaderRenderer": {
                                                    "title": {"runs": [{"text": "Albums"}]},
                                                    "moreContentButton": {"buttonRenderer": {"navigationEndpoint": {"browseEndpoint": {"browseId": "MPAD1", "params": "albP"}}}}
                                                }},
                                                "contents": [{
                                                    "musicTwoRowItemRenderer": {
                                                        "title": {"runs": [{"text": "Being Funny"}]},
                                                        "subtitle": {"runs": [{"text": "Album • 2022"}]},
                                                        "navigationEndpoint": {"browseEndpoint": {"browseId": "MPRE1"}}
                                                    }
                                                }]
                                            }
                                        },
                                        {
                                            "musicCarouselShelfRenderer": {
                                                "header": {"musicCarouselShelfBasicHeaderRenderer": {
                                                    "title": {"runs": [{"text": "Fans might also like"}]}
                                                }},
                                                "contents": [{
                                                    "musicTwoRowItemRenderer": {
                                                        "title": {"runs": [{"text": "Pale Waves"}]},
                                                        "subtitle": {"runs": [{"text": "1.2M monthly audience"}]},
                                                        "navigationEndpoint": {"browseEndpoint": {"browseId": "UCpale"}}
                                                    }
                                                }]
                                            }
                                        }
                                    ]
                                }
                            }
                        }
                    }]
                }
            }
        });

        let (page, follow) = parse_artist_overview("UC123", &overview);
        assert_eq!(page.name, "The 1975");
        assert_eq!(page.subscribers, "3.84M");
        assert_eq!(page.monthly_listeners, "18.4M monthly audience");
        assert_eq!(page.banner_url, "https://example.com/wide=w1440-h600");
        assert_eq!(page.songs.len(), 1);
        assert_eq!(page.songs[0].album, "Being Funny");
        assert_eq!(page.songs[0].duration_ms, 327_000);
        assert_eq!(page.song_play_counts[0], "429M plays");
        assert_eq!(page.albums.len(), 1);
        assert_eq!(page.related_artists.len(), 1);
        assert_eq!(follow.songs_more, Some(("VLOLAK123".into(), "ggMCCAI%3D".into())));
        assert_eq!(follow.albums_more, Some(("MPAD1".into(), "albP".into())));

        let grid = serde_json::json!({
            "contents": {
                "singleColumnBrowseResultsRenderer": {
                    "tabs": [{"tabRenderer": {"content": {"sectionListRenderer": {"contents": [{
                        "gridRenderer": {
                            "items": [{
                                "musicTwoRowItemRenderer": {
                                    "title": {"runs": [{"text": "Notes On A Conditional Form"}]},
                                    "subtitle": {"runs": [{"text": "Album • 2020"}]},
                                    "navigationEndpoint": {"browseEndpoint": {"browseId": "MPRE2"}}
                                }
                            }]
                        }
                    }]}}}}]
                }
            }
        });
        let (ents, next) = extract_browse_entities(&grid);
        assert!(next.is_none());
        assert_eq!(ents.len(), 1);
        assert_eq!(ents[0].browse_id, "MPRE2");
    }
}

#[cfg(test)]
mod live_tests {
    use super::*;

    #[tokio::test]
    #[ignore]
    async fn live_probe_player_clients_and_stream_fetch() {
        let client = InnerTubeClient::new();
        for c in PLAYER_CLIENTS {
            let api_base = if c.name.contains("MUSIC") { MUSIC_API } else { YOUTUBE_API };
            let body = serde_json::json!({
                "context": c.context_json(None),
                "videoId": "dQw4w9WgXcQ",
                "contentCheckOk": true,
                "racyCheckOk": true,
            });
            match client.post_json(api_base, "player", c, body).await {
                Ok(json) => {
                    let status = json.pointer("/playabilityStatus/status").and_then(Value::as_str).unwrap_or("?");
                    let reason = json.pointer("/playabilityStatus/reason").and_then(Value::as_str).unwrap_or("");
                    let n_fmt = json.pointer("/streamingData/adaptiveFormats").and_then(Value::as_array).map(|a| a.len()).unwrap_or(0);
                    let has_url = json.pointer("/streamingData/adaptiveFormats/0/url").and_then(Value::as_str).is_some();
                    println!("CLIENT {}: status={} reason={:?} adaptive={} has_direct_url={}", c.name, status, reason, n_fmt, has_url);
                    if let Some(arr) = json.pointer("/streamingData/adaptiveFormats").and_then(Value::as_array) {
                        for f in arr {
                            let mime = f.get("mimeType").and_then(Value::as_str).unwrap_or("");
                            if mime.starts_with("audio/") {
                                let url = f.get("url").and_then(Value::as_str).unwrap_or("");
                                let itag = f.get("itag").and_then(Value::as_i64).unwrap_or(-1);
                                let mut req = client.http.get(url).header("Range", "bytes=0-1023");
                                for (k, v) in c.stream_headers() {
                                    req = req.header(k, v);
                                }
                                let http_code = req.send().await.map(|r| r.status().as_u16()).unwrap_or(0);
                                println!("  itag={} mime={} direct={} range_http={}", itag, mime, !url.is_empty(), http_code);
                            }
                        }
                    }
                }
                Err(e) => println!("CLIENT {}: ERR {}", c.name, e),
            }
        }
    }
}
