use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use parking_lot::{Mutex, MutexGuard};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha1::{Digest, Sha1};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use url::Url;
use uuid::Uuid;

use lastwave_core::PlayableTrack;

pub const JAM_DEFAULT_SERVER: &str = "wss://jam.clashgram.org/ws";
pub const JAM_MODE_COLLABORATIVE: &str = "collaborative";
pub const JAM_MODE_HOST_ONLY: &str = "host_only";
const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

#[derive(Debug, Clone, Copy)]
pub struct JamStation {
    pub code: &'static str,
    pub title: &'static str,
    pub blurb: &'static str,
}

pub const JAM_STATIONS: &[JamStation] = &[
    JamStation {
        code: "INDIA",
        title: "India",
        blurb: "Always-on room for India",
    },
    JamStation {
        code: "WORLD",
        title: "International",
        blurb: "Always-on room for everyone else",
    },
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JamPerson {
    pub user_id: String,
    pub name: String,
    pub is_host: bool,
    pub is_co_host: bool,
    pub is_web: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JamReply {
    pub id: String,
    pub user_name: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JamChatLine {
    pub id: String,
    pub user_id: String,
    pub user_name: String,
    pub is_host: bool,
    pub text: String,
    pub timestamp: i64,
    pub reply_to: Option<JamReply>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JamTrack {
    pub id: String,
    pub title: String,
    pub artist: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artwork_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<i64>,
}

impl JamTrack {
    pub fn from_playable(t: &PlayableTrack) -> Self {
        let id = if !t.video_id.is_empty() {
            t.video_id.clone()
        } else {
            t.title.clone()
        };
        Self {
            id,
            title: t.title.clone(),
            artist: t.artist.clone(),
            album: if t.album.is_empty() {
                None
            } else {
                Some(t.album.clone())
            },
            artwork_url: if t.artwork_url.is_empty() {
                None
            } else {
                Some(t.artwork_url.clone())
            },
            duration_ms: if t.duration_ms > 0 {
                Some(t.duration_ms as i64)
            } else {
                None
            },
        }
    }

    fn from_value(v: &Value) -> Self {
        let dur = v.get("duration_ms").and_then(|x| {
            x.as_i64()
                .or_else(|| x.as_f64().map(|f| f as i64))
                .or_else(|| x.as_str().and_then(|s| s.parse().ok()))
        });
        Self {
            id: val_str(v.get("id")),
            title: val_str(v.get("title")),
            artist: val_str(v.get("artist")),
            album: v
                .get("album")
                .and_then(|x| x.as_str())
                .map(ToString::to_string),
            artwork_url: v
                .get("artwork_url")
                .and_then(|x| x.as_str())
                .map(ToString::to_string),
            duration_ms: dur,
        }
    }
}

#[derive(Debug, Clone)]
pub enum JamRemote {
    Play {
        position_ms: i64,
        server_time_ms: i64,
        from_user_id: Option<String>,
    },
    Pause {
        position_ms: i64,
        from_user_id: Option<String>,
    },
    Seek {
        position_ms: i64,
        from_user_id: Option<String>,
    },
    Track {
        track: JamTrack,
        is_playing: bool,
        position_ms: i64,
        from_user_id: Option<String>,
    },
    Full {
        track: Option<JamTrack>,
        is_playing: bool,
        position_ms: i64,
        server_time_ms: i64,
    },
    Queue {
        queue: Vec<JamTrack>,
        from_user_id: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum JamPhase {
    #[default]
    Disconnected,
    Connecting,
    Active,
    Error,
}

#[derive(Debug, Clone, Default)]
pub struct JamSnapshot {
    pub phase: JamPhase,
    pub error: String,
    pub room_code: String,
    pub user_id: String,
    pub display_name: String,
    pub is_host: bool,
    pub host_id: String,
    pub co_host_id: String,
    pub permanent: bool,
    pub radio: bool,
    pub station_auto: bool,
    pub room_mode: String,
    pub people: Vec<JamPerson>,
    pub chat: Vec<JamChatLine>,
    pub track: Option<JamTrack>,
    pub is_playing: bool,
    pub queue: Vec<JamTrack>,
    pub room_name: String,
    pub cooldown_until_ms: i64,
    pub notice: String,
    pub retry_at_ms: i64,
    pub web_guests: bool,
}

impl JamSnapshot {
    pub fn is_main_host(&self) -> bool {
        !self.user_id.is_empty() && self.user_id == self.host_id
    }

    pub fn is_station_listener(&self) -> bool {
        self.phase == JamPhase::Active && self.radio && !self.is_host
    }

    pub fn can_control(&self) -> bool {
        self.phase == JamPhase::Active
            && (self.is_host || (self.room_mode == JAM_MODE_COLLABORATIVE && !self.radio))
    }
}

enum OutMsg {
    Text(String),
    Close,
}

struct JamStateStore {
    inner: Mutex<JamSnapshot>,
    version: AtomicU64,
}

impl JamStateStore {
    fn new(initial: JamSnapshot) -> Self {
        Self {
            inner: Mutex::new(initial),
            version: AtomicU64::new(1),
        }
    }

    fn lock(&self) -> JamStateGuard<'_> {
        JamStateGuard {
            guard: self.inner.lock(),
            version: &self.version,
            dirty: false,
        }
    }

    fn snapshot(&self) -> JamSnapshot {
        self.inner.lock().clone()
    }

    fn poll_if_changed(&self, seen_version: &mut u64) -> Option<JamSnapshot> {
        let cur = self.version.load(Ordering::Acquire);
        if cur == *seen_version {
            return None;
        }
        *seen_version = cur;
        Some(self.inner.lock().clone())
    }
}

struct JamStateGuard<'a> {
    guard: MutexGuard<'a, JamSnapshot>,
    version: &'a AtomicU64,
    dirty: bool,
}

impl<'a> std::ops::Deref for JamStateGuard<'a> {
    type Target = JamSnapshot;
    fn deref(&self) -> &Self::Target {
        &self.guard
    }
}

impl<'a> std::ops::DerefMut for JamStateGuard<'a> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.dirty = true;
        &mut self.guard
    }
}

impl Drop for JamStateGuard<'_> {
    fn drop(&mut self) {
        if self.dirty {
            self.version.fetch_add(1, Ordering::Release);
        }
    }
}

#[derive(Clone)]
pub struct JamClient {
    state: Arc<JamStateStore>,
    remote_queue: Arc<Mutex<VecDeque<JamRemote>>>,
    outgoing: Arc<Mutex<Option<mpsc::UnboundedSender<OutMsg>>>>,
    generation: Arc<AtomicU64>,
}

impl Default for JamClient {
    fn default() -> Self {
        Self::new()
    }
}

impl JamClient {
    pub fn new() -> Self {
        Self {
            state: Arc::new(JamStateStore::new(JamSnapshot {
                room_mode: JAM_MODE_COLLABORATIVE.into(),
                station_auto: true,
                ..Default::default()
            })),
            remote_queue: Arc::new(Mutex::new(VecDeque::new())),
            outgoing: Arc::new(Mutex::new(None)),
            generation: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn snapshot(&self) -> JamSnapshot {
        self.state.snapshot()
    }

    pub fn poll_snapshot_if_changed(&self, seen_version: &mut u64) -> Option<JamSnapshot> {
        self.state.poll_if_changed(seen_version)
    }

    pub fn drain_remote(&self) -> Vec<JamRemote> {
        let mut q = self.remote_queue.lock();
        q.drain(..).collect()
    }

    pub fn parse_code(raw: &str) -> String {
        let text = raw.trim();
        let lower = text.to_lowercase();
        let tail = if let Some(idx) = lower.find("code=") {
            &text[idx + 5..]
        } else {
            text
        };
        tail.split(['&', '#', ' ', '\t', '\n', '\r'])
            .next()
            .unwrap_or("")
            .trim()
            .to_uppercase()
    }

    pub fn invite_link(server_url: &str, code: &str) -> String {
        let base_url = if server_url.trim().is_empty() {
            JAM_DEFAULT_SERVER
        } else {
            server_url.trim()
        };
        if let Ok(mut u) = Url::parse(base_url) {
            let scheme = if u.scheme() == "wss" { "https" } else { "http" };
            let _ = u.set_scheme(scheme);
            u.set_path("/");
            u.set_query(Some(&format!("code={code}")));
            return u.to_string();
        }
        format!("https://jam.clashgram.org/?code={code}")
    }

    pub fn create_room(
        &self,
        server_url: &str,
        display_name: &str,
        collaborative: bool,
        browser_guests: bool,
    ) {
        let name = if display_name.trim().is_empty() {
            "Listener".to_string()
        } else {
            display_name.trim().to_string()
        };
        let mode = if collaborative {
            JAM_MODE_COLLABORATIVE
        } else {
            JAM_MODE_HOST_ONLY
        };
        let open_msg = json!({
            "type": "create_room",
            "payload": {
                "name": name,
                "room_mode": mode,
            }
        })
        .to_string();
        self.connect_internal(server_url, None, open_msg, browser_guests);
    }

    pub fn join_room(&self, server_url: &str, room_code: &str, display_name: &str) {
        let code = Self::parse_code(room_code);
        let name = display_name.trim().to_string();
        if code.is_empty() {
            let mut s = self.state.lock();
            *s = JamSnapshot {
                phase: JamPhase::Error,
                error: "Room code is required".into(),
                ..Default::default()
            };
            return;
        }
        if JAM_STATIONS.iter().any(|s| s.code == code) && is_default_name(&name) {
            let mut s = self.state.lock();
            *s = JamSnapshot {
                phase: JamPhase::Error,
                error: "Pick your own display name to join this public station".into(),
                room_code: code,
                ..Default::default()
            };
            return;
        }
        let clean_name = if name.is_empty() {
            "Listener".to_string()
        } else {
            name
        };
        let open_msg = json!({
            "type": "join_room",
            "payload": {
                "room_code": code,
                "name": clean_name,
            }
        })
        .to_string();
        self.connect_internal(server_url, Some(code), open_msg, false);
    }

    pub fn leave(&self) {
        self.send_json("leave_room", None);
        self.generation.fetch_add(1, Ordering::SeqCst);
        if let Some(tx) = self.outgoing.lock().take() {
            let _ = tx.send(OutMsg::Close);
        }
        *self.state.lock() = JamSnapshot {
            room_mode: JAM_MODE_COLLABORATIVE.into(),
            station_auto: true,
            ..Default::default()
        };
        self.remote_queue.lock().clear();
    }

    pub fn send_chat(&self, text: &str, reply_to_id: Option<&str>) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        let mut payload = Map::new();
        payload.insert("text".into(), Value::String(trimmed.to_string()));
        if let Some(rid) = reply_to_id.filter(|r| !r.is_empty()) {
            payload.insert("reply_to_id".into(), Value::String(rid.to_string()));
        }
        self.send_json("send_chat", Some(Value::Object(payload)));
    }

    pub fn broadcast_play(&self, position_ms: u64) {
        self.send_action(json!({
            "action": "play",
            "position_ms": position_ms,
            "client_time_ms": now_ms(),
            "is_playing": true,
        }));
    }

    pub fn broadcast_pause(&self, position_ms: u64) {
        self.send_action(json!({
            "action": "pause",
            "position_ms": position_ms,
            "client_time_ms": now_ms(),
            "is_playing": false,
        }));
    }

    pub fn broadcast_seek(&self, position_ms: u64) {
        self.send_action(json!({
            "action": "seek",
            "position_ms": position_ms,
            "client_time_ms": now_ms(),
        }));
    }

    pub fn broadcast_track(&self, track: &PlayableTrack, position_ms: u64, is_playing: bool) {
        let jt = JamTrack::from_playable(track);
        self.send_action(json!({
            "action": "change_track",
            "track": jt,
            "position_ms": position_ms,
            "client_time_ms": now_ms(),
            "is_playing": is_playing,
        }));
    }

    pub fn broadcast_queue(&self, queue: &[PlayableTrack]) {
        if self.state.lock().phase != JamPhase::Active {
            return;
        }
        let shared: Vec<JamTrack> = queue.iter().take(5).map(JamTrack::from_playable).collect();
        self.send_json("queue_update", Some(json!({ "queue": shared })));
        self.state.lock().queue = shared;
    }

    pub fn grant_host(&self, user_id: &str) {
        self.send_json("grant_host", Some(json!({ "user_id": user_id })));
    }

    pub fn revoke_host(&self, user_id: &str) {
        self.send_json("revoke_host", Some(json!({ "user_id": user_id })));
    }

    pub fn transfer_admin(&self, user_id: &str) {
        self.send_json("transfer_host", Some(json!({ "user_id": user_id })));
    }

    pub fn set_web_guests(&self, enabled: bool) {
        self.send_json("set_web_guests", Some(json!({ "enabled": enabled })));
    }

    pub fn clear_notice(&self) {
        let mut s = self.state.lock();
        s.notice.clear();
        s.retry_at_ms = 0;
    }

    pub async fn fetch_room_counts(server_url: &str) -> Result<HashMap<String, usize>> {
        let url_str = if server_url.trim().is_empty() {
            JAM_DEFAULT_SERVER
        } else {
            server_url.trim()
        };
        let mut u = Url::parse(url_str)?;
        let scheme = if u.scheme() == "wss" { "https" } else { "http" };
        u.set_scheme(scheme)
            .map_err(|_| anyhow!("invalid url scheme"))?;
        u.set_path("/rooms");
        u.set_query(None);

        let json: Value = lastwave_core::shared_http_client()
            .get(u.as_str())
            .timeout(Duration::from_secs(5))
            .send()
            .await?
            .json()
            .await?;
        let mut out = HashMap::new();
        if let Some(arr) = json.get("rooms").and_then(Value::as_array) {
            for r in arr {
                let code = val_str(r.get("code"));
                let count = r
                    .get("participants")
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as usize;
                if !code.is_empty() {
                    out.insert(code, count);
                }
            }
        }
        Ok(out)
    }

    fn send_action(&self, payload: Value) {
        if self.state.lock().phase != JamPhase::Active {
            return;
        }
        self.send_json("playback_action", Some(payload));
    }

    fn send_json(&self, msg_type: &str, payload: Option<Value>) {
        let encoded = json!({
            "type": msg_type,
            "payload": payload,
        })
        .to_string();
        if let Some(tx) = self.outgoing.lock().as_ref() {
            let _ = tx.send(OutMsg::Text(encoded));
        }
    }

    fn connect_internal(
        &self,
        server_url: &str,
        initial_code: Option<String>,
        open_msg: String,
        pending_web_guests: bool,
    ) {
        let my_gen = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        if let Some(old_tx) = self.outgoing.lock().take() {
            let _ = old_tx.send(OutMsg::Close);
        }
        self.remote_queue.lock().clear();

        *self.state.lock() = JamSnapshot {
            phase: JamPhase::Connecting,
            room_code: initial_code.unwrap_or_default(),
            room_mode: JAM_MODE_COLLABORATIVE.into(),
            station_auto: true,
            ..Default::default()
        };

        let url_str = if server_url.trim().is_empty() {
            JAM_DEFAULT_SERVER.to_string()
        } else {
            server_url.trim().to_string()
        };

        let (tx, mut rx) = mpsc::unbounded_channel::<OutMsg>();
        *self.outgoing.lock() = Some(tx.clone());

        let state = Arc::clone(&self.state);
        let remote_q = Arc::clone(&self.remote_queue);
        let gen_ref = Arc::clone(&self.generation);
        let outgoing_ref = Arc::clone(&self.outgoing);

        tokio::spawn(async move {
            let stream_res = tokio::time::timeout(
                Duration::from_secs(12),
                ws_connect(&url_str),
            )
            .await;

            let (mut reader, mut writer, mut buf) = match stream_res {
                Ok(Ok(conn)) => conn,
                Ok(Err(e)) => {
                    if gen_ref.load(Ordering::SeqCst) == my_gen {
                        let mut s = state.lock();
                        s.phase = JamPhase::Error;
                        s.error = e.to_string();
                    }
                    return;
                }
                Err(_) => {
                    if gen_ref.load(Ordering::SeqCst) == my_gen {
                        let mut s = state.lock();
                        s.phase = JamPhase::Error;
                        s.error = "Connection timed out".into();
                    }
                    return;
                }
            };

            if gen_ref.load(Ordering::SeqCst) != my_gen {
                let _ = write_ws_frame(&mut writer, 0x8, &[]).await;
                return;
            }

            if let Err(e) = write_ws_frame(&mut writer, 0x1, open_msg.as_bytes()).await {
                if gen_ref.load(Ordering::SeqCst) == my_gen {
                    let mut s = state.lock();
                    s.phase = JamPhase::Error;
                    s.error = e.to_string();
                }
                return;
            }

            let mut ping_interval = tokio::time::interval(Duration::from_secs(25));
            ping_interval.tick().await;
            let handshake_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            let mut handshake_armed = true;
            let mut pending_web = pending_web_guests;
            let mut frag_buf: Option<Vec<u8>> = None;

            loop {
                tokio::select! {
                    biased;
                    maybe_out = rx.recv() => {
                        match maybe_out {
                            Some(OutMsg::Text(txt)) => {
                                if write_ws_frame(&mut writer, 0x1, txt.as_bytes()).await.is_err() {
                                    break;
                                }
                            }
                            Some(OutMsg::Close) | None => {
                                let _ = write_ws_frame(&mut writer, 0x8, &[]).await;
                                break;
                            }
                        }
                    }
                    _ = tokio::time::sleep_until(handshake_deadline), if handshake_armed => {
                        handshake_armed = false;
                        if gen_ref.load(Ordering::SeqCst) == my_gen {
                            let mut s = state.lock();
                            if s.phase == JamPhase::Connecting {
                                s.phase = JamPhase::Error;
                                s.error = "Timed out waiting for Jam room response".into();
                                break;
                            }
                        }
                    }
                    _ = ping_interval.tick() => {
                        let ping_json = r#"{"type":"ping","payload":null}"#;
                        if write_ws_frame(&mut writer, 0x1, ping_json.as_bytes()).await.is_err() {
                            break;
                        }
                    }
                    frame_res = read_ws_frame(&mut reader, &mut buf) => {
                        match frame_res {
                            Ok(Some((fin, opcode, payload))) => {
                                match opcode {
                                    0x1 | 0x2 => {
                                        if fin {
                                            if let Ok(text) = std::str::from_utf8(&payload) {
                                                let follow = handle_server_message(
                                                    text,
                                                    &state,
                                                    &remote_q,
                                                    &mut pending_web,
                                                );
                                                if state.lock().phase != JamPhase::Connecting {
                                                    handshake_armed = false;
                                                }
                                                if let Some(msg) = follow {
                                                    let _ = write_ws_frame(&mut writer, 0x1, msg.as_bytes()).await;
                                                }
                                            }
                                        } else {
                                            frag_buf = Some(payload);
                                        }
                                    }
                                    0x0 => {
                                        if let Some(mut acc) = frag_buf.take() {
                                            acc.extend_from_slice(&payload);
                                            if fin {
                                                if let Ok(text) = std::str::from_utf8(&acc) {
                                                    let follow = handle_server_message(
                                                        text,
                                                        &state,
                                                        &remote_q,
                                                        &mut pending_web,
                                                    );
                                                    if state.lock().phase != JamPhase::Connecting {
                                                        handshake_armed = false;
                                                    }
                                                    if let Some(msg) = follow {
                                                        let _ = write_ws_frame(&mut writer, 0x1, msg.as_bytes()).await;
                                                    }
                                                }
                                            } else {
                                                frag_buf = Some(acc);
                                            }
                                        }
                                    }
                                    0x9 => {
                                        // Server ping -> reply pong
                                        if write_ws_frame(&mut writer, 0xA, &payload).await.is_err() {
                                            break;
                                        }
                                    }
                                    0xA => {}
                                    0x8 => {
                                        let _ = write_ws_frame(&mut writer, 0x8, &[]).await;
                                        break;
                                    }
                                    _ => {}
                                }
                            }
                            Ok(None) | Err(_) => {
                                break;
                            }
                        }
                    }
                }
                if gen_ref.load(Ordering::SeqCst) != my_gen {
                    break;
                }
            }

            if gen_ref.load(Ordering::SeqCst) == my_gen {
                *outgoing_ref.lock() = None;
                let mut s = state.lock();
                if s.phase != JamPhase::Error {
                    *s = JamSnapshot {
                        room_mode: JAM_MODE_COLLABORATIVE.into(),
                        station_auto: true,
                        ..Default::default()
                    };
                }
            }
        });
    }
}

fn handle_server_message(
    raw: &str,
    state: &Arc<JamStateStore>,
    remote_q: &Arc<Mutex<VecDeque<JamRemote>>>,
    pending_web_guests: &mut bool,
) -> Option<String> {
    let Ok(val) = serde_json::from_str::<Value>(raw) else {
        return None;
    };
    let msg_type = val.get("type").and_then(Value::as_str).unwrap_or("");
    let map = val.get("payload").unwrap_or(&Value::Null);

    match msg_type {
        "room_created" => {
            let uid = val_str(map.get("user_id"));
            let raw_name = val_str(map.get("name"));
            let name = if raw_name.is_empty() {
                "Host".to_string()
            } else {
                raw_name
            };
            let mode = {
                let m = val_str(map.get("room_mode"));
                if m.is_empty() {
                    JAM_MODE_COLLABORATIVE.into()
                } else {
                    m
                }
            };
            *state.lock() = JamSnapshot {
                phase: JamPhase::Active,
                room_code: val_str(map.get("room_code")),
                user_id: uid.clone(),
                display_name: name.clone(),
                is_host: true,
                host_id: uid.clone(),
                room_mode: mode,
                station_auto: true,
                people: vec![JamPerson {
                    user_id: uid,
                    name,
                    is_host: true,
                    is_co_host: false,
                    is_web: false,
                }],
                ..Default::default()
            };
            if *pending_web_guests {
                *pending_web_guests = false;
                return Some(
                    json!({
                        "type": "set_web_guests",
                        "payload": { "enabled": true }
                    })
                    .to_string(),
                );
            }
        }
        "sync_state" => {
            let playback = map.get("playback").unwrap_or(&Value::Null);
            let track = playback
                .get("current_track")
                .filter(|v| v.is_object())
                .map(JamTrack::from_value);
            let is_playing = playback.get("is_playing").and_then(Value::as_bool) == Some(true);
            let position_ms = val_i64(playback.get("position_ms"));
            let server_time_ms = val_i64(playback.get("server_time_ms"));
            let queue = parse_tracks(playback.get("queue"));
            let people = parse_people(map.get("participants"));
            let chat = parse_chat_history(map.get("chat_history"));

            let mode = {
                let m = val_str(map.get("room_mode"));
                if m.is_empty() {
                    JAM_MODE_COLLABORATIVE.into()
                } else {
                    m
                }
            };
            *state.lock() = JamSnapshot {
                phase: JamPhase::Active,
                room_code: val_str(map.get("room_code")),
                user_id: val_str(map.get("user_id")),
                display_name: val_str(map.get("name")),
                is_host: map.get("is_host").and_then(Value::as_bool) == Some(true),
                host_id: val_str(map.get("host_id")),
                co_host_id: val_str(map.get("cohost_id")),
                permanent: map.get("permanent").and_then(Value::as_bool) == Some(true),
                radio: map.get("radio").and_then(Value::as_bool) == Some(true),
                station_auto: map.get("station_auto").and_then(Value::as_bool) != Some(false),
                room_name: val_str(map.get("room_name")),
                room_mode: mode,
                people,
                chat,
                track: track.clone(),
                is_playing,
                queue,
                web_guests: map.get("web_guests").and_then(Value::as_bool) == Some(true),
                ..Default::default()
            };
            remote_q.lock().push_back(JamRemote::Full {
                track,
                is_playing,
                position_ms,
                server_time_ms,
            });
        }
        "user_joined" => {
            let mut s = state.lock();
            if s.phase != JamPhase::Active {
                return None;
            }
            let person = JamPerson {
                user_id: val_str(map.get("user_id")),
                name: val_str(map.get("name")),
                is_host: map.get("is_host").and_then(Value::as_bool) == Some(true),
                is_co_host: map.get("is_cohost").and_then(Value::as_bool) == Some(true),
                is_web: map.get("is_web").and_then(Value::as_bool) == Some(true),
            };
            s.people.retain(|p| p.user_id != person.user_id);
            s.people.push(person);
        }
        "user_left" => {
            let mut s = state.lock();
            if s.phase != JamPhase::Active {
                return None;
            }
            let uid = val_str(map.get("user_id"));
            s.people.retain(|p| p.user_id != uid);
        }
        "web_guests_changed" => {
            let mut s = state.lock();
            if s.phase == JamPhase::Active {
                s.web_guests = map.get("enabled").and_then(Value::as_bool) == Some(true);
            }
        }
        "host_changed" => {
            let mut s = state.lock();
            if s.phase != JamPhase::Active {
                return None;
            }
            let host_id = [
                val_str(map.get("host_id")),
                val_str(map.get("new_host_id")),
                val_str(map.get("user_id")),
            ]
            .into_iter()
            .find(|id| !id.is_empty())
            .unwrap_or_default();
            let cohost_id = val_str(map.get("cohost_id"));
            apply_roles(&mut s, host_id, cohost_id);
        }
        "cohost_changed" => {
            let mut s = state.lock();
            if s.phase != JamPhase::Active {
                return None;
            }
            let host_id = {
                let h = val_str(map.get("host_id"));
                if h.is_empty() {
                    s.host_id.clone()
                } else {
                    h
                }
            };
            let cohost_id = val_str(map.get("cohost_id"));
            apply_roles(&mut s, host_id, cohost_id);
        }
        "station_mode" => {
            let mut s = state.lock();
            if s.phase == JamPhase::Active {
                s.station_auto = map.get("auto").and_then(Value::as_bool) == Some(true);
            }
        }
        "cooldown" => {
            let mut s = state.lock();
            s.cooldown_until_ms = val_i64(map.get("retry_at_ms"));
        }
        "queue_updated" => {
            let tracks = parse_tracks(map.get("queue"));
            let from_raw = [
                val_str(map.get("from_user_id")),
                val_str(map.get("updated_by")),
                val_str(map.get("user_id")),
            ]
            .into_iter()
            .find(|v| !v.is_empty());
            let mut s = state.lock();
            if s.phase == JamPhase::Active {
                let is_self = from_raw.as_deref() == Some(s.user_id.as_str());
                s.queue = tracks.clone();
                drop(s);
                if !is_self {
                    remote_q.lock().push_back(JamRemote::Queue {
                        queue: tracks,
                        from_user_id: from_raw,
                    });
                }
            }
        }
        "queue_add" | "add_to_queue" => {
            if let Some(t) = map.get("track").filter(|v| v.is_object()).map(JamTrack::from_value)
                && !t.title.is_empty()
            {
                let from_raw = [
                    val_str(map.get("from_user_id")),
                    val_str(map.get("updated_by")),
                    val_str(map.get("user_id")),
                ]
                .into_iter()
                .find(|v| !v.is_empty());
                let mut s = state.lock();
                if s.phase == JamPhase::Active {
                    let is_self = from_raw.as_deref() == Some(s.user_id.as_str());
                    if s.queue.len() < 5 {
                        s.queue.push(t);
                    }
                    let updated = s.queue.clone();
                    drop(s);
                    if !is_self {
                        remote_q.lock().push_back(JamRemote::Queue {
                            queue: updated,
                            from_user_id: from_raw,
                        });
                    }
                }
            }
        }
        "room_mode_changed" => {
            let mut s = state.lock();
            let mode = val_str(map.get("room_mode"));
            if !mode.is_empty() {
                s.room_mode = mode;
            }
        }
        "chat_message" => {
            let line = parse_chat_line(map);
            let mut s = state.lock();
            s.chat.push(line);
            if s.chat.len() > 50 {
                let drop = s.chat.len() - 50;
                s.chat.drain(0..drop);
            }
        }
        "sync_playback" => {
            let track_val = map.get("track").filter(|v| v.is_object());
            let mut s = state.lock();
            let track = track_val.map(JamTrack::from_value).or_else(|| s.track.clone());
            let playing = map.get("is_playing").and_then(Value::as_bool) == Some(true);
            s.is_playing = playing;
            s.track = track.clone();
            drop(s);

            let from_user_id = {
                let f = val_str(map.get("from_user_id"));
                if f.is_empty() {
                    None
                } else {
                    Some(f)
                }
            };
            let position_ms = val_i64(map.get("position_ms"));
            match val_str(map.get("action")).as_str() {
                "play" => {
                    remote_q.lock().push_back(JamRemote::Play {
                        position_ms,
                        server_time_ms: val_i64(map.get("server_time_ms")),
                        from_user_id,
                    });
                }
                "pause" => {
                    remote_q.lock().push_back(JamRemote::Pause {
                        position_ms,
                        from_user_id,
                    });
                }
                "seek" => {
                    remote_q.lock().push_back(JamRemote::Seek {
                        position_ms,
                        from_user_id,
                    });
                }
                "change_track" => {
                    if let Some(t) = track.filter(|tr| !tr.id.is_empty()) {
                        remote_q.lock().push_back(JamRemote::Track {
                            track: t,
                            is_playing: playing,
                            position_ms,
                            from_user_id,
                        });
                    }
                }
                _ => {}
            }
        }
        "error" => {
            let message = val_str(map.get("message"));
            let mut s = state.lock();
            if s.phase == JamPhase::Active {
                if val_str(map.get("code")) == "rate_limited" {
                    let retry_at = val_i64(map.get("retry_at_ms"));
                    let after = val_i64(map.get("retry_after_ms"));
                    let until = if retry_at > 0 {
                        retry_at
                    } else {
                        now_ms() as i64 + after
                    };
                    s.notice = message;
                    s.retry_at_ms = until;
                    s.cooldown_until_ms = until;
                } else if !message.is_empty() {
                    s.notice = message;
                    s.retry_at_ms = 0;
                }
                return None;
            }
            s.phase = JamPhase::Error;
            s.error = if message.is_empty() {
                "Unknown Jam server error".into()
            } else {
                message
            };
        }
        _ => {}
    }
    None
}

fn apply_roles(s: &mut JamSnapshot, host_id: String, cohost_id: String) {
    s.host_id = host_id.clone();
    s.co_host_id = cohost_id.clone();
    s.is_host = s.user_id == host_id || (!cohost_id.is_empty() && s.user_id == cohost_id);
    for p in &mut s.people {
        p.is_host = p.user_id == host_id || (!cohost_id.is_empty() && p.user_id == cohost_id);
        p.is_co_host = !cohost_id.is_empty() && p.user_id == cohost_id;
    }
}

fn parse_tracks(raw: Option<&Value>) -> Vec<JamTrack> {
    raw.and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter(|v| v.is_object())
                .map(JamTrack::from_value)
                .collect()
        })
        .unwrap_or_default()
}

