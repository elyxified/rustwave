use anyhow::{Context, Result, anyhow};
use reqwest::{Client, Url};
use serde_json::{Value, json};

use lastwave_core::{AppDatabase, PendingListen, PlayableTrack};

pub const LISTENBRAINZ_DEFAULT_SERVER: &str = "https://api.listenbrainz.org";
const SUBMISSION_CLIENT: &str = "RustWave";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ListenBrainzRange {
    #[default]
    Week,
    Month,
    Year,
    AllTime,
}

impl ListenBrainzRange {
    pub const ALL: [Self; 4] = [Self::Week, Self::Month, Self::Year, Self::AllTime];

    pub fn as_api_str(self) -> &'static str {
        match self {
            Self::Week => "week",
            Self::Month => "month",
            Self::Year => "year",
            Self::AllTime => "all_time",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Week => "This Week",
            Self::Month => "This Month",
            Self::Year => "This Year",
            Self::AllTime => "All Time",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubmitOutcome {
    Accepted,
    RejectedPermanent,
    RetryableError,
}

#[derive(Debug, Clone)]
pub struct ListenBrainzRecentItem {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub artwork_url: String,
    pub listened_at_sec: i64,
}

impl ListenBrainzRecentItem {
    pub fn to_playable_track(&self) -> PlayableTrack {
        PlayableTrack {
            album: self.album.clone(),
            artwork_url: self.artwork_url.clone(),
            ..PlayableTrack::new(self.title.clone(), self.artist.clone())
        }
    }
}

#[derive(Debug, Clone)]
pub struct ListenBrainzTopTrack {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub artwork_url: String,
    pub listen_count: usize,
}

impl ListenBrainzTopTrack {
    pub fn to_playable_track(&self) -> PlayableTrack {
        PlayableTrack {
            album: self.album.clone(),
            artwork_url: self.artwork_url.clone(),
            ..PlayableTrack::new(self.title.clone(), self.artist.clone())
        }
    }
}

#[derive(Debug, Clone)]
pub struct ListenBrainzTopArtist {
    pub name: String,
    pub listen_count: usize,
}

#[derive(Debug, Clone)]
pub struct ListenBrainzTopRelease {
    pub title: String,
    pub artist: String,
    pub artwork_url: String,
    pub listen_count: usize,
}

#[derive(Debug, Clone, Default)]
pub struct ListenBrainzStats {
    pub total_listens: usize,
    pub total_artists: usize,
    pub total_tracks: usize,
    pub total_releases: usize,
    pub recent: Vec<ListenBrainzRecentItem>,
    pub top_tracks: Vec<ListenBrainzTopTrack>,
    pub top_artists: Vec<ListenBrainzTopArtist>,
    pub top_releases: Vec<ListenBrainzTopRelease>,
}

#[derive(Debug, Clone)]
pub struct ListenBrainzPlaylistSummary {
    pub mbid: String,
    pub title: String,
    pub creator: String,
    pub annotation: String,
    pub track_count: usize,
}

/// Strips optional `Token` / `Bearer` prefixes and surrounding quotes from a ListenBrainz token.
pub fn clean_lb_token(raw: &str) -> String {
    let mut t = raw.trim();
    let lower = t.to_ascii_lowercase();
    if lower.starts_with("token ") {
        t = t[6..].trim();
    } else if lower.starts_with("bearer ") {
        t = t[7..].trim();
    }
    t.trim_matches(|c| c == '"' || c == '\'').trim().to_string()
}

/// Normalizes a ListenBrainz, Maloja, or Koito base server URL.
pub fn normalize_lb_server(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return LISTENBRAINZ_DEFAULT_SERVER.to_string();
    }
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        return trimmed.to_string();
    }
    let lower = trimmed.to_ascii_lowercase();
    let local = lower.starts_with("localhost")
        || lower.starts_with("127.")
        || lower.starts_with("10.")
        || lower.starts_with("192.168.");
    format!("{}://{trimmed}", if local { "http" } else { "https" })
}

