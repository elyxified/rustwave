use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::sync::watch;

pub const LASTWAVE_DISCORD_APP_ID: &str = "1552563991426105414";
pub const RUSTWAVE_GITHUB_URL: &str = "https://github.com/elyxified/rustwave";
pub const RUSTWAVE_DEFAULT_JAM_URL: &str = "https://jam.clashgram.org/";
pub const LASTWAVE_DISCORD_LOGO: &str =
    "https://raw.githubusercontent.com/elyxified/rustwave/main/assets/brand/rustwave-logo.png?v=2";
pub const RUSTWAVE_DISCORD_LOGO: &str = LASTWAVE_DISCORD_LOGO;

const OP_HANDSHAKE: u32 = 0;
const OP_FRAME: u32 = 1;

/// Pure-Rust Linux Discord Rich Presence Unix socket IPC client (`discord-ipc-0..9`).
pub struct DiscordIpcClient {
    stream: UnixStream,
}

fn sanitize_rpc_field(s: &str, fallback: &str) -> String {
    let trimmed = s.trim();
    let base = if trimmed.is_empty() { fallback } else { trimmed };
    let mut out: String = base.chars().take(120).collect();
    while out.chars().count() < 2 {
        out.push(' ');
    }
    out
}

impl DiscordIpcClient {
    pub fn socket_candidates() -> Vec<PathBuf> {
        let mut base_dirs = Vec::new();
        for var in ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"] {
            if let Ok(val) = std::env::var(var) {
                if !val.is_empty() {
                    let p = PathBuf::from(val);
                    if !base_dirs.contains(&p) {
                        base_dirs.push(p);
                    }
                }
            }
        }
        if let Ok(entries) = std::fs::read_dir("/run/user") {
            for e in entries.flatten() {
                let p = e.path();
                if p.is_dir() && !base_dirs.contains(&p) {
                    base_dirs.push(p);
                }
            }
        }
        let tmp = PathBuf::from("/tmp");
        if !base_dirs.contains(&tmp) {
            base_dirs.push(tmp);
        }

        let mut search_dirs = Vec::new();
        for dir in base_dirs {
            search_dirs.push(dir.clone());
            for sub in [
                "app/com.discordapp.Discord",
                "app/dev.vencord.Vesktop",
                "app/com.discordapp.DiscordCanary",
                "snap.discord",
                "snap.discord-canary",
            ] {
                let p = dir.join(sub);
                if !search_dirs.contains(&p) {
                    search_dirs.push(p);
                }
            }
        }

