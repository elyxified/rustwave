use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use tokio::sync::mpsc;
use zbus::{interface, object_server::SignalEmitter, zvariant::Value};

use lastwave_audio::{AudioEngine, PlaybackSnapshot};
use lastwave_core::RepeatMode;

#[derive(Debug, Clone)]
pub enum MprisCommand {
    Next,
    Previous,
    PlayPause,
    Play,
    Pause,
}

struct MprisRoot;

#[interface(name = "org.mpris.MediaPlayer2")]
impl MprisRoot {
    fn raise(&self) {}
    fn quit(&self) {}

    #[zbus(property)]
    fn can_quit(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn can_raise(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn has_track_list(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn identity(&self) -> &str {
        "RustWave"
    }

    #[zbus(property)]
    fn desktop_entry(&self) -> &str {
        "rustwave"
    }

    #[zbus(property)]
    fn supported_uri_schemes(&self) -> Vec<String> {
        Vec::new()
    }

    #[zbus(property)]
    fn supported_mime_types(&self) -> Vec<String> {
        vec![
            "audio/flac".into(),
            "audio/mp4".into(),
            "audio/mpeg".into(),
            "audio/ogg".into(),
            "audio/wav".into(),
        ]
    }
}

struct MprisPlayer {
    audio: AudioEngine,
    tx: mpsc::UnboundedSender<MprisCommand>,
    track_id_state: Arc<Mutex<(String, u64)>>,
}

impl MprisPlayer {
    fn current_track_object_path(&self, track_key: &str) -> String {
        if track_key.is_empty() {
            return "/org/mpris/MediaPlayer2/TrackList/NoTrack".to_string();
        }
        let mut guard = self.track_id_state.lock();
        if guard.0 != track_key {
            guard.0 = track_key.to_string();
            guard.1 = guard.1.saturating_add(1).max(1);
        }
        format!("/org/rustwave/track/{}", guard.1)
    }
}

#[interface(name = "org.mpris.MediaPlayer2.Player")]
impl MprisPlayer {
    fn next(&self) {
        let _ = self.tx.send(MprisCommand::Next);
    }

    fn previous(&self) {
        let _ = self.tx.send(MprisCommand::Previous);
    }

    fn pause(&self) {
        self.audio.pause();
        let _ = self.tx.send(MprisCommand::Pause);
    }

    fn play_pause(&self) {
        self.audio.toggle_play_pause();
        let _ = self.tx.send(MprisCommand::PlayPause);
    }

    fn stop(&self) {
        self.audio.pause();
    }

    fn play(&self) {
        self.audio.play();
        let _ = self.tx.send(MprisCommand::Play);
    }

    async fn seek(
        &self,
        #[zbus(signal_emitter)] ctxt: SignalEmitter<'_>,
        offset_us: i64,
    ) {
        let cur_us = (self.audio.position_ms() as i64) * 1000;
        let next_ms = ((cur_us + offset_us).max(0) / 1000) as u64;
        self.audio.seek_ms(next_ms);
        let _ = Self::seeked(&ctxt, (next_ms as i64) * 1000).await;
    }

    async fn set_position(
        &self,
        #[zbus(signal_emitter)] ctxt: SignalEmitter<'_>,
        _track_id: zbus::zvariant::ObjectPath<'_>,
        position_us: i64,
    ) {
        let next_ms = (position_us.max(0) / 1000) as u64;
        self.audio.seek_ms(next_ms);
        let _ = Self::seeked(&ctxt, (next_ms as i64) * 1000).await;
    }

    #[zbus(signal)]
    async fn seeked(ctxt: &SignalEmitter<'_>, position: i64) -> zbus::Result<()>;

    #[zbus(property)]
    fn playback_status(&self) -> String {
        if !self.audio.has_current_track() {
            "Stopped"
        } else if self.audio.is_playing() {
            "Playing"
        } else {
            "Paused"
        }
        .to_string()
    }

    #[zbus(property)]
    fn loop_status(&self) -> String {
        self.audio.repeat_mode().mpris_loop_status().to_string()
    }

    #[zbus(property)]
    fn set_loop_status(&self, status: &str) {
        let mode = match status {
            "Track" => RepeatMode::One,
            "Playlist" => RepeatMode::All,
            _ => RepeatMode::Off,
        };
        self.audio.set_repeat_mode(mode);
    }

    #[zbus(property)]
    fn shuffle(&self) -> bool {
        self.audio.shuffle_enabled()
    }

    #[zbus(property)]
    fn set_shuffle(&self, enabled: bool) {
        self.audio.set_shuffle(enabled);
    }

    #[zbus(property)]
    fn volume(&self) -> f64 {
        self.audio.volume() as f64
    }

    #[zbus(property)]
    fn set_volume(&self, vol: f64) {
        self.audio.set_volume(vol.clamp(0.0, 1.0) as f32);
    }

    #[zbus(property)]
    fn rate(&self) -> f64 {
        self.audio.speed() as f64
    }

    #[zbus(property)]
    fn set_rate(&self, rate: f64) {
        self.audio.set_speed(rate as f32);
    }

    #[zbus(property)]
    fn minimum_rate(&self) -> f64 {
        0.5
    }

    #[zbus(property)]
    fn maximum_rate(&self) -> f64 {
        2.0
    }

    #[zbus(property(emits_changed_signal = "false"))]
    fn position(&self) -> i64 {
        (self.audio.position_ms() as i64) * 1000
    }

    #[zbus(property)]
    fn metadata(&self) -> HashMap<String, Value<'static>> {
        let mut map = HashMap::new();
        if let Some(t) = self.audio.current_track() {
            let key = t.media_id();
            let obj_path = self.current_track_object_path(&key);
            if let Ok(op) = zbus::zvariant::ObjectPath::try_from(obj_path) {
                map.insert("mpris:trackid".into(), Value::from(op.into_owned()));
            }
            map.insert("xesam:title".into(), Value::from(t.title));
            if !t.artist.is_empty() {
                map.insert("xesam:artist".into(), Value::from(vec![t.artist]));
            }
            if !t.album.is_empty() {
                map.insert("xesam:album".into(), Value::from(t.album));
            }
            if !t.artwork_url.is_empty() {
                map.insert("mpris:artUrl".into(), Value::from(t.artwork_url));
            }
            let dur = self.audio.duration_ms().max(t.duration_ms);
            if dur > 0 {
                map.insert(
                    "mpris:length".into(),
                    Value::from((dur as i64) * 1000),
                );
            }
        } else {
            map.insert(
                "mpris:trackid".into(),
                Value::from(zbus::zvariant::ObjectPath::from_static_str_unchecked(
                    "/org/mpris/MediaPlayer2/TrackList/NoTrack",
                )),
            );
        }
        map
    }

    #[zbus(property)]
    fn can_go_next(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_go_previous(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_play(&self) -> bool {
        self.audio.has_current_track()
    }

    #[zbus(property)]
    fn can_pause(&self) -> bool {
        self.audio.has_current_track()
    }

    #[zbus(property)]
    fn can_seek(&self) -> bool {
        self.audio.duration_ms() > 0
    }

    #[zbus(property)]
    fn can_control(&self) -> bool {
        true
    }
}

fn playback_status_str(snap: &PlaybackSnapshot) -> &'static str {
    if snap.current.is_none() {
        "Stopped"
    } else if snap.is_playing {
        "Playing"
    } else {
        "Paused"
    }
}

#[derive(PartialEq, Clone, Default)]
struct MprisObserved {
    status: &'static str,
    track_key: String,
    title: String,
    artist: String,
    album: String,
    artwork_url: String,
    duration_ms: u64,
    repeat_mode: RepeatMode,
    shuffle: bool,
    vol_pct: i32,
    speed_pct: i32,
    can_play: bool,
    can_seek: bool,
}

impl MprisObserved {
    fn from_snapshot(snap: &PlaybackSnapshot) -> Self {
        let (track_key, title, artist, album, artwork_url) = if let Some(ref t) = snap.current {
            (
                t.media_id(),
                t.title.clone(),
                t.artist.clone(),
                t.album.clone(),
                t.artwork_url.clone(),
            )
        } else {
            Default::default()
        };
        Self {
            status: playback_status_str(snap),
            track_key,
            title,
            artist,
            album,
            artwork_url,
            duration_ms: snap.duration_ms,
            repeat_mode: snap.repeat_mode,
            shuffle: snap.shuffle_enabled,
            vol_pct: (snap.volume * 100.0).round() as i32,
            speed_pct: (snap.speed * 100.0).round() as i32,
            can_play: snap.current.is_some(),
            can_seek: snap.duration_ms > 0,
        }
    }
}

/// Spawns `org.mpris.MediaPlayer2.rustwave` on the Linux session D-Bus and emits
/// live `PropertiesChanged` + `Seeked` signals for shells like Noctalia/Quickshell.
pub fn spawn_mpris_service(audio: AudioEngine) -> mpsc::UnboundedReceiver<MprisCommand> {
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let Ok(conn) = zbus::Connection::session().await else {
            return;
        };
        let path = "/org/mpris/MediaPlayer2";
        if conn.object_server().at(path, MprisRoot).await.is_err() {
            return;
        }
        let player = MprisPlayer {
            audio: audio.clone(),
            tx,
            track_id_state: Arc::new(Mutex::new((String::new(), 0))),
        };
        if conn.object_server().at(path, player).await.is_err() {
            return;
        }
        let _ = conn.request_name("org.mpris.MediaPlayer2.rustwave").await;

        let Ok(iface_ref) = conn.object_server().interface::<_, MprisPlayer>(path).await else {
            return;
        };

        let mut snap = audio.snapshot();
        let mut seen_ver = audio.meta_version();
        let mut obs_ver = seen_ver;
        let mut obs_status = playback_status_str(&snap);
        let mut prev = MprisObserved::from_snapshot(&snap);
        let mut prev_pos_ms = snap.position_ms;
        let mut prev_tick = Instant::now();
        let mut tick = tokio::time::interval(Duration::from_millis(200));

        loop {
            tick.tick().await;
            let now = Instant::now();
            let elapsed_ms = now.duration_since(prev_tick).as_millis() as i64;
            prev_tick = now;

            if !audio.poll_snapshot(&mut snap, &mut seen_ver) {
                continue;
            }
            let cur_status = playback_status_str(&snap);
            if seen_ver == obs_ver && cur_status == obs_status {
                let same_track = !prev.track_key.is_empty();
                let expected_pos = if prev.status == "Playing" {
                    prev_pos_ms as i64 + (elapsed_ms as f64 * snap.speed as f64) as i64
                } else {
                    prev_pos_ms as i64
                };
                if same_track && (snap.position_ms as i64 - expected_pos).abs() > 2200 {
                    let ctxt = iface_ref.signal_emitter();
                    let _ = MprisPlayer::seeked(ctxt, (snap.position_ms as i64) * 1000).await;
                }
                prev_pos_ms = snap.position_ms;
                continue;
            }
            obs_ver = seen_ver;
            obs_status = cur_status;
            let cur = MprisObserved::from_snapshot(&snap);

            let meta_changed = cur.track_key != prev.track_key
                || cur.title != prev.title
                || cur.artist != prev.artist
                || cur.album != prev.album
                || cur.artwork_url != prev.artwork_url
                || cur.duration_ms != prev.duration_ms;

            let status_changed = cur.status != prev.status;
            let loop_changed = cur.repeat_mode != prev.repeat_mode;
            let shuffle_changed = cur.shuffle != prev.shuffle;
            let vol_changed = cur.vol_pct != prev.vol_pct;
            let rate_changed = cur.speed_pct != prev.speed_pct;
            let can_play_changed = cur.can_play != prev.can_play;
            let can_seek_changed = cur.can_seek != prev.can_seek;

            let same_track = !cur.track_key.is_empty() && cur.track_key == prev.track_key;
            let expected_pos = if prev.status == "Playing" {
                prev_pos_ms as i64 + (elapsed_ms as f64 * snap.speed as f64) as i64
            } else {
                prev_pos_ms as i64
            };
            let jumped = same_track && (snap.position_ms as i64 - expected_pos).abs() > 2200;

            if meta_changed
                || status_changed
                || loop_changed
                || shuffle_changed
                || vol_changed
                || rate_changed
                || can_play_changed
                || can_seek_changed
                || jumped
            {
                let p = iface_ref.get().await;
                let ctxt = iface_ref.signal_emitter();
                if status_changed {
                    let _ = p.playback_status_changed(ctxt).await;
                }
                if meta_changed {
                    let _ = p.metadata_changed(ctxt).await;
                }
                if loop_changed {
                    let _ = p.loop_status_changed(ctxt).await;
                }
                if shuffle_changed {
                    let _ = p.shuffle_changed(ctxt).await;
                }
                if vol_changed {
                    let _ = p.volume_changed(ctxt).await;
                }
                if rate_changed {
                    let _ = p.rate_changed(ctxt).await;
                }
                if can_play_changed {
                    let _ = p.can_play_changed(ctxt).await;
                    let _ = p.can_pause_changed(ctxt).await;
                }
                if can_seek_changed {
                    let _ = p.can_seek_changed(ctxt).await;
                }
                if jumped {
                    let _ = MprisPlayer::seeked(ctxt, (snap.position_ms as i64) * 1000).await;
                }
            }

            prev = cur;
            prev_pos_ms = snap.position_ms;
        }
    });
    rx
}
