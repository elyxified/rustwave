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
    pub total_plays: usize,
    pub total_duration_ms: i64,
    pub unmeasured_plays: usize,
    pub unique_artists: usize,
    pub unique_tracks: usize,
    pub top_artists: Vec<(String, usize)>,
    pub top_tracks: Vec<(String, String, usize)>,
    pub top_albums: Vec<(String, String, usize)>,
    pub hourly: Vec<(u8, usize)>,
    pub daily: Vec<(String, usize)>,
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
             PRAGMA cache_size=-2000;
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
            "SELECT title, artist, album, duration_ms, played_at_millis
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
            })
        }) else {
            return Vec::new();
        };
        rows.filter_map(|r| r.ok()).collect()
    }

    pub fn get_local_stats_summary(&self, since_millis: Option<i64>) -> LocalStatsSummary {
        let conn = self.conn.lock();
        let mut summary = LocalStatsSummary::default();
        let where_clause = match since_millis {
            Some(ms) => format!("WHERE played_at_millis >= {ms}"),
            None => String::new(),
        };

        let total_sql = format!(
            "SELECT COUNT(*),
                    COALESCE(SUM(CASE WHEN duration_ms > 0 THEN duration_ms ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN duration_ms <= 0 THEN 1 ELSE 0 END), 0)
             FROM local_plays {where_clause};"
        );
        if let Ok((cnt, dur_ms, unm)) = conn.query_row(&total_sql, [], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?))
        }) {
            summary.total_plays = cnt.max(0) as usize;
            summary.total_duration_ms = dur_ms;
            summary.unmeasured_plays = unm.max(0) as usize;
        }

        let unique_sql = format!(
            "SELECT COUNT(DISTINCT lower(title || '|' || artist)) FROM local_plays {where_clause};"
        );
        if let Ok(u) = conn.query_row(&unique_sql, [], |r| r.get::<_, i64>(0)) {
            summary.unique_tracks = u.max(0) as usize;
        }

        let artist_sql = format!(
            "SELECT artist, COUNT(*) FROM local_plays {where_clause} GROUP BY artist;"
        );
        let mut artist_counts: HashMap<String, usize> = HashMap::new();
        if let Ok(mut stmt) = conn.prepare(&artist_sql) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
            }) {
                for row in rows.flatten() {
                    let cnt = row.1.max(0) as usize;
                    for single in split_artist_credits(&row.0) {
                        *artist_counts.entry(single).or_default() += cnt;
                    }
                }
            }
        }
        summary.unique_artists = artist_counts.len();
        let mut sorted_artists: Vec<(String, usize)> = artist_counts.into_iter().collect();
        sorted_artists.sort_by(|a, b| b.1.cmp(&a.1));
        sorted_artists.truncate(100);
        summary.top_artists = sorted_artists;

        let tracks_sql = format!(
            "SELECT title, artist, COUNT(*) as cnt FROM local_plays {where_clause}
             GROUP BY lower(title || '|' || artist) ORDER BY cnt DESC LIMIT 100;"
        );
        if let Ok(mut stmt) = conn.prepare(&tracks_sql) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?.max(0) as usize,
                ))
            }) {
                summary.top_tracks = rows.flatten().collect();
            }
        }

        let album_where = if where_clause.is_empty() {
            "WHERE album != ''".to_string()
        } else {
            format!("{where_clause} AND album != ''")
        };
        let albums_sql = format!(
            "SELECT album, artist, COUNT(*) as cnt FROM local_plays {album_where}
             GROUP BY lower(album || '|' || artist) ORDER BY cnt DESC LIMIT 100;"
        );
        if let Ok(mut stmt) = conn.prepare(&albums_sql) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?.max(0) as usize,
                ))
            }) {
                summary.top_albums = rows.flatten().collect();
            }
        }

        let hourly_sql = format!(
            "SELECT strftime('%H', played_at_millis / 1000, 'unixepoch', 'localtime') as hr,
                    COUNT(*)
             FROM local_plays {where_clause} GROUP BY hr ORDER BY hr ASC;"
        );
        let mut hourly_map: HashMap<u8, usize> = (0..24).map(|h| (h, 0)).collect();
        if let Ok(mut stmt) = conn.prepare(&hourly_sql) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok((r.get::<_, Option<String>>(0)?, r.get::<_, i64>(1)?))
            }) {
                for (hr_opt, cnt) in rows.flatten() {
                    if let Some(hr) = hr_opt.and_then(|s| s.parse::<u8>().ok()) {
                        hourly_map.insert(hr, cnt.max(0) as usize);
                    }
                }
            }
        }
        summary.hourly = (0..24).map(|h| (h, hourly_map[&h])).collect();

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
}
