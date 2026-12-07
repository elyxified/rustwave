use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use directories::ProjectDirs;
use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::artist_parser::split_artist_credits;
use crate::models::{DownloadedTrack, PlayableTrack};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedPlaylist {
    pub id: i64,
    pub title: String,
    pub subtitle: String,
    pub mode: String,
    pub tracks: Vec<PlayableTrack>,
    pub created_at_millis: i64,
    pub discover_signature: Option<String>,
    pub custom_cover_uri: Option<String>,
    pub is_pinned: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StreamCacheEntry {
    pub video_id: String,
    pub client_profile: String,
    pub itag: i64,
    pub url: String,
    pub headers_json: String,
    pub mime: String,
    pub bitrate_kbps: i64,
    pub codec: String,
    pub expires_at_ms: i64,
    pub cached_at_ms: i64,
    pub auth_scope: String,
    pub watchtime_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PodcastProgressRow {
    pub video_id: String,
    pub show_id: String,
    pub show_title: String,
    pub title: String,
    pub position_ms: i64,
    pub duration_ms: i64,
    pub completed: bool,
    pub updated_at_millis: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalPlayEntry {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: i64,
    pub played_at_millis: i64,
    #[serde(default)]
    pub artwork_url: String,
    #[serde(default)]
    pub date_label: String,
    #[serde(default)]
    pub time_label: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StatsTimeRange {
    Today,
    Days7,
    Days30,
    Days90,
    Months12,
    AllTime,
}

impl StatsTimeRange {
    pub const ALL: [Self; 6] = [
        Self::Today,
        Self::Days7,
        Self::Days30,
        Self::Days90,
        Self::Months12,
        Self::AllTime,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Today => "Today",
            Self::Days7 => "7 Days",
            Self::Days30 => "30 Days",
            Self::Days90 => "90 Days",
            Self::Months12 => "12 Months",
            Self::AllTime => "All Time",
        }
    }

    pub fn window_days(self) -> usize {
        match self {
            Self::Today => 1,
            Self::Days7 => 7,
            Self::Days30 => 30,
            Self::Days90 => 90,
            Self::Months12 => 365,
            Self::AllTime => 365,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TrackStatRow {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub artwork_url: String,
    pub video_id: String,
    pub plays: usize,
    pub duration_ms: i64,
    pub last_played_millis: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ArtistStatRow {
    pub name: String,
    pub artwork_url: String,
    pub plays: usize,
    pub track_count: usize,
    pub duration_ms: i64,
    pub last_played_millis: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AlbumStatRow {
    pub name: String,
    pub artist: String,
    pub artwork_url: String,
    pub plays: usize,
    pub track_count: usize,
    pub duration_ms: i64,
    pub last_played_millis: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GenreStatRow {
    pub name: String,
    pub plays: usize,
    pub duration_ms: i64,
    pub song_count: usize,
    pub share_pct: usize,
    pub artists: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ListeningPersonality {
    pub explorer_pct: usize,
    pub explorer_sub: String,
    pub variety_pct: usize,
    pub variety_sub: String,
    pub rhythm_title: String,
    pub rhythm_pct: usize,
    pub rhythm_sub: String,
    pub loyalist_pct: usize,
    pub loyalist_sub: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PendingListen {
    pub id: i64,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: u64,
    pub listened_at_sec: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LocalStatsSummary {
    pub range_label: String,
    pub window_days: usize,
    pub active_days: usize,
    pub total_plays: usize,
    pub total_duration_ms: i64,
    pub unmeasured_plays: usize,
    pub unique_artists: usize,
    pub unique_tracks: usize,
    pub unique_albums: usize,
    pub current_streak_days: usize,
    pub longest_streak_days: usize,
    pub new_artists_count: usize,
    pub new_artists: Vec<ArtistStatRow>,
    pub session_count: usize,
    pub avg_tracks_per_session: f32,
    pub longest_session_tracks: usize,
    pub peak_hour: u8,
    pub replay_pct: usize,
    pub top5_plays: usize,
    pub personality: ListeningPersonality,
    pub top_artists: Vec<(String, usize)>,
    pub top_tracks: Vec<(String, String, usize)>,
    pub top_albums: Vec<(String, String, usize)>,
    pub rich_tracks: Vec<TrackStatRow>,
    pub rich_artists: Vec<ArtistStatRow>,
    pub rich_albums: Vec<AlbumStatRow>,
    pub rich_genres: Vec<GenreStatRow>,
    pub recent_plays: Vec<LocalPlayEntry>,
    pub hourly: Vec<(u8, usize)>,
    pub daily: Vec<(String, usize)>,
    /// `(YYYY-MM-DD, plays, duration_ms)`
    pub daily_bars: Vec<(String, usize, i64)>,
    /// `[weekday 0=Mon..6=Sun][hour 0..23]`
    pub clock_grid: [[usize; 24]; 7],
    /// Past ~364 days `(YYYY-MM-DD, plays)` ordered oldest -> newest
    pub year_grid: Vec<(String, usize)>,
    pub year_total_plays: usize,
    pub year_active_days: usize,
    pub year_max_day: usize,
}

/// Persistent SQLite storage mirroring LastWave Desktop's 11-version schema.
#[derive(Clone)]
pub struct AppDatabase {
    conn: Arc<Mutex<Connection>>,
}

impl AppDatabase {
    pub fn default_data_dir() -> PathBuf {
        ProjectDirs::from("app", "rustwave", "RustWave")
            .map(|d| d.data_local_dir().to_path_buf())
            .unwrap_or_else(|| PathBuf::from(".rustwave"))
    }

    pub fn open_default() -> Result<Self> {
        let dir = Self::default_data_dir();
        std::fs::create_dir_all(&dir)?;
        let db_path = dir.join("rustwave.db");
        let new_prefs = dir.join("preferences.json");
        if let Some(legacy_dir) = ProjectDirs::from("app", "lastwave", "LastWave")
            .map(|d| d.data_local_dir().to_path_buf())
        {
            if !db_path.exists() {
                let legacy_db = legacy_dir.join("lastwave.db");
                if legacy_db.is_file() {
                    let _ = std::fs::copy(&legacy_db, &db_path);
                }
            }
            if !new_prefs.exists() {
                let legacy_prefs = legacy_dir.join("preferences.json");
                if legacy_prefs.is_file() {
                    let _ = std::fs::copy(&legacy_prefs, &new_prefs);
                }
            }
        }
        Self::open_file(&db_path)
    }

    pub fn open_file(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)
            .with_context(|| format!("failed opening sqlite db at {}", path.display()))?;
        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        db.migrate()?;
        Ok(db)
    }

    pub fn in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        db.migrate()?;
        Ok(db)
    }

    fn now_ms() -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
    }

    fn migrate(&self) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute_batch(
            "PRAGMA busy_timeout=5000;
             PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             PRAGMA cache_size=-1024;
             PRAGMA journal_size_limit=1048576;
             PRAGMA temp_store=MEMORY;",
        )?;

        let version: i64 = conn.query_row("PRAGMA user_version;", [], |r| r.get(0))?;
        if version < 1 {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS artwork_cache (
                    cache_key TEXT PRIMARY KEY,
                    url TEXT NOT NULL DEFAULT '',
                    provider TEXT NOT NULL DEFAULT '',
                    timestamp_millis INTEGER NOT NULL DEFAULT 0
                );
                CREATE TABLE IF NOT EXISTS recommendation_exclusions (
                    track_key TEXT PRIMARY KEY,
                    excluded_at_millis INTEGER NOT NULL DEFAULT 0,
                    track_name TEXT NOT NULL DEFAULT '',
                    artist_name TEXT NOT NULL DEFAULT ''
                );
                CREATE TABLE IF NOT EXISTS saved_playlists (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    title TEXT NOT NULL DEFAULT '',
                    subtitle TEXT NOT NULL DEFAULT '',
                    mode TEXT NOT NULL DEFAULT 'custom',
                    tracks_json TEXT NOT NULL DEFAULT '[]',
                    created_at_millis INTEGER NOT NULL DEFAULT 0,
                    discover_signature TEXT,
                    custom_cover_uri TEXT,
                    is_pinned INTEGER NOT NULL DEFAULT 0
                );
                CREATE TABLE IF NOT EXISTS downloaded_tracks (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    track_key TEXT NOT NULL,
                    title TEXT NOT NULL DEFAULT '',
                    artist TEXT NOT NULL DEFAULT '',
                    album TEXT NOT NULL DEFAULT '',
                    artwork_url TEXT NOT NULL DEFAULT '',
                    file_path TEXT NOT NULL DEFAULT '',
                    file_size_bytes INTEGER NOT NULL DEFAULT 0,
                    format_badge TEXT NOT NULL DEFAULT '',
                    duration_ms INTEGER NOT NULL DEFAULT 0,
                    bitrate_kbps INTEGER NOT NULL DEFAULT 0,
                    is_lossless INTEGER NOT NULL DEFAULT 0,
                    has_lyrics INTEGER NOT NULL DEFAULT 0,
                    lrc_file_path TEXT NOT NULL DEFAULT '',
                    downloaded_at_millis INTEGER NOT NULL DEFAULT 0
                );
                CREATE UNIQUE INDEX IF NOT EXISTS idx_downloaded_track_key
                    ON downloaded_tracks(track_key);
                CREATE TABLE IF NOT EXISTS kv_store (
                    k TEXT PRIMARY KEY,
                    v TEXT NOT NULL DEFAULT ''
                );
                CREATE TABLE IF NOT EXISTS playback_session (
                    id INTEGER PRIMARY KEY CHECK (id = 1),
                    payload_json TEXT NOT NULL DEFAULT '{}'
                );
                CREATE TABLE IF NOT EXISTS search_history (
                    query TEXT PRIMARY KEY,
                    updated_at_millis INTEGER NOT NULL DEFAULT 0
                );
                PRAGMA user_version=1;",
            )?;
        }
        if version < 2 {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS stream_cache (
                    video_id TEXT NOT NULL,
                    client_profile TEXT NOT NULL DEFAULT '',
                    itag INTEGER NOT NULL DEFAULT -1,
                    url TEXT NOT NULL DEFAULT '',
                    headers_json TEXT NOT NULL DEFAULT '{}',
                    mime TEXT NOT NULL DEFAULT '',
                    bitrate_kbps INTEGER NOT NULL DEFAULT 0,
                    codec TEXT NOT NULL DEFAULT '',
                    expires_at_ms INTEGER NOT NULL DEFAULT 0,
                    cached_at_ms INTEGER NOT NULL DEFAULT 0,
                    auth_scope TEXT NOT NULL DEFAULT 'anonymous',
                    watchtime_url TEXT NOT NULL DEFAULT '',
                    PRIMARY KEY (video_id, client_profile, itag, auth_scope)
                );
                CREATE INDEX IF NOT EXISTS idx_stream_cache_video
                    ON stream_cache(video_id, cached_at_ms DESC);
                CREATE TABLE IF NOT EXISTS match_cache (
                    key TEXT PRIMARY KEY,
                    video_id TEXT NOT NULL DEFAULT '',
                    title TEXT NOT NULL DEFAULT '',
                    artist TEXT NOT NULL DEFAULT '',
                    album TEXT NOT NULL DEFAULT '',
                    artwork_url TEXT NOT NULL DEFAULT '',
                    updated_at_ms INTEGER NOT NULL DEFAULT 0
                );
                PRAGMA user_version=2;",
            )?;
        }
        if version < 3 {
            let _ = conn.execute(
                "ALTER TABLE match_cache ADD COLUMN duration_seconds INTEGER NOT NULL DEFAULT 0;",
                [],
            );
            conn.execute_batch("PRAGMA user_version=3;")?;
        }
        if version < 4 {
            let _ = conn.execute("DELETE FROM match_cache;", []);
            conn.execute_batch("PRAGMA user_version=4;")?;
        }
        if version < 5 {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS local_plays (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    title TEXT NOT NULL DEFAULT '',
                    artist TEXT NOT NULL DEFAULT '',
                    played_at_millis INTEGER NOT NULL DEFAULT 0
                );
                CREATE INDEX IF NOT EXISTS idx_local_plays_recent
                    ON local_plays(played_at_millis DESC);
                PRAGMA user_version=5;",
            )?;
        }
        if version < 6 {
            let _ = conn.execute(
                "ALTER TABLE stream_cache ADD COLUMN watchtime_url TEXT NOT NULL DEFAULT '';",
                [],
            );
            conn.execute_batch("PRAGMA user_version=6;")?;
        }
        if version < 7 {
            let _ = conn.execute(
                "ALTER TABLE downloaded_tracks ADD COLUMN tag_status TEXT NOT NULL DEFAULT '';",
                [],
            );
            conn.execute_batch("PRAGMA user_version=7;")?;
        }
        if version < 8 {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS podcast_progress (
                    video_id TEXT PRIMARY KEY,
                    show_id TEXT NOT NULL DEFAULT '',
                    show_title TEXT NOT NULL DEFAULT '',
                    title TEXT NOT NULL DEFAULT '',
                    position_ms INTEGER NOT NULL DEFAULT 0,
                    duration_ms INTEGER NOT NULL DEFAULT 0,
                    completed INTEGER NOT NULL DEFAULT 0,
                    updated_at_millis INTEGER NOT NULL DEFAULT 0
                );
                CREATE TABLE IF NOT EXISTS local_folders (
                    path TEXT PRIMARY KEY,
                    added_at_millis INTEGER NOT NULL DEFAULT 0
                );
                PRAGMA user_version=8;",
            )?;
        }
        if version < 9 {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS snapshot_cache (
                    k TEXT PRIMARY KEY,
                    grp TEXT NOT NULL,
                    v TEXT NOT NULL,
                    saved_at INTEGER NOT NULL DEFAULT 0,
                    hit_at INTEGER NOT NULL DEFAULT 0
                );
                CREATE INDEX IF NOT EXISTS idx_snapshot_grp_hit
                    ON snapshot_cache(grp, hit_at);
                PRAGMA user_version=9;",
            )?;
        }
        if version < 10 {
            let _ = conn.execute(
                "ALTER TABLE local_plays ADD COLUMN album TEXT NOT NULL DEFAULT '';",
                [],
            );
            conn.execute_batch("PRAGMA user_version=10;")?;
        }
        if version < 11 {
            let _ = conn.execute(
                "ALTER TABLE local_plays ADD COLUMN duration_ms INTEGER NOT NULL DEFAULT 0;",
                [],
            );
            conn.execute_batch("PRAGMA user_version=11;")?;
        }
        if version < 12 {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS liked_tracks (
                    track_key TEXT PRIMARY KEY,
                    track_json TEXT NOT NULL,
                    liked_at_millis INTEGER NOT NULL DEFAULT 0
                );
                PRAGMA user_version=12;",
            )?;
        }
        if version < 13 {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS pending_lb_listens (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    title TEXT NOT NULL DEFAULT '',
                    artist TEXT NOT NULL DEFAULT '',
                    album TEXT NOT NULL DEFAULT '',
                    duration_ms INTEGER NOT NULL DEFAULT 0,
                    listened_at_sec INTEGER NOT NULL DEFAULT 0
                );
                CREATE INDEX IF NOT EXISTS idx_pending_lb_ts
                    ON pending_lb_listens(listened_at_sec ASC);
                PRAGMA user_version=13;",
            )?;
        }
        Ok(())
    }

    pub fn kv_get(&self, key: &str) -> Option<String> {
        let conn = self.conn.lock();
        conn.query_row("SELECT v FROM kv_store WHERE k = ?1;", [key], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
    }

    pub fn kv_set(&self, key: &str, value: &str) {
        let conn = self.conn.lock();
        let _ = conn.execute(
            "INSERT INTO kv_store(k, v) VALUES(?1, ?2)
             ON CONFLICT(k) DO UPDATE SET v = excluded.v;",
            params![key, value],
        );
    }

    pub fn load_search_history(&self, limit: usize) -> Vec<String> {
        let conn = self.conn.lock();
        let Ok(mut stmt) = conn.prepare(
            "SELECT query FROM search_history ORDER BY updated_at_millis DESC LIMIT ?1;",
        ) else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map([limit as i64], |r| r.get(0)) else {
            return Vec::new();
        };
        rows.filter_map(|r| r.ok()).collect()
    }

    pub fn push_search_history(&self, query: &str) {
        let q = query.trim();
        if q.is_empty() {
            return;
        }
        let now = Self::now_ms();
        let conn = self.conn.lock();
        let _ = conn.execute(
            "INSERT INTO search_history(query, updated_at_millis) VALUES(?1, ?2)
             ON CONFLICT(query) DO UPDATE SET updated_at_millis = excluded.updated_at_millis;",
            params![q, now],
        );
        let _ = conn.execute(
            "DELETE FROM search_history WHERE query NOT IN (
                SELECT query FROM search_history ORDER BY updated_at_millis DESC LIMIT 25
            );",
            [],
        );
    }

    pub fn clear_search_history(&self) {
        let conn = self.conn.lock();
        let _ = conn.execute("DELETE FROM search_history;", []);
    }

    pub fn remove_search_history(&self, query: &str) {
        let conn = self.conn.lock();
        let _ = conn.execute("DELETE FROM search_history WHERE query = ?1;", [query]);
    }

    pub fn load_saved_playlists(&self) -> Vec<SavedPlaylist> {
        let conn = self.conn.lock();
        let Ok(mut stmt) = conn.prepare(
            "SELECT id, title, subtitle, mode, tracks_json, created_at_millis,
                    discover_signature, custom_cover_uri, is_pinned
             FROM saved_playlists
             ORDER BY is_pinned DESC, created_at_millis DESC;",
        ) else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map([], |r| {
            let tracks_json: String = r.get(4)?;
            let tracks: Vec<PlayableTrack> =
                serde_json::from_str(&tracks_json).unwrap_or_default();
            Ok(SavedPlaylist {
                id: r.get(0)?,
                title: r.get(1)?,
                subtitle: r.get(2)?,
                mode: r.get(3)?,
                tracks,
                created_at_millis: r.get(5)?,
                discover_signature: r.get(6)?,
                custom_cover_uri: r.get(7)?,
                is_pinned: r.get::<_, i64>(8)? != 0,
            })
        }) else {
            return Vec::new();
        };
        rows.filter_map(|r| r.ok()).collect()
    }

    pub fn create_playlist(
        &self,
        title: &str,
        subtitle: &str,
        mode: &str,
        tracks: &[PlayableTrack],
    ) -> Result<i64> {
        let conn = self.conn.lock();
        let json = serde_json::to_string(tracks)?;
        conn.execute(
            "INSERT INTO saved_playlists(title, subtitle, mode, tracks_json, created_at_millis)
             VALUES(?1, ?2, ?3, ?4, ?5);",
            params![title, subtitle, mode, json, Self::now_ms()],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn update_playlist_tracks(&self, id: i64, tracks: &[PlayableTrack]) -> Result<()> {
        let conn = self.conn.lock();
        let json = serde_json::to_string(tracks)?;
        conn.execute(
            "UPDATE saved_playlists SET tracks_json = ?1 WHERE id = ?2;",
            params![json, id],
        )?;
        Ok(())
    }

    pub fn delete_playlist(&self, id: i64) {
        let conn = self.conn.lock();
        let _ = conn.execute("DELETE FROM saved_playlists WHERE id = ?1;", [id]);
    }

    pub fn toggle_playlist_pin(&self, id: i64, pinned: bool) {
        let conn = self.conn.lock();
        let _ = conn.execute(
            "UPDATE saved_playlists SET is_pinned = ?1 WHERE id = ?2;",
            params![if pinned { 1 } else { 0 }, id],
        );
    }

    pub fn local_folders(&self) -> Vec<String> {
        let conn = self.conn.lock();
        let Ok(mut stmt) =
            conn.prepare("SELECT path FROM local_folders ORDER BY added_at_millis ASC;")
        else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) else {
            return Vec::new();
        };
        rows.filter_map(|r| r.ok())
            .filter(|s| !s.is_empty())
            .collect()
    }

    pub fn add_local_folder(&self, path: &str) {
        let conn = self.conn.lock();
        let _ = conn.execute(
            "INSERT INTO local_folders(path, added_at_millis) VALUES(?1, ?2)
             ON CONFLICT(path) DO NOTHING;",
            params![path, Self::now_ms()],
        );
    }

    pub fn remove_local_folder(&self, path: &str) {
        let conn = self.conn.lock();
        let _ = conn.execute("DELETE FROM local_folders WHERE path = ?1;", [path]);
    }

    pub fn save_playback_session(&self, json_payload: &str) {
        let conn = self.conn.lock();
        let _ = conn.execute(
            "INSERT INTO playback_session(id, payload_json) VALUES(1, ?1)
             ON CONFLICT(id) DO UPDATE SET payload_json = excluded.payload_json;",
            [json_payload],
        );
    }

    pub fn load_playback_session(&self) -> Option<String> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT payload_json FROM playback_session WHERE id = 1;",
            [],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten()
    }

    pub fn match_cache_key(title: &str, artist: &str) -> String {
        format!(
            "{}|{}",
            title.trim().to_lowercase(),
            artist.trim().to_lowercase()
        )
    }

    /// Batch looks up cached Spotify/Apple -> YouTube track matches under one SQLite lock.
    pub fn lookup_match_cache_batch(
        &self,
        pairs: &[(String, String)],
        max_age_ms: i64,
    ) -> HashMap<String, PlayableTrack> {
        let mut out = HashMap::new();
        if pairs.is_empty() {
            return out;
        }
        let min_updated = Self::now_ms() - max_age_ms.max(0);
        let conn = self.conn.lock();
        let Ok(mut stmt) = conn.prepare_cached(
            "SELECT video_id, title, artist, album, artwork_url, updated_at_ms, duration_seconds
             FROM match_cache
             WHERE key = ?1;",
        ) else {
            return out;
        };
        for (title, artist) in pairs {
            let key = Self::match_cache_key(title, artist);
            if out.contains_key(&key) {
                continue;
            }
            if let Ok(Some(row)) = stmt
                .query_row([&key], |r| {
                    let updated_at: i64 = r.get(5)?;
                    if updated_at < min_updated {
                        return Ok(None);
                    }
                    let vid: String = r.get(0)?;
                    if vid.is_empty() {
                        return Ok(None);
                    }
                    let dur_s: i64 = r.get(6)?;
                    Ok(Some(PlayableTrack {
                        title: r.get(1)?,
                        artist: r.get(2)?,
                        album: r.get(3)?,
                        artwork_url: r.get(4)?,
                        video_id: vid,
                        playback_url: String::new(),
                        playback_mime_type: String::new(),
                        duration_ms: (dur_s.max(0) as u64) * 1000,
                        album_browse_id: String::new(),
                    }))
                })
                .optional()
                .map(|opt| opt.flatten())
            {
                out.insert(key, row);
            }
        }
        out
    }

    /// Persists matched external playlist tracks into `match_cache` in a single transaction.
    pub fn save_match_cache_batch(&self, entries: &[(String, String, PlayableTrack)]) {
        if entries.is_empty() {
            return;
        }
        let now = Self::now_ms();
        let mut conn = self.conn.lock();
        let Ok(tx) = conn.transaction() else {
            return;
        };
        {
            let Ok(mut stmt) = tx.prepare_cached(
                "INSERT INTO match_cache(key, video_id, title, artist, album, artwork_url, updated_at_ms, duration_seconds)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(key) DO UPDATE SET
                    video_id = excluded.video_id,
                    title = excluded.title,
                    artist = excluded.artist,
                    album = excluded.album,
                    artwork_url = excluded.artwork_url,
                    updated_at_ms = excluded.updated_at_ms,
                    duration_seconds = excluded.duration_seconds;",
            ) else {
                return;
            };
            for (raw_title, raw_artist, track) in entries {
                if track.video_id.is_empty() {
                    continue;
                }
                let key = Self::match_cache_key(raw_title, raw_artist);
                let _ = stmt.execute(params![
                    key,
                    track.video_id,
                    track.title,
                    track.artist,
                    track.album,
                    track.artwork_url,
                    now,
                    (track.duration_ms / 1000) as i64,
                ]);
            }
        }
        let _ = tx.commit();
    }

    pub fn record_local_play(
        &self,
        title: &str,
        artist: &str,
        album: &str,
        duration_ms: i64,
    ) {
        let t = title.trim();
        let a = artist.trim();
        let al = album.trim();
        let dur = duration_ms.max(0);
        if t.is_empty() || a.is_empty() {
            return;
        }
        let now = Self::now_ms();
        let conn = self.conn.lock();
        let last: Option<(String, String, i64)> = conn
            .query_row(
                "SELECT title, artist, played_at_millis FROM local_plays ORDER BY id DESC LIMIT 1;",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .ok()
            .flatten();
        if let Some((lt, la, lat)) = last {
            if lt == t && la == a && now - lat < 10 * 60 * 1000 {
                return;
            }
        }
        let _ = conn.execute(
            "INSERT INTO local_plays(title, artist, album, duration_ms, played_at_millis)
             VALUES(?1, ?2, ?3, ?4, ?5);",
            params![t, a, al, dur, now],
        );
        if conn.last_insert_rowid() % 64 == 0 {
            let _ = conn.execute(
                "DELETE FROM local_plays WHERE id NOT IN (
                    SELECT id FROM local_plays ORDER BY id DESC LIMIT 10000
                );",
                [],
            );
        }
    }

    pub fn load_recent_plays(&self, limit: usize) -> Vec<LocalPlayEntry> {
        let conn = self.conn.lock();
        let Ok(mut stmt) = conn.prepare(
            "SELECT title, artist, album, duration_ms, played_at_millis,
                    strftime('%Y-%m-%d', played_at_millis / 1000, 'unixepoch', 'localtime'),
                    strftime('%H:%M', played_at_millis / 1000, 'unixepoch', 'localtime')
             FROM local_plays ORDER BY id DESC LIMIT ?1;",
        ) else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map([limit as i64], |r| {
            Ok(LocalPlayEntry {
                title: r.get(0)?,
                artist: r.get(1)?,
                album: r.get(2)?,
                duration_ms: r.get(3)?,
                played_at_millis: r.get(4)?,
                artwork_url: String::new(),
                date_label: r.get::<_, Option<String>>(5)?.unwrap_or_default(),
                time_label: r.get::<_, Option<String>>(6)?.unwrap_or_default(),
            })
        }) else {
            return Vec::new();
        };
        rows.filter_map(|r| r.ok()).collect()
    }

    pub fn load_plays_for_date(&self, date_yyyy_mm_dd: &str) -> Vec<LocalPlayEntry> {
        let conn = self.conn.lock();
        let Ok(mut stmt) = conn.prepare(
            "SELECT title, artist, album, duration_ms, played_at_millis,
                    strftime('%Y-%m-%d', played_at_millis / 1000, 'unixepoch', 'localtime') as d,
                    strftime('%H:%M', played_at_millis / 1000, 'unixepoch', 'localtime')
             FROM local_plays
             WHERE d = ?1
             ORDER BY played_at_millis DESC;",
        ) else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map([date_yyyy_mm_dd], |r| {
            Ok(LocalPlayEntry {
                title: r.get(0)?,
                artist: r.get(1)?,
                album: r.get(2)?,
                duration_ms: r.get(3)?,
                played_at_millis: r.get(4)?,
                artwork_url: String::new(),
                date_label: r.get::<_, Option<String>>(5)?.unwrap_or_default(),
                time_label: r.get::<_, Option<String>>(6)?.unwrap_or_default(),
            })
        }) else {
            return Vec::new();
        };
        rows.filter_map(|r| r.ok()).collect()
    }

    pub fn get_local_stats_summary_for_range(&self, range: StatsTimeRange) -> LocalStatsSummary {
        let conn = self.conn.lock();
        let since_millis = match range {
            StatsTimeRange::Today => conn
                .query_row(
                    "SELECT CAST(strftime('%s', 'now', 'localtime', 'start of day', 'utc') AS INTEGER) * 1000;",
                    [],
                    |r| r.get::<_, i64>(0),
                )
                .ok(),
            StatsTimeRange::Days7 => Some(Self::now_ms() - 7 * 86_400_000),
            StatsTimeRange::Days30 => Some(Self::now_ms() - 30 * 86_400_000),
            StatsTimeRange::Days90 => Some(Self::now_ms() - 90 * 86_400_000),
            StatsTimeRange::Months12 => Some(Self::now_ms() - 365 * 86_400_000),
            StatsTimeRange::AllTime => None,
        };
        drop(conn);
        let mut s = self.get_local_stats_summary(since_millis);
        s.range_label = range.label().to_string();
        if range != StatsTimeRange::AllTime {
            s.window_days = range.window_days();
        }
        s
    }

    pub fn get_local_stats_summary(&self, since_millis: Option<i64>) -> LocalStatsSummary {
        const FALLBACK_TRACK_MS: i64 = 210_000;
        let conn = self.conn.lock();
        let mut summary = LocalStatsSummary::default();
        summary.range_label = "All Time".to_string();

        // Build fast artwork & videoId lookup maps from match_cache, downloaded_tracks, liked_tracks.
        let mut track_art: HashMap<String, (String, String, String)> = HashMap::new(); // key -> (art, vid, album)
        let mut artist_art: HashMap<String, String> = HashMap::new();
        let mut album_art: HashMap<String, String> = HashMap::new();

        if let Ok(mut stmt) = conn.prepare(
            "SELECT key, title, artist, album, artwork_url, video_id FROM match_cache WHERE artwork_url != '';",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                ))
            }) {
                for (k, _t, a, al, art, vid) in rows.flatten() {
                    track_art.entry(k).or_insert((art.clone(), vid, al.clone()));
                    for single in split_artist_credits(&a) {
                        artist_art.entry(single.to_lowercase()).or_insert_with(|| art.clone());
                    }
                    if !al.is_empty() {
                        album_art
                            .entry(format!("{}|{}", al.to_lowercase(), a.to_lowercase()))
                            .or_insert_with(|| art.clone());
                    }
                }
            }
        }
        if let Ok(mut stmt) = conn.prepare(
            "SELECT title, artist, album, artwork_url FROM downloaded_tracks WHERE artwork_url != '';",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            }) {
                for (t, a, al, art) in rows.flatten() {
                    let k = Self::match_cache_key(&t, &a);
                    track_art.entry(k).or_insert((art.clone(), String::new(), al.clone()));
                    for single in split_artist_credits(&a) {
                        artist_art.entry(single.to_lowercase()).or_insert_with(|| art.clone());
                    }
                    if !al.is_empty() {
                        album_art
                            .entry(format!("{}|{}", al.to_lowercase(), a.to_lowercase()))
                            .or_insert_with(|| art.clone());
                    }
                }
            }
        }
        if let Ok(mut stmt) = conn.prepare("SELECT track_json FROM liked_tracks;") {
            if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) {
                for raw in rows.flatten() {
                    if let Ok(t) = serde_json::from_str::<PlayableTrack>(&raw) {
                        if !t.artwork_url.is_empty() {
                            let k = Self::match_cache_key(&t.title, &t.artist);
                            track_art.entry(k).or_insert((
                                t.artwork_url.clone(),
                                t.video_id.clone(),
                                t.album.clone(),
                            ));
                            for single in split_artist_credits(&t.artist) {
                                artist_art
                                    .entry(single.to_lowercase())
                                    .or_insert_with(|| t.artwork_url.clone());
                            }
                            if !t.album.is_empty() {
                                album_art
                                    .entry(format!(
                                        "{}|{}",
                                        t.album.to_lowercase(),
                                        t.artist.to_lowercase()
                                    ))
                                    .or_insert_with(|| t.artwork_url.clone());
                            }
                        }
                    }
                }
            }
        }

        // First-seen timestamp per artist (all time) for Discovery / New Discoveries.
        let mut artist_first_seen: HashMap<String, i64> = HashMap::new();
        let mut all_active_dates: HashSet<i64> = HashSet::new();
        let mut year_day_counts: HashMap<String, usize> = HashMap::new();
        let today_local = conn
            .query_row(
                "SELECT strftime('%Y-%m-%d', 'now', 'localtime');",
                [],
                |r| r.get::<_, String>(0),
            )
            .unwrap_or_else(|_| "1970-01-01".to_string());
        let today_day_num = parse_ymd_days(&today_local).unwrap_or(0);
        let year_cutoff_ms = Self::now_ms() - 365 * 86_400_000;

        if let Ok(mut stmt) = conn.prepare(
            "SELECT artist, played_at_millis,
                    strftime('%Y-%m-%d', played_at_millis / 1000, 'unixepoch', 'localtime')
             FROM local_plays;",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            }) {
                for (artist_raw, ts, date_opt) in rows.flatten() {
                    for single in split_artist_credits(&artist_raw) {
                        let key = single.to_lowercase();
                        artist_first_seen
                            .entry(key)
                            .and_modify(|prev| *prev = (*prev).min(ts))
                            .or_insert(ts);
                    }
                    if let Some(d_str) = date_opt {
                        if let Some(dn) = parse_ymd_days(&d_str) {
                            all_active_dates.insert(dn);
                        }
                        if ts >= year_cutoff_ms {
                            *year_day_counts.entry(d_str).or_default() += 1;
                        }
                    }
                }
            }
        }

        // Compute current & longest streaks across all recorded local dates.
        let (cur_streak, longest_streak) = compute_streaks(&all_active_dates, today_day_num);
        summary.current_streak_days = cur_streak;
        summary.longest_streak_days = longest_streak;

        // Build 364-day year heatmap oldest -> newest.
        let mut year_grid = Vec::with_capacity(364);
        let mut y_total = 0usize;
        let mut y_days = 0usize;
        let mut y_max = 0usize;
        for offset in (0..364).rev() {
            let d_str = format_days_ymd(today_day_num - offset);
            let cnt = year_day_counts.get(&d_str).copied().unwrap_or(0);
            y_total += cnt;
            if cnt > 0 {
                y_days += 1;
                y_max = y_max.max(cnt);
            }
            year_grid.push((d_str, cnt));
        }
        summary.year_grid = year_grid;
        summary.year_total_plays = y_total;
        summary.year_active_days = y_days;
        summary.year_max_day = y_max;

        // Query plays inside active range ordered newest -> oldest.
        let where_clause = match since_millis {
            Some(ms) => format!("WHERE played_at_millis >= {ms}"),
            None => String::new(),
        };
        let plays_sql = format!(
            "SELECT title, artist, album, duration_ms, played_at_millis,
                    strftime('%Y-%m-%d', played_at_millis / 1000, 'unixepoch', 'localtime'),
                    CAST(strftime('%w', played_at_millis / 1000, 'unixepoch', 'localtime') AS INTEGER),
                    CAST(strftime('%H', played_at_millis / 1000, 'unixepoch', 'localtime') AS INTEGER),
                    strftime('%H:%M', played_at_millis / 1000, 'unixepoch', 'localtime')
             FROM local_plays {where_clause}
             ORDER BY played_at_millis DESC, id DESC;"
        );

        #[derive(Default)]
        struct TrackAcc {
            title: String,
            artist: String,
            album: String,
            artwork_url: String,
            video_id: String,
            plays: usize,
            duration_ms: i64,
            last_ms: i64,
        }
        #[derive(Default)]
        struct ArtistAcc {
            name: String,
            artwork_url: String,
            plays: usize,
            tracks: HashSet<String>,
            duration_ms: i64,
            last_ms: i64,
        }
        #[derive(Default)]
        struct AlbumAcc {
            name: String,
            artist: String,
            artwork_url: String,
            plays: usize,
            tracks: HashSet<String>,
            duration_ms: i64,
            last_ms: i64,
        }
        #[derive(Default)]
        struct GenreAcc {
            name: String,
            plays: usize,
            duration_ms: i64,
            songs: HashSet<String>,
            artists: HashSet<String>,
        }

        let mut track_map: HashMap<String, TrackAcc> = HashMap::new();
        let mut artist_map: HashMap<String, ArtistAcc> = HashMap::new();
        let mut album_map: HashMap<String, AlbumAcc> = HashMap::new();
        let mut genre_map: HashMap<String, GenreAcc> = HashMap::new();
        let mut daily_map: HashMap<String, (usize, i64)> = HashMap::new();
        let mut hourly_counts = [0usize; 24];
        let mut clock_grid = [[0usize; 24]; 7];
        let mut active_day_set: HashSet<String> = HashSet::new();
        let mut play_timestamps: Vec<i64> = Vec::new();
        let mut recent_plays: Vec<LocalPlayEntry> = Vec::new();
        let mut min_ts_in_range: Option<i64> = None;

        if let Ok(mut stmt) = conn.prepare(&plays_sql) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, Option<i64>>(6)?,
                    r.get::<_, Option<i64>>(7)?,
                    r.get::<_, Option<String>>(8)?,
                ))
            }) {
                for (title, artist, album_raw, raw_dur, ts, date_opt, wday_opt, hr_opt, time_opt) in
                    rows.flatten()
                {
                    summary.total_plays += 1;
                    if raw_dur > 0 {
                        summary.total_duration_ms += raw_dur;
                    } else {
                        summary.unmeasured_plays += 1;
                    }
                    let eff_dur = if raw_dur > 0 { raw_dur } else { FALLBACK_TRACK_MS };
                    min_ts_in_range = Some(min_ts_in_range.map_or(ts, |m| m.min(ts)));
                    play_timestamps.push(ts);

                    let tkey = Self::match_cache_key(&title, &artist);
                    let cached_meta = track_art.get(&tkey);
                    let art_url = cached_meta
                        .map(|m| m.0.clone())
                        .or_else(|| {
                            split_artist_credits(&artist)
                                .into_iter()
                                .find_map(|s| artist_art.get(&s.to_lowercase()).cloned())
                        })
                        .unwrap_or_default();
                    let vid = cached_meta.map(|m| m.1.clone()).unwrap_or_default();
                    let album = if !album_raw.is_empty() {
                        album_raw
                    } else {
                        cached_meta.map(|m| m.2.clone()).unwrap_or_default()
                    };

                    if recent_plays.len() < 300 {
                        recent_plays.push(LocalPlayEntry {
                            title: title.clone(),
                            artist: artist.clone(),
                            album: album.clone(),
                            duration_ms: eff_dur,
                            played_at_millis: ts,
                            artwork_url: art_url.clone(),
                            date_label: date_opt.clone().unwrap_or_default(),
                            time_label: time_opt.unwrap_or_default(),
                        });
                    }

                    if let Some(d_str) = date_opt {
                        active_day_set.insert(d_str.clone());
                        let de = daily_map.entry(d_str).or_insert((0, 0));
                        de.0 += 1;
                        de.1 += eff_dur;
                    }
                    if let Some(hr) = hr_opt {
                        let h = (hr.rem_euclid(24)) as usize;
                        hourly_counts[h] += 1;
                        if let Some(w) = wday_opt {
                            // SQLite %w: 0=Sun..6=Sat -> Mon=0..Sun=6
                            let mon_idx = ((w + 6).rem_euclid(7)) as usize;
                            clock_grid[mon_idx][h] += 1;
                        }
                    }

                    // Track aggregate
                    let te = track_map.entry(tkey.clone()).or_insert_with(|| TrackAcc {
                        title: title.clone(),
                        artist: artist.clone(),
                        album: album.clone(),
                        artwork_url: art_url.clone(),
                        video_id: vid.clone(),
                        ..Default::default()
                    });
                    te.plays += 1;
                    te.duration_ms += eff_dur;
                    te.last_ms = te.last_ms.max(ts);
                    if te.artwork_url.is_empty() && !art_url.is_empty() {
                        te.artwork_url = art_url.clone();
                    }

                    // Artist aggregate (split collabs like LastWave)
                    for single in split_artist_credits(&artist) {
                        let akey = single.to_lowercase();
                        let a_art = artist_art
                            .get(&akey)
                            .cloned()
                            .unwrap_or_else(|| art_url.clone());
                        let ae = artist_map.entry(akey).or_insert_with(|| ArtistAcc {
                            name: single.clone(),
                            artwork_url: a_art.clone(),
                            ..Default::default()
                        });
                        ae.plays += 1;
                        ae.duration_ms += eff_dur;
                        ae.tracks.insert(tkey.clone());
                        ae.last_ms = ae.last_ms.max(ts);
                        if ae.artwork_url.is_empty() && !a_art.is_empty() {
                            ae.artwork_url = a_art;
                        }
                    }

                    // Album aggregate
                    if !album.is_empty() {
                        let al_key = format!("{}|{}", album.to_lowercase(), artist.to_lowercase());
                        let al_art = album_art
                            .get(&al_key)
                            .cloned()
                            .unwrap_or_else(|| art_url.clone());
                        let ale = album_map.entry(al_key).or_insert_with(|| AlbumAcc {
                            name: album.clone(),
                            artist: artist.clone(),
                            artwork_url: al_art.clone(),
                            ..Default::default()
                        });
                        ale.plays += 1;
                        ale.duration_ms += eff_dur;
                        ale.tracks.insert(tkey.clone());
                        ale.last_ms = ale.last_ms.max(ts);
                    }

                    // Genre inference from track/artist/album text & artist catalog hints
                    for g_name in classify_local_genres(&title, &artist, &album) {
                        let ge = genre_map.entry(g_name.clone()).or_insert_with(|| GenreAcc {
                            name: g_name,
                            ..Default::default()
                        });
                        ge.plays += 1;
                        ge.duration_ms += eff_dur;
                        ge.songs.insert(tkey.clone());
                        for single in split_artist_credits(&artist) {
                            ge.artists.insert(single);
                        }
                    }
                }
            }
        }

        // Convert totals to consistent measured+fallback ms when computing time KPIs.
        let total_effective_ms = summary.total_duration_ms
            + (summary.unmeasured_plays as i64) * FALLBACK_TRACK_MS;
        summary.total_duration_ms = total_effective_ms;

        summary.active_days = active_day_set.len();
        if let Some(min_ts) = min_ts_in_range {
            let span_days = ((Self::now_ms() - min_ts).max(0) / 86_400_000 + 1) as usize;
            summary.window_days = span_days.max(summary.active_days).max(1);
        } else {
            summary.window_days = summary.active_days.max(1);
        }

        // Sessions calculation (gap > 30 minutes starts a new session).
        play_timestamps.sort_unstable();
        let mut sessions = 0usize;
        let mut longest_sess = 0usize;
        let mut cur_sess = 0usize;
        let mut prev_ts: Option<i64> = None;
        for ts in play_timestamps {
            if let Some(p) = prev_ts {
                if ts - p > 30 * 60 * 1000 {
                    sessions += 1;
                    longest_sess = longest_sess.max(cur_sess);
                    cur_sess = 1;
                } else {
                    cur_sess += 1;
                }
            } else {
                sessions = 1;
                cur_sess = 1;
            }
            prev_ts = Some(ts);
        }
        longest_sess = longest_sess.max(cur_sess);
        summary.session_count = sessions;
        summary.longest_session_tracks = longest_sess;
        summary.avg_tracks_per_session = if sessions > 0 {
            summary.total_plays as f32 / sessions as f32
        } else {
            0.0
        };

        // Hourly & Peak Hour
        let mut peak_hr = 0u8;
        let mut peak_cnt = 0usize;
        for (h, &cnt) in hourly_counts.iter().enumerate() {
            if cnt > peak_cnt {
                peak_cnt = cnt;
                peak_hr = h as u8;
            }
        }
        summary.peak_hour = peak_hr;
        summary.hourly = hourly_counts
            .iter()
            .enumerate()
            .map(|(h, &c)| (h as u8, c))
            .collect();
        summary.clock_grid = clock_grid;

        // Build daily bars oldest -> newest up to 31 active/range days
        let mut daily_sorted: Vec<(String, usize, i64)> = daily_map
            .into_iter()
            .map(|(d, (c, ms))| (d, c, ms))
            .collect();
        daily_sorted.sort_by(|a, b| a.0.cmp(&b.0));
        summary.daily = daily_sorted.iter().map(|(d, c, _)| (d.clone(), *c)).collect();
        summary.daily_bars = daily_sorted;

        // Sort Tracks, Artists, Albums, Genres
        let mut tracks: Vec<TrackStatRow> = track_map
            .into_values()
            .map(|t| TrackStatRow {
                title: t.title,
                artist: t.artist,
                album: t.album,
                artwork_url: t.artwork_url,
                video_id: t.video_id,
                plays: t.plays,
                duration_ms: t.duration_ms,
                last_played_millis: t.last_ms,
            })
            .collect();
        tracks.sort_by(|a, b| b.plays.cmp(&a.plays).then(b.last_played_millis.cmp(&a.last_played_millis)));
        summary.unique_tracks = tracks.len();
        summary.top_tracks = tracks
            .iter()
            .take(100)
            .map(|t| (t.title.clone(), t.artist.clone(), t.plays))
            .collect();
        summary.top5_plays = tracks.iter().take(5).map(|t| t.plays).sum();
        summary.replay_pct = if summary.total_plays > 0 {
            ((summary.top5_plays * 100) / summary.total_plays).min(100)
        } else {
            0
        };
        tracks.truncate(200);
        summary.rich_tracks = tracks;

        let mut artists: Vec<ArtistStatRow> = artist_map
            .into_values()
            .map(|a| ArtistStatRow {
                name: a.name,
                artwork_url: a.artwork_url,
                plays: a.plays,
                track_count: a.tracks.len(),
                duration_ms: a.duration_ms,
                last_played_millis: a.last_ms,
            })
            .collect();
        artists.sort_by(|a, b| b.plays.cmp(&a.plays).then(b.last_played_millis.cmp(&a.last_played_millis)));
        summary.unique_artists = artists.len();
        summary.top_artists = artists
            .iter()
            .take(100)
            .map(|a| (a.name.clone(), a.plays))
            .collect();

        // Discovery: artists whose first-ever play landed in [discovery_cutoff..]
        let discovery_cutoff = since_millis.unwrap_or_else(|| Self::now_ms() - 30 * 86_400_000);
        let new_artists: Vec<ArtistStatRow> = artists
            .iter()
            .filter(|a| {
                artist_first_seen
                    .get(&a.name.to_lowercase())
                    .is_some_and(|&first| first >= discovery_cutoff)
            })
            .cloned()
            .collect();
        summary.new_artists_count = new_artists.len();
        summary.new_artists = new_artists.into_iter().take(24).collect();
        artists.truncate(200);
        summary.rich_artists = artists;

        let mut albums: Vec<AlbumStatRow> = album_map
            .into_values()
            .map(|a| AlbumAcc { ..a })
            .map(|a| AlbumStatRow {
                name: a.name,
                artist: a.artist,
                artwork_url: a.artwork_url,
                plays: a.plays,
                track_count: a.tracks.len(),
                duration_ms: a.duration_ms,
                last_played_millis: a.last_ms,
            })
            .collect();
        albums.sort_by(|a, b| b.plays.cmp(&a.plays).then(b.last_played_millis.cmp(&a.last_played_millis)));
        summary.unique_albums = albums.len();
        summary.top_albums = albums
            .iter()
            .take(100)
            .map(|a| (a.name.clone(), a.artist.clone(), a.plays))
            .collect();
        albums.truncate(200);
        summary.rich_albums = albums;

        let total_genre_plays: usize = genre_map.values().map(|g| g.plays).sum();
        let mut genres: Vec<GenreStatRow> = genre_map
            .into_values()
            .map(|g| {
                let mut artist_list: Vec<String> = g.artists.into_iter().collect();
                artist_list.sort();
                artist_list.truncate(4);
                let share_pct = if total_genre_plays > 0 {
                    ((g.plays * 100) / total_genre_plays).max(1)
                } else {
                    0
                };
                GenreStatRow {
                    name: g.name,
                    plays: g.plays,
                    duration_ms: g.duration_ms,
                    song_count: g.songs.len(),
                    share_pct,
                    artists: artist_list,
                }
            })
            .collect();
        genres.sort_by(|a, b| b.plays.cmp(&a.plays));
        genres.truncate(40);
        summary.rich_genres = genres;

        // Personality archetypes
        let explorer_pct = if summary.unique_artists > 0 {
            ((summary.new_artists_count * 100) / summary.unique_artists).min(100)
        } else {
            0
        };
        let variety_pct = if summary.total_plays > 0 {
            ((summary.unique_tracks * 100) / summary.total_plays).min(100)
        } else {
            0
        };
        let top5_artist_plays: usize = summary.rich_artists.iter().take(5).map(|a| a.plays).sum();
        let loyalist_pct = if summary.total_plays > 0 {
            ((top5_artist_plays * 100) / summary.total_plays).min(100)
        } else {
            0
        };
        let (rhythm_title, rhythm_pct, rhythm_sub) = {
            let early: usize = hourly_counts[5..11].iter().sum();
            let day: usize = hourly_counts[11..17].iter().sum();
            let eve: usize = hourly_counts[17..22].iter().sum();
            let night: usize = hourly_counts[22..24].iter().sum::<usize>()
                + hourly_counts[0..5].iter().sum::<usize>();
            let tot = summary.total_plays.max(1);
            let pairs = [
                ("Early bird", early, "before 11 AM"),
                ("Daytime listener", day, "11 AM–5 PM"),
                ("Evening listener", eve, "5 PM–10 PM"),
                ("Night owl", night, "after 10 PM"),
            ];
            let best = pairs.into_iter().max_by_key(|p| p.1).unwrap();
            let pct = (best.1 * 100) / tot;
            (
                best.0.to_string(),
                pct.min(100),
                format!("{pct}% of plays {desc}", desc = best.2),
            )
        };
        summary.personality = ListeningPersonality {
            explorer_pct,
            explorer_sub: format!(
                "{} of {} artists new to you",
                summary.new_artists_count, summary.unique_artists
            ),
            variety_pct,
            variety_sub: format!(
                "{} unique tracks across {} plays",
                summary.unique_tracks, summary.total_plays
            ),
            rhythm_title,
            rhythm_pct,
            rhythm_sub,
            loyalist_pct,
            loyalist_sub: format!("{loyalist_pct}% of plays go to top 5 artists"),
        };

        summary.recent_plays = recent_plays;
        summary
    }

    pub fn save_downloaded_track(&self, track: &DownloadedTrack) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO downloaded_tracks(
                track_key, title, artist, album, artwork_url, file_path,
                file_size_bytes, format_badge, duration_ms, bitrate_kbps,
                is_lossless, has_lyrics, lrc_file_path, downloaded_at_millis, tag_status
             ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)
             ON CONFLICT(track_key) DO UPDATE SET
                file_path = excluded.file_path,
                file_size_bytes = excluded.file_size_bytes,
                format_badge = excluded.format_badge,
                duration_ms = excluded.duration_ms,
                bitrate_kbps = excluded.bitrate_kbps,
                is_lossless = excluded.is_lossless,
                has_lyrics = excluded.has_lyrics,
                lrc_file_path = excluded.lrc_file_path,
                downloaded_at_millis = excluded.downloaded_at_millis,
                tag_status = excluded.tag_status;",
            params![
                track.track_key,
                track.title,
                track.artist,
                track.album,
                track.artwork_url,
                track.file_path,
                track.file_size_bytes as i64,
                track.format_badge,
                track.duration_ms as i64,
                track.bitrate_kbps as i64,
                if track.is_lossless { 1 } else { 0 },
                if track.has_lyrics { 1 } else { 0 },
                track.lrc_file_path,
                track.downloaded_at_millis,
                track.tag_status,
            ],
        )?;
        Ok(())
    }

    pub fn load_downloaded_tracks(&self) -> Vec<DownloadedTrack> {
        let conn = self.conn.lock();
        let Ok(mut stmt) = conn.prepare(
            "SELECT id, track_key, title, artist, album, artwork_url, file_path,
                    file_size_bytes, format_badge, duration_ms, bitrate_kbps,
                    is_lossless, has_lyrics, lrc_file_path, downloaded_at_millis, tag_status
             FROM downloaded_tracks ORDER BY downloaded_at_millis DESC;",
        ) else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map([], |r| {
            Ok(DownloadedTrack {
                id: r.get(0)?,
                track_key: r.get(1)?,
                title: r.get(2)?,
                artist: r.get(3)?,
                album: r.get(4)?,
                artwork_url: r.get(5)?,
                file_path: r.get(6)?,
                file_size_bytes: r.get::<_, i64>(7)?.max(0) as u64,
                format_badge: r.get(8)?,
                duration_ms: r.get::<_, i64>(9)?.max(0) as u64,
                bitrate_kbps: r.get::<_, i64>(10)?.max(0) as u32,
                is_lossless: r.get::<_, i64>(11)? != 0,
                has_lyrics: r.get::<_, i64>(12)? != 0,
                lrc_file_path: r.get(13)?,
                downloaded_at_millis: r.get(14)?,
                tag_status: r.get(15)?,
            })
        }) else {
            return Vec::new();
        };
        rows.filter_map(|r| r.ok()).collect()
    }

    pub fn cache_get(&self, key: &str) -> Option<(String, i64)> {
        let conn = self.conn.lock();
        let row: Option<(String, i64, i64)> = conn
            .query_row(
                "SELECT v, saved_at, hit_at FROM snapshot_cache WHERE k = ?1;",
                [key],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .ok()
            .flatten();
        if let Some((v, saved_at, hit_at)) = row {
            let now = Self::now_ms();
            if now.saturating_sub(hit_at) > 3_600_000 {
                let _ = conn.execute(
                    "UPDATE snapshot_cache SET hit_at = ?1 WHERE k = ?2;",
                    params![now, key],
                );
            }
            Some((v, saved_at))
        } else {
            None
        }
    }

    pub fn cache_put(&self, key: &str, group: &str, value: &str) {
        let now = Self::now_ms();
        let cap: i64 = match group {
            "home" => 12,
            "artist" => 150,
            "album" => 200,
            "playlist" => 100,
            "library" => 40,
            "lyrics" => 600,
            "lastfm" => 80,
            "genre" => 60,
            _ => 100,
        };
        let conn = self.conn.lock();
        let _ = conn.execute(
            "INSERT INTO snapshot_cache(k, grp, v, saved_at, hit_at)
             VALUES(?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(k) DO UPDATE SET grp = excluded.grp, v = excluded.v,
                 saved_at = excluded.saved_at, hit_at = excluded.hit_at;",
            params![key, group, value, now, now],
        );
        let _ = conn.execute(
            "DELETE FROM snapshot_cache WHERE grp = ?1 AND k NOT IN (
                SELECT k FROM snapshot_cache WHERE grp = ?1 ORDER BY hit_at DESC LIMIT ?2
            );",
            params![group, cap],
        );
    }

    pub fn load_exclusion_keys(&self) -> HashSet<String> {
        let conn = self.conn.lock();
        let Ok(mut stmt) = conn.prepare("SELECT track_key FROM recommendation_exclusions;") else {
            return HashSet::new();
        };
        let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) else {
            return HashSet::new();
        };
        rows.flatten().filter(|k| !k.is_empty()).collect()
    }

    pub fn load_exclusions(&self) -> Vec<(String, String, String)> {
        let conn = self.conn.lock();
        let Ok(mut stmt) = conn.prepare(
            "SELECT track_key, track_name, artist_name FROM recommendation_exclusions ORDER BY excluded_at_millis DESC;",
        ) else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))) else {
            return Vec::new();
        };
        rows.flatten().collect()
    }

    pub fn remove_exclusion(&self, track_key: &str) {
        let conn = self.conn.lock();
        let _ = conn.execute(
            "DELETE FROM recommendation_exclusions WHERE track_key = ?1;",
            [track_key],
        );
    }

    pub fn load_liked_tracks(&self) -> Vec<PlayableTrack> {
        let conn = self.conn.lock();
        let Ok(mut stmt) =
            conn.prepare("SELECT track_json FROM liked_tracks ORDER BY liked_at_millis DESC;")
        else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) else {
            return Vec::new();
        };
        rows.flatten()
            .filter_map(|json| serde_json::from_str::<PlayableTrack>(&json).ok())
            .collect()
    }

    pub fn load_liked_keys(&self) -> HashSet<String> {
        let conn = self.conn.lock();
        let Ok(mut stmt) = conn.prepare("SELECT track_key FROM liked_tracks;") else {
            return HashSet::new();
        };
        let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) else {
            return HashSet::new();
        };
        rows.flatten().collect()
    }

    pub fn toggle_liked(&self, track: &PlayableTrack) -> bool {
        let key = track.queue_key();
        let conn = self.conn.lock();
        let exists: bool = conn
            .query_row(
                "SELECT 1 FROM liked_tracks WHERE track_key = ?1;",
                [&key],
                |_| Ok(true),
            )
            .optional()
            .ok()
            .flatten()
            .unwrap_or(false);
        if exists {
            let _ = conn.execute("DELETE FROM liked_tracks WHERE track_key = ?1;", [&key]);
            false
        } else if let Ok(json) = serde_json::to_string(track) {
            let _ = conn.execute(
                "INSERT OR REPLACE INTO liked_tracks(track_key, track_json, liked_at_millis) VALUES(?1, ?2, ?3);",
                params![key, json, Self::now_ms()],
            );
            true
        } else {
            false
        }
    }

    pub fn snapshot_cache_stats(&self) -> (usize, usize) {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(LENGTH(v)), 0) FROM snapshot_cache;",
            [],
            |r| Ok((r.get::<_, i64>(0)? as usize, r.get::<_, i64>(1)? as usize)),
        )
        .unwrap_or((0, 0))
    }

    pub fn clear_snapshot_cache(&self) {
        let conn = self.conn.lock();
        let _ = conn.execute("DELETE FROM snapshot_cache;", []);
    }

    pub fn add_exclusion(&self, name: &str, artist: &str) {
        let key = format!("{}|{}", name.to_lowercase(), artist.to_lowercase());
        let conn = self.conn.lock();
        let _ = conn.execute(
            "INSERT OR REPLACE INTO recommendation_exclusions(
                track_key, excluded_at_millis, track_name, artist_name
             ) VALUES(?1, ?2, ?3, ?4);",
            params![key, Self::now_ms(), name, artist],
        );
    }

    pub fn save_stream_entry(&self, entry: &StreamCacheEntry) {
        let conn = self.conn.lock();
        let _ = conn.execute(
            "INSERT INTO stream_cache(
                video_id, client_profile, itag, url, headers_json, mime,
                bitrate_kbps, codec, expires_at_ms, cached_at_ms, auth_scope, watchtime_url
             ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)
             ON CONFLICT(video_id, client_profile, itag, auth_scope) DO UPDATE SET
                url = excluded.url, headers_json = excluded.headers_json,
                mime = excluded.mime, bitrate_kbps = excluded.bitrate_kbps,
                codec = excluded.codec, expires_at_ms = excluded.expires_at_ms,
                cached_at_ms = excluded.cached_at_ms, watchtime_url = excluded.watchtime_url;",
            params![
                entry.video_id,
                entry.client_profile,
                entry.itag,
                entry.url,
                entry.headers_json,
                entry.mime,
                entry.bitrate_kbps,
                entry.codec,
                entry.expires_at_ms,
                entry.cached_at_ms,
                entry.auth_scope,
                entry.watchtime_url,
            ],
        );
    }

    pub fn load_stream_entries(&self, video_id: &str) -> Vec<StreamCacheEntry> {
        let conn = self.conn.lock();
        let Ok(mut stmt) = conn.prepare(
            "SELECT video_id, client_profile, itag, url, headers_json, mime,
                    bitrate_kbps, codec, expires_at_ms, cached_at_ms, auth_scope, watchtime_url
             FROM stream_cache WHERE video_id = ?1 ORDER BY cached_at_ms DESC;",
        ) else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map([video_id], |r| {
            Ok(StreamCacheEntry {
                video_id: r.get(0)?,
                client_profile: r.get(1)?,
                itag: r.get(2)?,
                url: r.get(3)?,
                headers_json: r.get(4)?,
                mime: r.get(5)?,
                bitrate_kbps: r.get(6)?,
                codec: r.get(7)?,
                expires_at_ms: r.get(8)?,
                cached_at_ms: r.get(9)?,
                auth_scope: r.get(10)?,
                watchtime_url: r.get(11)?,
            })
        }) else {
            return Vec::new();
        };
        rows.flatten().collect()
    }

    pub fn delete_stream_entries(&self, video_id: &str) {
        let conn = self.conn.lock();
        let _ = conn.execute("DELETE FROM stream_cache WHERE video_id = ?1;", [video_id]);
    }

    pub fn enqueue_lb_listen(
        &self,
        title: &str,
        artist: &str,
        album: &str,
        duration_ms: u64,
        listened_at_sec: i64,
    ) {
        if title.trim().is_empty() || artist.trim().is_empty() {
            return;
        }
        let conn = self.conn.lock();
        let _ = conn.execute(
            "INSERT INTO pending_lb_listens(title, artist, album, duration_ms, listened_at_sec)
             VALUES(?1, ?2, ?3, ?4, ?5);",
            params![
                title.trim(),
                artist.trim(),
                album.trim(),
                duration_ms as i64,
                listened_at_sec
            ],
        );
    }

    pub fn load_pending_lb_listens(&self, limit: usize) -> Vec<PendingListen> {
        let conn = self.conn.lock();
        let Ok(mut stmt) = conn.prepare(
            "SELECT id, title, artist, album, duration_ms, listened_at_sec
             FROM pending_lb_listens
             ORDER BY listened_at_sec ASC, id ASC
             LIMIT ?1;",
        ) else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map([limit as i64], |r| {
            Ok(PendingListen {
                id: r.get(0)?,
                title: r.get(1)?,
                artist: r.get(2)?,
                album: r.get(3)?,
                duration_ms: r.get::<_, i64>(4)?.max(0) as u64,
                listened_at_sec: r.get(5)?,
            })
        }) else {
            return Vec::new();
        };
        rows.flatten().collect()
    }

    pub fn delete_lb_listens(&self, ids: &[i64]) {
        if ids.is_empty() {
            return;
        }
        let mut conn = self.conn.lock();
        let Ok(tx) = conn.transaction() else {
            return;
        };
        if let Ok(mut stmt) = tx.prepare("DELETE FROM pending_lb_listens WHERE id = ?1;") {
            for id in ids {
                let _ = stmt.execute([id]);
            }
        }
        let _ = tx.commit();
    }

    pub fn count_pending_lb_listens(&self) -> usize {
        let conn = self.conn.lock();
        conn.query_row("SELECT COUNT(*) FROM pending_lb_listens;", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap_or(0)
        .max(0) as usize
    }

    /// Checkpoint the WAL and ask SQLite to release unused page cache memory when idle.
    pub fn checkpoint_wal(&self) {
        let conn = self.conn.lock();
        let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); PRAGMA shrink_memory;");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn database_migrates_and_persists_playlists_and_stats() {
        let db = AppDatabase::in_memory().unwrap();
        let track = PlayableTrack {
            video_id: "dQw4w9WgXcQ".into(),
            ..PlayableTrack::new("Never Gonna Give You Up", "Rick Astley")
        };
        let pid = db
            .create_playlist("Favorites", "80s Classics", "custom", &[track.clone()])
            .unwrap();
        let playlists = db.load_saved_playlists();
        assert_eq!(playlists.len(), 1);
        assert_eq!(playlists[0].id, pid);
        assert_eq!(playlists[0].tracks[0].title, "Never Gonna Give You Up");

        db.record_local_play("Never Gonna Give You Up", "Rick Astley", "Whenever You Need Somebody", 213_000);
        let stats = db.get_local_stats_summary(None);
        assert_eq!(stats.total_plays, 1);
        assert_eq!(stats.unique_artists, 1);
        assert_eq!(stats.top_tracks[0].0, "Never Gonna Give You Up");
    }

    #[test]
    fn liked_tracks_exclusions_and_settings_sections() {
        let db = AppDatabase::in_memory().unwrap();
        let track = PlayableTrack {
            video_id: "vid123".into(),
            ..PlayableTrack::new("One More Time", "Daft Punk")
        };

        assert!(db.toggle_liked(&track));
        assert_eq!(db.load_liked_tracks().len(), 1);
        assert!(db.load_liked_keys().contains(&track.queue_key()));

        assert!(!db.toggle_liked(&track));
        assert!(db.load_liked_tracks().is_empty());

        db.add_exclusion("One More Time", "Daft Punk");
        let rows = db.load_exclusions();
        assert_eq!(rows.len(), 1);
        db.remove_exclusion(&rows[0].0);
        assert!(db.load_exclusions().is_empty());

        assert_eq!(crate::SettingsSection::ALL.len(), 12);
    }

    #[test]
    fn match_cache_batch_roundtrips_under_ttl() {
        let db = AppDatabase::in_memory().unwrap();
        let track = PlayableTrack {
            video_id: "yt999".into(),
            album: "Discovery".into(),
            duration_ms: 320_000,
            ..PlayableTrack::new("One More Time", "Daft Punk")
        };
        db.save_match_cache_batch(&[(
            "One More Time".into(),
            "Daft Punk".into(),
            track.clone(),
        )]);
        let hits = db.lookup_match_cache_batch(
            &[("one more time".into(), "daft punk".into())],
            60_000,
        );
        let key = AppDatabase::match_cache_key("One More Time", "Daft Punk");
        let cached = hits.get(&key).expect("cached match");
        assert_eq!(cached.video_id, "yt999");
        assert_eq!(cached.duration_ms, 320_000);
    }

    #[test]
    fn pending_lb_listens_queue_roundtrips() {
        let db = AppDatabase::in_memory().unwrap();
        db.enqueue_lb_listen("Midnight City", "M83", "Hurry Up, We're Dreaming", 243_000, 1_700_000_000);
        db.enqueue_lb_listen("Intro", "The xx", "xx", 127_000, 1_700_000_120);
        assert_eq!(db.count_pending_lb_listens(), 2);

        let batch = db.load_pending_lb_listens(10);
        assert_eq!(batch.len(), 2);
        assert_eq!(batch[0].title, "Midnight City");
        assert_eq!(batch[1].artist, "The xx");

        db.delete_lb_listens(&[batch[0].id]);
        assert_eq!(db.count_pending_lb_listens(), 1);
        let remaining = db.load_pending_lb_listens(10);
        assert_eq!(remaining[0].title, "Intro");
    }

    #[test]
    fn stats_summary_computes_sessions_streaks_clock_and_genres() {
        let db = AppDatabase::in_memory().unwrap();
        db.record_local_play("About You", "The 1975", "Being Funny", 327_000);
        db.record_local_play("Midnight City (Indie Rock Mix)", "M83", "Hurry Up", 243_000);
        let s = db.get_local_stats_summary_for_range(StatsTimeRange::Today);
        assert_eq!(s.total_plays, 2);
        assert_eq!(s.current_streak_days, 1);
        assert_eq!(s.session_count, 1);
        assert_eq!(s.rich_tracks.len(), 2);
        assert!(!s.rich_genres.is_empty());
        assert_eq!(s.year_grid.len(), 364);
    }
}