fn parse_people(raw: Option<&Value>) -> Vec<JamPerson> {
    raw.and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter(|v| v.is_object())
                .map(|item| JamPerson {
                    user_id: val_str(item.get("user_id")),
                    name: val_str(item.get("name")),
                    is_host: item.get("is_host").and_then(Value::as_bool) == Some(true),
                    is_co_host: item.get("is_cohost").and_then(Value::as_bool) == Some(true),
                    is_web: item.get("is_web").and_then(Value::as_bool) == Some(true),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_chat_history(raw: Option<&Value>) -> Vec<JamChatLine> {
    raw.and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter(|v| v.is_object())
                .map(parse_chat_line)
                .collect()
        })
        .unwrap_or_default()
}

fn parse_chat_line(v: &Value) -> JamChatLine {
    let reply_to = v.get("reply_to").filter(|r| r.is_object()).map(|r| JamReply {
        id: val_str(r.get("id")),
        user_name: val_str(r.get("user_name")),
        text: val_str(r.get("text")),
    });
    JamChatLine {
        id: val_str(v.get("id")),
        user_id: val_str(v.get("user_id")),
        user_name: val_str(v.get("user_name")),
        is_host: v.get("is_host").and_then(Value::as_bool) == Some(true),
        text: val_str(v.get("text")),
        timestamp: val_i64(v.get("timestamp")),
        reply_to,
    }
}

fn val_str(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn val_i64(v: Option<&Value>) -> i64 {
    match v {
        Some(Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)).unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(0),
        _ => 0,
    }
}

fn is_default_name(name: &str) -> bool {
    matches!(
        name.trim().to_lowercase().as_str(),
        "" | "listener" | "host" | "guest" | "user" | "anonymous"
    )
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn compute_ws_accept(sec_key: &str) -> String {
    let mut hasher = Sha1::new();
    hasher.update(sec_key.trim().as_bytes());
    hasher.update(WS_GUID.as_bytes());
    BASE64.encode(hasher.finalize())
}

trait AsyncReadWrite: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> AsyncReadWrite for T {}

async fn ws_connect(
    raw_url: &str,
) -> Result<(
    tokio::io::ReadHalf<Box<dyn AsyncReadWrite>>,
    tokio::io::WriteHalf<Box<dyn AsyncReadWrite>>,
    Vec<u8>,
)> {
    let url = Url::parse(raw_url).context("invalid Jam server URL")?;
    let host = url.host_str().ok_or_else(|| anyhow!("missing host"))?.to_string();
    let use_tls = match url.scheme() {
        "wss" | "https" => true,
        "ws" | "http" => false,
        other => bail!("unsupported scheme {other}"),
    };
    let port = url.port().unwrap_or(if use_tls { 443 } else { 80 });
    let addr = format!("{host}:{port}");
    let tcp = TcpStream::connect(&addr)
        .await
        .with_context(|| format!("connect {addr}"))?;
    let _ = tcp.set_nodelay(true);

    let stream: Box<dyn AsyncReadWrite> = if use_tls {
        static TLS_CONFIG: OnceLock<std::result::Result<Arc<rustls::ClientConfig>, String>> =
            OnceLock::new();
        let cfg = TLS_CONFIG
            .get_or_init(|| {
                let mut root_store = rustls::RootCertStore::empty();
                root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
                let provider = Arc::new(rustls::crypto::ring::default_provider());
                rustls::ClientConfig::builder_with_provider(provider)
                    .with_safe_default_protocol_versions()
                    .map(|b| Arc::new(b.with_root_certificates(root_store).with_no_client_auth()))
                    .map_err(|e| e.to_string())
            })
            .as_ref()
            .map(Arc::clone)
            .map_err(|e| anyhow!("{e}"))?;
        let connector = tokio_rustls::TlsConnector::from(cfg);
        let server_name = rustls_pki_types::ServerName::try_from(host.clone())?;
        let tls = connector.connect(server_name, tcp).await?;
        Box::new(tls)
    } else {
        Box::new(tcp)
    };

    let (read_half, mut write_half) = tokio::io::split(stream);
    let mut reader = BufReader::new(read_half);

    let path_and_query = match url.query() {
        Some(q) => format!("{}?{}", url.path(), q),
        None => {
            if url.path().is_empty() {
                "/".to_string()
            } else {
                url.path().to_string()
            }
        }
    };
    let host_hdr = match url.port() {
        Some(p) => format!("{host}:{p}"),
        None => host,
    };
    let nonce = *Uuid::new_v4().as_bytes();
    let ws_key = BASE64.encode(nonce);
    let expected_accept = compute_ws_accept(&ws_key);

    let req = format!(
        "GET {path_and_query} HTTP/1.1\r\n\
         Host: {host_hdr}\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Key: {ws_key}\r\n\
         Sec-WebSocket-Version: 13\r\n\
         User-Agent: LastWave-Rust/0.2\r\n\
         \r\n"
    );
    write_half.write_all(req.as_bytes()).await?;
    write_half.flush().await?;

    let mut hdr_buf = Vec::with_capacity(1024);
    let mut tmp = [0u8; 1024];
    let header_end = loop {
        if let Some(pos) = find_crlf2(&hdr_buf) {
            break pos;
        }
        if hdr_buf.len() > 16 * 1024 {
            bail!("WebSocket handshake response too large");
        }
        let n = reader.read(&mut tmp).await?;
        if n == 0 {
            bail!("WebSocket server closed before handshake");
        }
        hdr_buf.extend_from_slice(&tmp[..n]);
    };

    let hdr_text = std::str::from_utf8(&hdr_buf[..header_end])?;
    let mut lines = hdr_text.split("\r\n");
    let status = lines.next().unwrap_or("");
    if !status.contains(" 101 ") {
        bail!("WebSocket upgrade failed: {status}");
    }
    let mut got_accept = false;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("sec-websocket-accept") {
                if v.trim() != expected_accept {
                    bail!("WebSocket Sec-WebSocket-Accept mismatch");
                }
                got_accept = true;
            }
        }
    }
    if !got_accept {
        bail!("Missing Sec-WebSocket-Accept header");
    }

    let leftover = hdr_buf[header_end + 4..].to_vec();
    let raw_reader = reader.into_inner();
    Ok((raw_reader, write_half, leftover))
}