        let mut out = Vec::new();
        for dir in search_dirs {
            for i in 0..10 {
                out.push(dir.join(format!("discord-ipc-{i}")));
            }
        }
        out
    }

    pub async fn connect(client_id: &str) -> Option<Self> {
        let candidates = tokio::task::spawn_blocking(Self::socket_candidates)
            .await
            .unwrap_or_default();
        for path in candidates {
            let Ok(stream) = UnixStream::connect(&path).await else {
                continue;
            };
            let mut client = Self { stream };
            let hs = json!({ "v": 1, "client_id": client_id });
            if client.write_frame(OP_HANDSHAKE, &hs).await.is_err() {
                continue;
            }
            if let Ok(Ok(reply)) =
                tokio::time::timeout(Duration::from_millis(1200), client.read_frame()).await
            {
                if reply.get("evt").and_then(Value::as_str) == Some("READY") {
                    return Some(client);
                }
            }
        }
        None
    }

    pub async fn set_playing(&mut self, title: &str, artist: &str, artwork_url: &str) -> bool {
        self.set_playing_rich(title, artist, "", artwork_url, 0, 0, "")
            .await
    }

    pub fn build_activity(
        title: &str,
        artist: &str,
        album: &str,
        artwork_url: &str,
        start_ms: u64,
        end_ms: u64,
        jam_url: &str,
    ) -> Value {
        let details = sanitize_rpc_field(title, "Listening to music");
        let state = sanitize_rpc_field(artist, "Unknown artist");
        let large_text = if album.trim().is_empty() {
            "RustWave".to_string()
        } else {
            sanitize_rpc_field(album, "RustWave")
        };
        let large_image = if artwork_url.starts_with("http://") || artwork_url.starts_with("https://")
        {
            artwork_url
        } else {
            RUSTWAVE_DISCORD_LOGO
        };
        let listen_url = {
            let trimmed = jam_url.trim();
            if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
                trimmed
            } else {
                RUSTWAVE_DEFAULT_JAM_URL
            }
        };

        let mut activity_name = format!("RustWave · {details}");
        if activity_name.chars().count() > 120 {
            activity_name = activity_name.chars().take(120).collect();
        }
        let mut activity = json!({
            "type": 2,
            "name": activity_name,
            "details": details,
            "state": state,
            "instance": true,
            "assets": {
                "large_image": large_image,
                "large_text": large_text,
                "small_image": RUSTWAVE_DISCORD_LOGO,
                "small_text": "RustWave"
            },
            "buttons": [
                {
                    "label": "Listen Together",
                    "url": listen_url
                },
                {
                    "label": "Get RustWave",
                    "url": RUSTWAVE_GITHUB_URL
                }
            ]
        });
        if start_ms > 0 && end_ms > start_ms {
            activity["timestamps"] = json!({
                "start": start_ms / 1000,
                "end": end_ms / 1000
            });
        }
        activity
    }

    pub async fn set_playing_rich(
        &mut self,
        title: &str,
        artist: &str,
        album: &str,
        artwork_url: &str,
        start_ms: u64,
        end_ms: u64,
        jam_url: &str,
    ) -> bool {
        let activity =
            Self::build_activity(title, artist, album, artwork_url, start_ms, end_ms, jam_url);

        let payload = json!({
            "cmd": "SET_ACTIVITY",
            "args": {
                "pid": std::process::id(),
                "activity": activity
            },
            "nonce": uuid::Uuid::new_v4().to_string()
        });
        if self.write_frame(OP_FRAME, &payload).await.is_err() {
            return false;
        }
        // Drain ACK frame so socket pipe stays healthy and broken connections surface immediately.
        match tokio::time::timeout(Duration::from_millis(800), self.read_frame()).await {
            Ok(Ok(reply)) => {
                if reply.get("evt").and_then(Value::as_str) == Some("ERROR") {
                    eprintln!("Discord RPC SET_ACTIVITY rejected: {}", reply);
                    return false;
                }
                true
            }
            _ => false,
        }
    }

    pub async fn clear_activity(&mut self) -> bool {
        let payload = json!({
            "cmd": "SET_ACTIVITY",
            "args": {
                "pid": std::process::id(),
                "activity": Value::Null
            },
            "nonce": uuid::Uuid::new_v4().to_string()
        });
        if self.write_frame(OP_FRAME, &payload).await.is_err() {
            return false;
        }
        let _ = tokio::time::timeout(Duration::from_millis(500), self.read_frame()).await;
        true
    }

    pub fn encode_frame(opcode: u32, payload: &Value) -> Vec<u8> {
        let data = serde_json::to_vec(payload).unwrap_or_default();
        let mut out = Vec::with_capacity(8 + data.len());
        out.extend_from_slice(&opcode.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&data);
        out
    }

    async fn write_frame(&mut self, opcode: u32, payload: &Value) -> std::io::Result<()> {
        let frame = Self::encode_frame(opcode, payload);
        self.stream.write_all(&frame).await
    }

    async fn read_frame(&mut self) -> std::io::Result<Value> {
        let mut hdr = [0u8; 8];
        self.stream.read_exact(&mut hdr).await?;
        let len = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize;
        if len > 1_048_576 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "frame too large",
            ));
        }
        let mut buf = vec![0u8; len];
        self.stream.read_exact(&mut buf).await?;
        serde_json::from_slice(&buf)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct PresenceDesired {
    enabled: bool,
    is_playing: bool,
    title: String,
    artist: String,
    album: String,
    artwork_url: String,
    jam_url: String,
    position_ms: u64,
    duration_ms: u64,
}