pub fn user_profile_url(raw_server: &str, username: &str) -> String {
    let base = normalize_lb_server(raw_server);
    let site = if base == LISTENBRAINZ_DEFAULT_SERVER {
        "https://listenbrainz.org".to_string()
    } else {
        base
    };
    if let Ok(mut u) = Url::parse(&site) {
        if let Ok(mut segs) = u.path_segments_mut() {
            segs.push("user").push(username.trim());
        }
        return format!("{}/", u.as_str().trim_end_matches('/'));
    }
    format!("{site}/user/{}/", username.trim())
}

fn build_api_url(base: &str, segments: &[&str]) -> Result<Url> {
    let mut url = Url::parse(base).with_context(|| format!("invalid server URL: {base}"))?;
    {
        let mut path = url
            .path_segments_mut()
            .map_err(|_| anyhow!("server URL cannot be a base"))?;
        path.pop_if_empty();
        for seg in segments {
            path.push(seg);
        }
    }
    Ok(url)
}

fn caa_thumb(map: &Value) -> String {
    let rel = map
        .get("caa_release_mbid")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if rel.is_empty() {
        return String::new();
    }
    let caa_id = map
        .get("caa_id")
        .and_then(|v| {
            v.as_str()
                .map(|s| s.to_string())
                .or_else(|| v.as_u64().map(|n| n.to_string()))
        })
        .unwrap_or_default();
    if !caa_id.is_empty() {
        format!("https://coverartarchive.org/release/{rel}/{caa_id}-250.jpg")
    } else {
        format!("https://coverartarchive.org/release/{rel}/front-250")
    }
}

fn json_usize(v: Option<&Value>) -> usize {
    match v {
        Some(Value::Number(n)) => n.as_u64().unwrap_or(0) as usize,
        Some(Value::String(s)) => s.trim().parse::<usize>().unwrap_or(0),
        _ => 0,
    }
}

fn json_i64(v: Option<&Value>) -> i64 {
    match v {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse::<i64>().unwrap_or(0),
        _ => 0,
    }
}

fn track_metadata_json(artist: &str, track: &str, album: &str, duration_ms: u64) -> Value {
    let mut additional = serde_json::Map::new();
    additional.insert("media_player".into(), json!(SUBMISSION_CLIENT));
    additional.insert("submission_client".into(), json!(SUBMISSION_CLIENT));
    additional.insert(
        "submission_client_version".into(),
        json!(env!("CARGO_PKG_VERSION")),
    );
    if duration_ms > 0 {
        additional.insert("duration_ms".into(), json!(duration_ms));
    }

    let mut meta = serde_json::Map::new();
    meta.insert("artist_name".into(), json!(artist.trim()));
    meta.insert("track_name".into(), json!(track.trim()));
    if !album.trim().is_empty() {
        meta.insert("release_name".into(), json!(album.trim()));
    }
    meta.insert("additional_info".into(), Value::Object(additional));
    Value::Object(meta)
}

#[derive(Clone)]
pub struct ListenBrainzClient {
    http: Client,
}

impl Default for ListenBrainzClient {
    fn default() -> Self {
        Self::new()
    }
}

impl ListenBrainzClient {
    pub fn new() -> Self {
        Self {
            http: lastwave_core::shared_http_client().clone(),
        }
    }

    async fn get_json(&self, url: Url, token: &str, query: &[(&str, &str)]) -> Option<Value> {
        let mut req = self.http.get(url);
        let cleaned = clean_lb_token(token);
        if !cleaned.is_empty() {
            req = req.header("Authorization", format!("Token {cleaned}"));
        }
        if !query.is_empty() {
            req = req.query(query);
        }
        let resp = req.send().await.ok()?;
        let status = resp.status();
        if !status.is_success() || status.as_u16() == 204 {
            return None;
        }
        resp.json::<Value>().await.ok()
    }