fn parse_ymd_days(ymd: &str) -> Option<i64> {
    let mut parts = ymd.split('-');
    let y: i64 = parts.next()?.parse().ok()?;
    let m: i64 = parts.next()?.parse().ok()?;
    let d: i64 = parts.next()?.parse().ok()?;
    Some(days_from_civil(y, m, d))
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = y - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn format_days_ymd(z: i64) -> String {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    format!("{year:04}-{m:02}-{d:02}")
}

fn compute_streaks(dates: &HashSet<i64>, today: i64) -> (usize, usize) {
    if dates.is_empty() {
        return (0, 0);
    }
    let mut sorted: Vec<i64> = dates.iter().copied().collect();
    sorted.sort_unstable();
    let mut longest = 1usize;
    let mut run = 1usize;
    for w in sorted.windows(2) {
        if w[1] == w[0] + 1 {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 1;
        }
    }
    let mut cur = 0usize;
    let mut cursor = if dates.contains(&today) {
        today
    } else {
        today - 1
    };
    while dates.contains(&cursor) {
        cur += 1;
        cursor -= 1;
    }
    (cur, longest)
}

fn classify_local_genres(title: &str, artist: &str, album: &str) -> Vec<String> {
    let blob = format!("{title} {artist} {album}").to_lowercase();
    let kw_table: &[(&str, &[&str])] = &[
        ("Alternative", &["alternative", "alt rock", "alt-rock", "grunge"]),
        ("Indie Rock", &["indie", "shoegaze", "dream pop", "post-punk", "synthpop"]),
        ("Pop", &["pop", "k-pop", "kpop", "synth-pop"]),
        ("Hip-Hop", &["hip hop", "hip-hop", "hiphop", "rap", "trap", "drill"]),
        ("R&B/Soul", &["r&b", "rnb", "soul", "funk", "neo-soul"]),
        ("Pop Latino", &["latin", "latino", "reggaeton", "salsa", "bachata"]),
        ("Bollywood", &["bollywood", "arijit", "pritam", "hindi", "film", "ost"]),
        ("Electronic", &["electronic", "edm", "house", "techno", "trance", "dubstep", "synthwave"]),
        ("Rock", &["rock", "metal", "punk", "classic rock"]),
        ("Lo-fi", &["lofi", "lo-fi", "chillhop", "beats"]),
        ("Jazz", &["jazz", "bebop", "bossa"]),
        ("Soundtrack", &["soundtrack", "score", "ost", "theme"]),
        ("Classical", &["classical", "orchestra", "symphony", "piano", "sonata"]),
        ("Country", &["country", "americana", "bluegrass"]),
        ("Folk", &["folk", "acoustic", "unplugged"]),
    ];
    let mut out = Vec::new();
    for (label, needles) in kw_table {
        if needles.iter().any(|n| blob.contains(n)) {
            out.push((*label).to_string());
        }
    }
    // Lightweight primary artist style fallback so Top Genres is informative offline too.
    if out.is_empty() {
        let a_low = artist.to_lowercase();
        let artist_hints: &[(&[&str], &str)] = &[
            (&["the 1975", "tame impala", "arctic monkeys", "the neighbourhood", "cig", "cigarettes after sex", "coldplay", "radiohead", "lana del rey"], "Alternative"),
            (&["ariana grande", "taylor swift", "dua lipa", "billie eilish", "justin bieber", "sabrina carpenter", "olivia rodrigo"], "Pop"),
            (&["the weeknd", "frank ocean", "sza", "daniel caesar", "giveon", "partynextdoor", "chase atlantic"], "R&B/Soul"),
            (&["drake", "kendrick lamar", "kanye west", "ye", "travis scott", "playboi carti", "j. cole", "metro boomin", "future"], "Hip-Hop"),
            (&["daft punk", "fred again", "justice", "skrillex", "kaytranada", "flume", "m83"], "Electronic"),
            (&["bad bunny", "luis fonsi", "karol g", "feid", "rauw alejandro"], "Pop Latino"),
            (&["arijit singh", "pritam", "atf", "atif aslam", "shreya ghoshal", "a.r. rahman", "anirudh"], "Bollywood"),
            (&["beabadoobee", "clairo", "mac demarco", "men i trust", "beach house", "mitski"], "Indie Rock"),
        ];
        for (names, genre) in artist_hints {
            if names.iter().any(|n| a_low.contains(n)) {
                out.push((*genre).to_string());
                break;
            }
        }
    }
    if out.is_empty() && !artist.trim().is_empty() {
        out.push("General / Eclectic".to_string());
    }
    out
}