/// Persistent background worker that keeps the `discord-ipc-*` socket alive so
/// Discord maintains Rich Presence across the entire playback session.
#[derive(Clone)]
pub struct DiscordPresenceHandle {
    tx: watch::Sender<PresenceDesired>,
}

impl DiscordPresenceHandle {
    pub fn spawn_default() -> Self {
        Self::spawn(LASTWAVE_DISCORD_APP_ID)
    }

    pub fn spawn(app_id: impl Into<String>) -> Self {
        let app_id = app_id.into();
        let (tx, mut rx) = watch::channel(PresenceDesired::default());
        tokio::spawn(async move {
            let mut client: Option<DiscordIpcClient> = None;
            let mut last_sent_sig: Option<(String, String, String, String)> = None;
            let mut last_sent_epoch_start_ms: u64 = 0;
            let mut pause_clear_deadline: Option<tokio::time::Instant> = None;
            let mut next_connect_retry = tokio::time::Instant::now();

            loop {
                let desired = rx.borrow_and_update().clone();

                if !desired.enabled {
                    if let Some(mut c) = client.take() {
                        let _ = c.clear_activity().await;
                    }
                    last_sent_sig = None;
                    pause_clear_deadline = None;
                    if rx.changed().await.is_err() {
                        break;
                    }
                    continue;
                }

                if desired.is_playing && !desired.title.trim().is_empty() {
                    pause_clear_deadline = None;

                    if client.is_none() {
                        let now = tokio::time::Instant::now();
                        if now >= next_connect_retry {
                            client = DiscordIpcClient::connect(&app_id).await;
                            if client.is_none() {
                                next_connect_retry = now + Duration::from_secs(5);
                            }
                        }
                    }

                    if let Some(ref mut c) = client {
                        let now_ms = SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .map(|d| d.as_millis() as u64)
                            .unwrap_or(0);
                        let calc_start = now_ms.saturating_sub(desired.position_ms);
                        let calc_end = if desired.duration_ms > 0 {
                            calc_start.saturating_add(desired.duration_ms)
                        } else {
                            0
                        };

                        let sig = (
                            desired.title.clone(),
                            desired.artist.clone(),
                            desired.artwork_url.clone(),
                            desired.jam_url.clone(),
                        );
                        let seek_drift =
                            (calc_start as i64 - last_sent_epoch_start_ms as i64).abs() > 2500;
                        let should_push = last_sent_sig.as_ref() != Some(&sig) || seek_drift;

                        if should_push {
                            let ok = c
                                .set_playing_rich(
                                    &desired.title,
                                    &desired.artist,
                                    &desired.album,
                                    &desired.artwork_url,
                                    calc_start,
                                    calc_end,
                                    &desired.jam_url,
                                )
                                .await;
                            if ok {
                                last_sent_sig = Some(sig);
                                last_sent_epoch_start_ms = calc_start;
                            } else {
                                client = None;
                                last_sent_sig = None;
                                next_connect_retry =
                                    tokio::time::Instant::now() + Duration::from_secs(3);
                            }
                        }
                    }

                    // If not yet connected, wake periodically to retry Discord IPC socket.
                    if client.is_none() {
                        tokio::select! {
                            res = rx.changed() => {
                                if res.is_err() { break; }
                            }
                            _ = tokio::time::sleep_until(next_connect_retry) => {}
                        }
                    } else if rx.changed().await.is_err() {
                        break;
                    }
                } else {
                    // Paused or stopped: wait 5s before clearing presence so quick pause/resume doesn't flicker.
                    if last_sent_sig.is_some() && client.is_some() {
                        let deadline = pause_clear_deadline.get_or_insert_with(|| {
                            tokio::time::Instant::now() + Duration::from_secs(5)
                        });
                        tokio::select! {
                            res = rx.changed() => {
                                if res.is_err() { break; }
                            }
                            _ = tokio::time::sleep_until(*deadline) => {
                                if let Some(ref mut c) = client {
                                    if !c.clear_activity().await {
                                        client = None;
                                    }
                                }
                                last_sent_sig = None;
                                pause_clear_deadline = None;
                            }
                        }
                    } else if rx.changed().await.is_err() {
                        break;
                    }
                }
            }
        });
        Self { tx }
    }