    /// Verifies a ListenBrainz / Maloja / Koito user token via `GET /1/validate-token`.
    pub async fn validate_token(&self, raw_token: &str, raw_server: &str) -> Result<String> {
        let token = clean_lb_token(raw_token);
        if token.is_empty() {
            return Err(anyhow!("Paste your ListenBrainz user token."));
        }
        let base = normalize_lb_server(raw_server);
        let url = build_api_url(&base, &["1", "validate-token"])?;
        let resp = self
            .http
            .get(url)
            .header("Authorization", format!("Token {token}"))
            .send()
            .await
            .with_context(|| format!("could not reach {base}"))?;
        let status = resp.status();
        let body: Value = resp.json().await.unwrap_or(Value::Null);
        if status.is_success() && body.get("valid").and_then(Value::as_bool) == Some(true) {
            let user = body
                .get("user_name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            return Ok(user);
        }
        let msg = body
            .get("message")
            .and_then(Value::as_str)
            .or_else(|| body.get("error").and_then(Value::as_str))
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("Token rejected (HTTP {})", status.as_u16()));
        Err(anyhow!(msg))
    }

    pub async fn update_now_playing(
        &self,
        raw_token: &str,
        raw_server: &str,
        artist: &str,
        track: &str,
        album: &str,
        duration_ms: u64,
    ) -> Result<()> {
        let token = clean_lb_token(raw_token);
        if token.is_empty() || artist.trim().is_empty() || track.trim().is_empty() {
            return Ok(());
        }
        let base = normalize_lb_server(raw_server);
        let url = build_api_url(&base, &["1", "submit-listens"])?;
        let body = json!({
            "listen_type": "playing_now",
            "payload": [
                {
                    "track_metadata": track_metadata_json(artist, track, album, duration_ms),
                }
            ]
        });
        let resp = self
            .http
            .post(url)
            .header("Authorization", format!("Token {token}"))
            .json(&body)
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(anyhow!(
                "ListenBrainz playing_now failed (HTTP {})",
                resp.status().as_u16()
            ));
        }
        Ok(())
    }

    pub async fn scrobble(
        &self,
        raw_token: &str,
        raw_server: &str,
        artist: &str,
        track: &str,
        album: &str,
        listened_at_sec: i64,
        duration_ms: u64,
    ) -> SubmitOutcome {
        let token = clean_lb_token(raw_token);
        if token.is_empty() || artist.trim().is_empty() || track.trim().is_empty() {
            return SubmitOutcome::RejectedPermanent;
        }
        let base = normalize_lb_server(raw_server);
        let Ok(url) = build_api_url(&base, &["1", "submit-listens"]) else {
            return SubmitOutcome::RejectedPermanent;
        };
        let body = json!({
            "listen_type": "single",
            "payload": [
                {
                    "listened_at": listened_at_sec,
                    "track_metadata": track_metadata_json(artist, track, album, duration_ms),
                }
            ]
        });
        let Ok(resp) = self
            .http
            .post(url)
            .header("Authorization", format!("Token {token}"))
            .json(&body)
            .send()
            .await
        else {
            return SubmitOutcome::RetryableError;
        };
        let code = resp.status().as_u16();
        if (200..300).contains(&code) {
            SubmitOutcome::Accepted
        } else if code == 400 || code == 422 {
            SubmitOutcome::RejectedPermanent
        } else {
            SubmitOutcome::RetryableError
        }
    }

    pub async fn submit_import_batch(
        &self,
        raw_token: &str,
        raw_server: &str,
        items: &[PendingListen],
    ) -> SubmitOutcome {
        let token = clean_lb_token(raw_token);
        if token.is_empty() || items.is_empty() {
            return SubmitOutcome::RejectedPermanent;
        }
        let base = normalize_lb_server(raw_server);
        let Ok(url) = build_api_url(&base, &["1", "submit-listens"]) else {
            return SubmitOutcome::RejectedPermanent;
        };
        let payload: Vec<Value> = items
            .iter()
            .map(|item| {
                json!({
                    "listened_at": item.listened_at_sec,
                    "track_metadata": track_metadata_json(
                        &item.artist,
                        &item.title,
                        &item.album,
                        item.duration_ms,
                    ),
                })
            })
            .collect();
        let body = json!({
            "listen_type": "import",
            "payload": payload,
        });
        let Ok(resp) = self
            .http
            .post(url)
            .header("Authorization", format!("Token {token}"))
            .json(&body)
            .send()
            .await
        else {
            return SubmitOutcome::RetryableError;
        };
        let code = resp.status().as_u16();
        if (200..300).contains(&code) {
            SubmitOutcome::Accepted
        } else if code == 400 || code == 422 {
            SubmitOutcome::RejectedPermanent
        } else {
            SubmitOutcome::RetryableError
        }
    }

    /// Resolves `recording_mbid` and submits ListenBrainz recording feedback (`1` = love, `0` = clear).
    pub async fn love_track(
        &self,
        raw_token: &str,
        raw_server: &str,
        artist: &str,
        track: &str,
        loved: bool,
    ) -> Result<bool> {
        let token = clean_lb_token(raw_token);
        if token.is_empty() || artist.trim().is_empty() || track.trim().is_empty() {
            return Ok(false);
        }
        let base = normalize_lb_server(raw_server);
        let lookup_url = build_api_url(&base, &["1", "metadata", "lookup"])?;
        let Some(lookup) = self
            .get_json(
                lookup_url,
                &token,
                &[
                    ("artist_name", artist.trim()),
                    ("recording_name", track.trim()),
                ],
            )
            .await
        else {
            return Ok(false);
        };
        let mbid = lookup
            .get("recording_mbid")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if mbid.is_empty() {
            return Ok(false);
        }
        let fb_url = build_api_url(&base, &["1", "feedback", "recording-feedback"])?;
        let resp = self
            .http
            .post(fb_url)
            .header("Authorization", format!("Token {token}"))
            .json(&json!({
                "recording_mbid": mbid,
                "score": if loved { 1 } else { 0 },
            }))
            .send()
            .await?;
        Ok(resp.status().is_success())
    }

    pub async fn fetch_profile_stats(
        &self,
        raw_token: &str,
        raw_server: &str,
        username: &str,
        range: ListenBrainzRange,
    ) -> Result<ListenBrainzStats> {
        let user = username.trim();
        if user.is_empty() {
            return Err(anyhow!("ListenBrainz username is missing."));
        }
        let base = normalize_lb_server(raw_server);
        let u_count = build_api_url(&base, &["1", "user", user, "listen-count"])?;
        let u_recent = build_api_url(&base, &["1", "user", user, "listens"])?;
        let u_tracks = build_api_url(&base, &["1", "stats", "user", user, "recordings"])?;
        let u_artists = build_api_url(&base, &["1", "stats", "user", user, "artists"])?;
        let u_releases = build_api_url(&base, &["1", "stats", "user", user, "releases"])?;
        let r = range.as_api_str();
        let q_stats = [("range", r), ("count", "10")];

        let (count_res, recent_res, tracks_res, artists_res, releases_res) = tokio::join!(
            self.get_json(u_count, raw_token, &[]),
            self.get_json(u_recent, raw_token, &[("count", "15")]),
            self.get_json(u_tracks, raw_token, &q_stats),
            self.get_json(u_artists, raw_token, &q_stats),
            self.get_json(u_releases, raw_token, &q_stats),
        );

        Ok(parse_stats_responses(
            count_res.as_ref(),
            recent_res.as_ref(),
            tracks_res.as_ref(),
            artists_res.as_ref(),
            releases_res.as_ref(),
        ))
    }

    pub async fn fetch_playlists(
        &self,
        raw_token: &str,
        raw_server: &str,
        username: &str,
    ) -> Result<Vec<ListenBrainzPlaylistSummary>> {
        let user = username.trim();
        if user.is_empty() {
            return Ok(Vec::new());
        }
        let base = normalize_lb_server(raw_server);
        let u_created = build_api_url(&base, &["1", "user", user, "playlists", "createdfor"])?;
        let u_owned = build_api_url(&base, &["1", "user", user, "playlists"])?;
        let (created_res, owned_res) = tokio::join!(
            self.get_json(u_created, raw_token, &[("count", "20")]),
            self.get_json(u_owned, raw_token, &[("count", "30")]),
        );

        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for doc in [created_res, owned_res].into_iter().flatten() {
            for item in parse_playlist_list(&doc) {
                if seen.insert(item.mbid.clone()) {
                    out.push(item);
                }
            }
        }
        Ok(out)
    }

    pub async fn import_playlist_to_db(
        &self,
        raw_token: &str,
        raw_server: &str,
        playlist_mbid: &str,
        db: &AppDatabase,
    ) -> Result<(String, usize)> {
        let mbid = playlist_mbid.trim();
        if mbid.is_empty() {
            return Err(anyhow!("Playlist MBID is empty."));
        }
        let base = normalize_lb_server(raw_server);
        let url = build_api_url(&base, &["1", "playlist", mbid])?;
        let root = self
            .get_json(url, raw_token, &[])
            .await
            .ok_or_else(|| anyhow!("Failed to load ListenBrainz playlist {mbid}"))?;

        let (title, creator, tracks) = parse_jspf_playlist(&root);
        if tracks.is_empty() {
            return Err(anyhow!("ListenBrainz playlist had no playable tracks."));
        }
        let title_out = if title.is_empty() {
            "ListenBrainz Playlist".to_string()
        } else {
            title
        };
        let subtitle = if creator.is_empty() {
            format!("ListenBrainz · {} tracks", tracks.len())
        } else {
            format!("ListenBrainz by {creator} · {} tracks", tracks.len())
        };
        let count = tracks.len();
        db.create_playlist(&title_out, &subtitle, "listenbrainz", &tracks)?;
        Ok((title_out, count))
    }
}