fn find_crlf2(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

async fn write_ws_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    opcode: u8,
    payload: &[u8],
) -> Result<()> {
    let mut header = Vec::with_capacity(14);
    header.push(0x80 | (opcode & 0x0F));
    let len = payload.len();
    if len < 126 {
        header.push(0x80 | (len as u8));
    } else if len <= 65535 {
        header.push(0x80 | 126);
        header.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        header.push(0x80 | 127);
        header.extend_from_slice(&(len as u64).to_be_bytes());
    }
    let mask_uuid = Uuid::new_v4();
    let mask = &mask_uuid.as_bytes()[..4];
    header.extend_from_slice(mask);

    let mut masked = Vec::with_capacity(len);
    for (i, &b) in payload.iter().enumerate() {
        masked.push(b ^ mask[i % 4]);
    }
    writer.write_all(&header).await?;
    if !masked.is_empty() {
        writer.write_all(&masked).await?;
    }
    writer.flush().await?;
    Ok(())
}

async fn read_exact_buffered<R: AsyncRead + Unpin>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    n: usize,
) -> Result<Option<Vec<u8>>> {
    while buf.len() < n {
        let mut chunk = [0u8; 4096];
        let got = reader.read(&mut chunk).await?;
        if got == 0 {
            if buf.is_empty() {
                return Ok(None);
            }
            bail!("unexpected EOF in WebSocket frame");
        }
        buf.extend_from_slice(&chunk[..got]);
    }
    let out: Vec<u8> = buf.drain(0..n).collect();
    Ok(Some(out))
}