    pub fn update_state(
        &self,
        enabled: bool,
        is_playing: bool,
        title: &str,
        artist: &str,
        album: &str,
        artwork_url: &str,
        jam_url: &str,
        position_ms: u64,
        duration_ms: u64,
    ) {
        let next = PresenceDesired {
            enabled,
            is_playing,
            title: title.to_string(),
            artist: artist.to_string(),
            album: album.to_string(),
            artwork_url: artwork_url.to_string(),
            jam_url: jam_url.to_string(),
            position_ms,
            duration_ms,
        };
        self.tx.send_if_modified(|cur| {
            let sig_changed = cur.enabled != next.enabled
                || cur.is_playing != next.is_playing
                || cur.title != next.title
                || cur.artist != next.artist
                || cur.album != next.album
                || cur.artwork_url != next.artwork_url
                || cur.jam_url != next.jam_url
                || cur.duration_ms != next.duration_ms;
            let pos_jumped =
                (cur.position_ms as i64 - next.position_ms as i64).abs() > 2500;
            if sig_changed || pos_jumped {
                *cur = next;
                true
            } else {
                false
            }
        });
    }

    pub fn clear(&self) {
        self.tx.send_if_modified(|cur| {
            if !cur.enabled && !cur.is_playing && cur.title.is_empty() {
                false
            } else {
                *cur = PresenceDesired::default();
                true
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_discord_ipc_frame_with_little_endian_header() {
        let frame = DiscordIpcClient::encode_frame(0, &json!({"v": 1}));
        assert_eq!(&frame[0..4], &[0, 0, 0, 0]);
        let len = u32::from_le_bytes([frame[4], frame[5], frame[6], frame[7]]) as usize;
        assert_eq!(len, frame.len() - 8);
    }

    #[test]
    fn sanitize_pads_short_discord_fields() {
        assert_eq!(sanitize_rpc_field("A", "Fallback"), "A ");
        assert_eq!(sanitize_rpc_field("  ", "Fallback"), "Fallback");
    }

    #[test]
    fn includes_flatpak_and_snap_socket_candidates() {
        let paths = DiscordIpcClient::socket_candidates();
        assert!(paths.iter().any(|p| p.to_string_lossy().contains("com.discordapp.Discord/discord-ipc-0")));
        assert!(paths.iter().any(|p| p.to_string_lossy().contains("snap.discord/discord-ipc-0")));
    }

    #[test]
    fn builds_activity_with_rustwave_logo_and_two_buttons() {
        let act = DiscordIpcClient::build_activity(
            "Those Eyes",
            "New West",
            "",
            "https://example.com/art.jpg",
            1000,
            2000,
            "https://jam.clashgram.org/?code=ABC123",
        );
        assert_eq!(act["assets"]["small_image"], RUSTWAVE_DISCORD_LOGO);
        assert_eq!(act["assets"]["small_text"], "RustWave");
        assert_eq!(act["buttons"][0]["label"], "Listen Together");
        assert_eq!(act["buttons"][0]["url"], "https://jam.clashgram.org/?code=ABC123");
        assert_eq!(act["buttons"][1]["label"], "Get RustWave");
        assert_eq!(act["buttons"][1]["url"], RUSTWAVE_GITHUB_URL);

        let fallback = DiscordIpcClient::build_activity("Song", "Artist", "", "", 0, 0, "");
        assert_eq!(fallback["assets"]["large_image"], RUSTWAVE_DISCORD_LOGO);
        assert_eq!(fallback["buttons"][0]["url"], RUSTWAVE_DEFAULT_JAM_URL);
    }
}