fn parse_stats_responses(
    count_res: Option<&Value>,
    recent_res: Option<&Value>,
    tracks_res: Option<&Value>,
    artists_res: Option<&Value>,
    releases_res: Option<&Value>,
) -> ListenBrainzStats {
    let mut stats = ListenBrainzStats::default();
    if let Some(p) = count_res.and_then(|v| v.get("payload")) {
        stats.total_listens = json_usize(p.get("count"));
    }

    if let Some(listens) = recent_res
        .and_then(|v| v.get("payload"))
        .and_then(|p| p.get("listens"))
        .and_then(Value::as_array)
    {
        for item in listens {
            let Some(meta) = item.get("track_metadata") else {
                continue;
            };
            let title = meta
                .get("track_name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if title.is_empty() {
                continue;
            }
            let artist = meta
                .get("artist_name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            let album = meta
                .get("release_name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            let artwork_url = meta
                .get("mbid_mapping")
                .map(caa_thumb)
                .unwrap_or_default();
            stats.recent.push(ListenBrainzRecentItem {
                title: title.to_string(),
                artist: artist.to_string(),
                album: album.to_string(),
                artwork_url,
                listened_at_sec: json_i64(item.get("listened_at")),
            });
        }
    }

    if let Some(p) = tracks_res.and_then(|v| v.get("payload")) {
        stats.total_tracks = json_usize(
            p.get("total_recording_count")
                .or_else(|| p.get("total_recordings_count")),
        );
        if let Some(recs) = p.get("recordings").and_then(Value::as_array) {
            for r in recs {
                let title = r
                    .get("track_name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                if title.is_empty() {
                    continue;
                }
                let artist = r
                    .get("artist_name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                let album = r
                    .get("release_name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                stats.top_tracks.push(ListenBrainzTopTrack {
                    title: title.to_string(),
                    artist: artist.to_string(),
                    album: album.to_string(),
                    artwork_url: caa_thumb(r),
                    listen_count: json_usize(r.get("listen_count")),
                });
            }
        }
    }

    if let Some(p) = artists_res.and_then(|v| v.get("payload")) {
        stats.total_artists = json_usize(p.get("total_artist_count"));
        if let Some(artists) = p.get("artists").and_then(Value::as_array) {
            for a in artists {
                let name = a
                    .get("artist_name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                if name.is_empty() {
                    continue;
                }
                stats.top_artists.push(ListenBrainzTopArtist {
                    name: name.to_string(),
                    listen_count: json_usize(a.get("listen_count")),
                });
            }
        }
    }

    if let Some(p) = releases_res.and_then(|v| v.get("payload")) {
        stats.total_releases = json_usize(p.get("total_release_count"));
        if let Some(releases) = p.get("releases").and_then(Value::as_array) {
            for r in releases {
                let title = r
                    .get("release_name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                if title.is_empty() {
                    continue;
                }
                let artist = r
                    .get("artist_name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                stats.top_releases.push(ListenBrainzTopRelease {
                    title: title.to_string(),
                    artist: artist.to_string(),
                    artwork_url: caa_thumb(r),
                    listen_count: json_usize(r.get("listen_count")),
                });
            }
        }
    }

    stats
}

fn extract_playlist_mbid(identifier: &str) -> String {
    identifier
        .trim()
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or("")
        .trim()
        .to_string()
}

fn strip_html_tags(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_tag = false;
    for ch in raw.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn parse_playlist_list(root: &Value) -> Vec<ListenBrainzPlaylistSummary> {
    let Some(arr) = root.get("playlists").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for wrapper in arr {
        let pl = wrapper.get("playlist").unwrap_or(wrapper);
        let mbid = extract_playlist_mbid(
            pl.get("identifier")
                .and_then(Value::as_str)
                .unwrap_or(""),
        );
        let title = pl
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if mbid.is_empty() || title.is_empty() {
            continue;
        }
        let creator = pl
            .get("creator")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let annotation = strip_html_tags(
            pl.get("annotation")
                .and_then(Value::as_str)
                .unwrap_or(""),
        );
        let track_count = pl
            .get("track")
            .and_then(Value::as_array)
            .map(|t| t.len())
            .unwrap_or(0);
        out.push(ListenBrainzPlaylistSummary {
            mbid,
            title: title.to_string(),
            creator,
            annotation,
            track_count,
        });
    }
    out
}

fn parse_jspf_playlist(root: &Value) -> (String, String, Vec<PlayableTrack>) {
    let pl = root.get("playlist").unwrap_or(root);
    let title = pl
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let creator = pl
        .get("creator")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();

    let mut tracks = Vec::new();
    if let Some(arr) = pl.get("track").and_then(Value::as_array) {
        for item in arr {
            let t_title = item
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            let t_artist = item
                .get("creator")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if t_title.is_empty() || t_artist.is_empty() {
                continue;
            }
            let t_album = item
                .get("album")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            let duration_ms = json_usize(item.get("duration")) as u64;
            let artwork_url = item
                .get("extension")
                .and_then(|e| e.get("https://musicbrainz.org/doc/jspf#track"))
                .and_then(|e| e.get("additional_metadata"))
                .and_then(|m| m.get("caa_release_mbid"))
                .and_then(|_| {
                    item.get("extension")
                        .and_then(|e| e.get("https://musicbrainz.org/doc/jspf#track"))
                        .and_then(|e| e.get("additional_metadata"))
                })
                .map(caa_thumb)
                .unwrap_or_default();

            tracks.push(PlayableTrack {
                album: t_album,
                duration_ms,
                artwork_url,
                ..PlayableTrack::new(t_title.to_string(), t_artist.to_string())
            });
        }
    }
    (title, creator, tracks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_tokens_and_normalizes_server_urls() {
        assert_eq!(clean_lb_token("Token \"abc-123\""), "abc-123");
        assert_eq!(clean_lb_token("Bearer 'xyz'"), "xyz");
        assert_eq!(normalize_lb_server(""), LISTENBRAINZ_DEFAULT_SERVER);
        assert_eq!(normalize_lb_server("localhost:42010/"), "http://localhost:42010");
        assert_eq!(normalize_lb_server("maloja.example.org/"), "https://maloja.example.org");
        assert_eq!(
            user_profile_url("", "max"),
            "https://listenbrainz.org/user/max/"
        );
        assert_eq!(
            user_profile_url("https://maloja.example.org", "max"),
            "https://maloja.example.org/user/max/"
        );
    }

    #[test]
    fn parses_stats_and_playlists_payloads() {
        let count = json!({"payload": {"count": 4210}});
        let recent = json!({
            "payload": {
                "listens": [{
                    "listened_at": 1700000000,
                    "track_metadata": {
                        "track_name": "Nights",
                        "artist_name": "Frank Ocean",
                        "release_name": "Blonde",
                        "mbid_mapping": {
                            "caa_release_mbid": "rel-uuid",
                            "caa_id": 12345
                        }
                    }
                }]
            }
        });
        let tracks = json!({
            "payload": {
                "total_recording_count": 512,
                "recordings": [{
                    "track_name": "Starboy",
                    "artist_name": "The Weeknd",
                    "release_name": "Starboy",
                    "listen_count": 37,
                    "caa_release_mbid": "rel-2"
                }]
            }
        });
        let artists = json!({
            "payload": {
                "total_artist_count": 98,
                "artists": [{"artist_name": "Daft Punk", "listen_count": 84}]
            }
        });
        let releases = json!({
            "payload": {
                "total_release_count": 140,
                "releases": [{
                    "release_name": "Discovery",
                    "artist_name": "Daft Punk",
                    "listen_count": 64
                }]
            }
        });

        let stats = parse_stats_responses(
            Some(&count),
            Some(&recent),
            Some(&tracks),
            Some(&artists),
            Some(&releases),
        );
        assert_eq!(stats.total_listens, 4210);
        assert_eq!(stats.total_tracks, 512);
        assert_eq!(stats.total_artists, 98);
        assert_eq!(stats.total_releases, 140);
        assert_eq!(stats.recent.len(), 1);
        assert_eq!(
            stats.recent[0].artwork_url,
            "https://coverartarchive.org/release/rel-uuid/12345-250.jpg"
        );
        assert_eq!(
            stats.top_tracks[0].artwork_url,
            "https://coverartarchive.org/release/rel-2/front-250"
        );
        assert_eq!(stats.top_artists[0].name, "Daft Punk");
        assert_eq!(stats.top_releases[0].title, "Discovery");

        let pl_list = json!({
            "playlists": [{
                "playlist": {
                    "identifier": "https://listenbrainz.org/playlist/abc-def-123",
                    "title": "Weekly Exploration",
                    "creator": "listenbrainz",
                    "annotation": "<p>Fresh picks</p>",
                    "track": [{}, {}]
                }
            }]
        });
        let pls = parse_playlist_list(&pl_list);
        assert_eq!(pls.len(), 1);
        assert_eq!(pls[0].mbid, "abc-def-123");
        assert_eq!(pls[0].annotation, "Fresh picks");
        assert_eq!(pls[0].track_count, 2);

        let jspf = json!({
            "playlist": {
                "title": "Weekly Jams",
                "creator": "listenbrainz",
                "track": [{
                    "title": "Midnight City",
                    "creator": "M83",
                    "album": "Hurry Up, We're Dreaming",
                    "duration": 243000
                }]
            }
        });
        let (t, c, tr) = parse_jspf_playlist(&jspf);
        assert_eq!(t, "Weekly Jams");
        assert_eq!(c, "listenbrainz");
        assert_eq!(tr.len(), 1);
        assert_eq!(tr[0].duration_ms, 243_000);
        assert_eq!(tr[0].album, "Hurry Up, We're Dreaming");
    }
}