async fn read_ws_frame<R: AsyncRead + Unpin>(
    reader: &mut R,
    buf: &mut Vec<u8>,
) -> Result<Option<(bool, u8, Vec<u8>)>> {
    let Some(h) = read_exact_buffered(reader, buf, 2).await? else {
        return Ok(None);
    };
    let fin = (h[0] & 0x80) != 0;
    let opcode = h[0] & 0x0F;
    let masked = (h[1] & 0x80) != 0;
    let len7 = h[1] & 0x7F;
    let len = if len7 < 126 {
        len7 as usize
    } else if len7 == 126 {
        let ext = read_exact_buffered(reader, buf, 2)
            .await?
            .ok_or_else(|| anyhow!("EOF reading 16-bit frame length"))?;
        u16::from_be_bytes([ext[0], ext[1]]) as usize
    } else {
        let ext = read_exact_buffered(reader, buf, 8)
            .await?
            .ok_or_else(|| anyhow!("EOF reading 64-bit frame length"))?;
        let n = u64::from_be_bytes([
            ext[0], ext[1], ext[2], ext[3], ext[4], ext[5], ext[6], ext[7],
        ]);
        if n > 8 * 1024 * 1024 {
            bail!("WebSocket frame exceeds 8 MiB limit");
        }
        n as usize
    };

    let mask_key = if masked {
        Some(
            read_exact_buffered(reader, buf, 4)
                .await?
                .ok_or_else(|| anyhow!("EOF reading WebSocket mask key"))?,
        )
    } else {
        None
    };

    let mut payload = if len > 0 {
        read_exact_buffered(reader, buf, len)
            .await?
            .ok_or_else(|| anyhow!("EOF reading WebSocket payload"))?
    } else {
        Vec::new()
    };

    if let Some(m) = mask_key {
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= m[i % 4];
        }
    }
    Ok(Some((fin, opcode, payload)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[test]
    fn parses_codes_invite_links_and_accept_key() {
        assert_eq!(JamClient::parse_code("india"), "INDIA");
        assert_eq!(
            JamClient::parse_code("https://jam.clashgram.org/?code=ab12cd&foo=1"),
            "AB12CD"
        );
        assert_eq!(
            JamClient::invite_link(JAM_DEFAULT_SERVER, "ROOM9"),
            "https://jam.clashgram.org/?code=ROOM9"
        );
        // RFC 6455 §1.3 test vector
        assert_eq!(
            compute_ws_accept("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
    }

    #[tokio::test]
    async fn loopback_websocket_room_sync_and_chat() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();

        let srv = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut raw = vec![0u8; 2048];
            let n = sock.read(&mut raw).await.unwrap();
            let req = String::from_utf8_lossy(&raw[..n]);
            let sec_key = req
                .lines()
                .find_map(|l| {
                    l.split_once(':')
                        .filter(|(k, _)| k.trim().eq_ignore_ascii_case("sec-websocket-key"))
                        .map(|(_, v)| v.trim().to_string())
                })
                .unwrap();
            let accept = compute_ws_accept(&sec_key);
            let resp = format!(
                "HTTP/1.1 101 Switching Protocols\r\n\
                 Upgrade: websocket\r\n\
                 Connection: Upgrade\r\n\
                 Sec-WebSocket-Accept: {accept}\r\n\r\n"
            );
            sock.write_all(resp.as_bytes()).await.unwrap();

            let mut buf = Vec::new();
            let (_fin, op, payload) = read_ws_frame(&mut sock, &mut buf).await.unwrap().unwrap();
            assert_eq!(op, 0x1);
            let client_msg: Value = serde_json::from_slice(&payload).unwrap();
            assert_eq!(client_msg["type"], "create_room");

            let created = json!({
                "type": "room_created",
                "payload": {
                    "user_id": "u1",
                    "name": "Maxim",
                    "room_code": "XYZ99",
                    "room_mode": "collaborative"
                }
            })
            .to_string();
            send_unmasked_text(&mut sock, &created).await;

            let chat = json!({
                "type": "chat_message",
                "payload": {
                    "id": "m1",
                    "user_id": "u2",
                    "user_name": "Alex",
                    "is_host": false,
                    "text": "hello jam!",
                    "timestamp": 1700000000000_i64
                }
            })
            .to_string();
            send_unmasked_text(&mut sock, &chat).await;

            tokio::time::sleep(Duration::from_millis(80)).await;
        });

        let jam = JamClient::new();
        jam.create_room(&format!("ws://127.0.0.1:{port}/ws"), "Maxim", true, false);

        for _ in 0..30 {
            let s = jam.snapshot();
            if s.phase == JamPhase::Active && !s.chat.is_empty() {
                assert_eq!(s.room_code, "XYZ99");
                assert!(s.is_host);
                assert_eq!(s.chat[0].text, "hello jam!");
                jam.leave();
                let _ = srv.await;
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("Jam client failed to reach Active state with chat message: {:?}", jam.snapshot());
    }

    async fn send_unmasked_text<W: AsyncWrite + Unpin>(w: &mut W, text: &str) {
        let bytes = text.as_bytes();
        let mut hdr = vec![0x81u8];
        if bytes.len() < 126 {
            hdr.push(bytes.len() as u8);
        } else {
            hdr.push(126);
            hdr.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
        }
        w.write_all(&hdr).await.unwrap();
        w.write_all(bytes).await.unwrap();
        w.flush().await.unwrap();
    }
}
