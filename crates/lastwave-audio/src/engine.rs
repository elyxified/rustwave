use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use symphonia::core::probe::Hint;

use lastwave_core::{PlayableTrack, RepeatMode};

use crate::decoder::{
    DecodedAudio, ProgressiveByteStream, StreamingPcm, decode_streaming_source,
    hint_for_content_type, stream_http_chunks,
};
use crate::eq::BiquadEqChain;
use crate::output::{BitPerfectReason, PcmFormat};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaybackSnapshot {
    pub current: Option<PlayableTrack>,
    pub queue: Vec<PlayableTrack>,
    pub queue_index: usize,
    pub is_playing: bool,
    pub is_loading: bool,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub volume: f32,
    pub shuffle_enabled: bool,
    pub repeat_mode: RepeatMode,
    pub speed: f32,
    pub eq_enabled: bool,
    pub eq_preset: String,
    pub eq_bands_db: [f32; 10],
    pub headphone_profile_id: String,
    pub bit_perfect_requested: bool,
    pub bit_perfect_status: BitPerfectReason,
    pub output_format: Option<PcmFormat>,
    pub quality_badge: String,
    pub stream_codec: String,
    pub stream_bitrate_kbps: u32,
    pub is_lossless: bool,
    pub output_device_name: String,
    pub vu_level: f32,
    pub last_error: Option<String>,
}

impl Default for PlaybackSnapshot {
    fn default() -> Self {
        Self {
            current: None,
            queue: Vec::new(),
            queue_index: 0,
            is_playing: false,
            is_loading: false,
            position_ms: 0,
            duration_ms: 0,
            volume: 0.85,
            shuffle_enabled: false,
            repeat_mode: RepeatMode::Off,
            speed: 1.0,
            eq_enabled: false,
            eq_preset: "Default".to_string(),
            eq_bands_db: [0.0; 10],
            headphone_profile_id: "off".to_string(),
            bit_perfect_requested: false,
            bit_perfect_status: BitPerfectReason::SharedMode,
            output_format: None,
            quality_badge: "AAC".to_string(),
            stream_codec: "AAC".to_string(),
            stream_bitrate_kbps: 0,
            is_lossless: false,
            output_device_name: "System Default".to_string(),
            vu_level: 0.0,
            last_error: None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum AudioCommand {
    LoadDecoded {
        track: PlayableTrack,
        audio: Arc<DecodedAudio>,
        quality_badge: String,
    },
    Play,
    Pause,
    SeekMs(u64),
    Stop,
    SetVolume(f32),
    UpdateEq {
        enabled: bool,
        preset: String,
        bands_db: [f32; 10],
        headphone_profile_id: String,
    },
    SetBitPerfect(bool),
    SetDeviceId(String),
}

struct SharedAudioBuffer {
    audio: Option<Arc<StreamingPcm>>,
    cursor_frame: usize,
    sample_rate_out: u32,
    channels_out: u16,
    eq_chain: BiquadEqChain,
    eq_enabled: bool,
    eq_bands_db: [f32; 10],
    headphone_profile_id: String,
    volume: f32,
    speed: f32,
    bit_perfect: bool,
    is_playing: bool,
    vu_level: f32,
}

/// Pure-Rust CPAL + Symphonia + Biquad progressive audio playback engine.
#[derive(Clone)]
pub struct AudioEngine {
    snapshot: Arc<Mutex<PlaybackSnapshot>>,
    shared: Arc<Mutex<SharedAudioBuffer>>,
    playing_flag: Arc<AtomicBool>,
    position_ms_atomic: Arc<AtomicU64>,
    duration_ms_atomic: Arc<AtomicU64>,
    vu_bits_atomic: Arc<AtomicU32>,
    track_finished_flag: Arc<AtomicBool>,
    meta_version: Arc<AtomicU64>,
    generation: Arc<AtomicU64>,
    active_cancel: Arc<Mutex<Option<Arc<AtomicBool>>>>,
    _stream_holder: Arc<Mutex<Option<SendStream>>>,
}

struct SendStream(#[allow(dead_code)] cpal::Stream);
unsafe impl Send for SendStream {}
unsafe impl Sync for SendStream {}

impl Default for AudioEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioEngine {
    pub fn new() -> Self {
        let eq_chain = BiquadEqChain::new(48_000, 2, false, &[0.0; 10], "off");
        let shared = Arc::new(Mutex::new(SharedAudioBuffer {
            audio: None,
            cursor_frame: 0,
            sample_rate_out: 48_000,
            channels_out: 2,
            eq_chain,
            eq_enabled: false,
            eq_bands_db: [0.0; 10],
            headphone_profile_id: "off".to_string(),
            volume: 0.85,
            speed: 1.0,
            bit_perfect: false,
            is_playing: false,
            vu_level: 0.0,
        }));
        let snapshot = Arc::new(Mutex::new(PlaybackSnapshot::default()));
        let playing_flag = Arc::new(AtomicBool::new(false));
        let position_ms_atomic = Arc::new(AtomicU64::new(0));
        let duration_ms_atomic = Arc::new(AtomicU64::new(0));
        let vu_bits_atomic = Arc::new(AtomicU32::new(0));
        let track_finished_flag = Arc::new(AtomicBool::new(false));
        let meta_version = Arc::new(AtomicU64::new(1));
        let generation = Arc::new(AtomicU64::new(0));
        let active_cancel = Arc::new(Mutex::new(None));
        let stream_holder = Arc::new(Mutex::new(None));

        let engine = Self {
            snapshot,
            shared,
            playing_flag,
            position_ms_atomic,
            duration_ms_atomic,
            vu_bits_atomic,
            track_finished_flag,
            meta_version,
            generation,
            active_cancel,
            _stream_holder: stream_holder,
        };
        engine.ensure_output_stream(None);
        engine
    }

    #[inline]
    pub fn meta_version(&self) -> u64 {
        self.meta_version.load(Ordering::Acquire)
    }

    pub fn snapshot(&self) -> PlaybackSnapshot {
        let mut snap = self.snapshot.lock().clone();
        snap.position_ms = self.position_ms_atomic.load(Ordering::Relaxed);
        let dur = self.duration_ms_atomic.load(Ordering::Relaxed);
        if dur > 0 {
            snap.duration_ms = dur;
        }
        snap.vu_level = f32::from_bits(self.vu_bits_atomic.load(Ordering::Relaxed));
        snap.is_playing = self.playing_flag.load(Ordering::Relaxed);
        snap
    }

    /// Lock-free hot-path snapshot updater: only clones `queue`/`current` when
    /// metadata or settings change (`meta_version` bumps).
    pub fn poll_snapshot(&self, dst: &mut PlaybackSnapshot, seen_version: &mut u64) -> bool {
        let mut changed = false;
        let cur_ver = self.meta_version.load(Ordering::Acquire);
        if cur_ver != *seen_version {
            *dst = self.snapshot.lock().clone();
            *seen_version = cur_ver;
            changed = true;
        }
        let is_playing = self.playing_flag.load(Ordering::Relaxed);
        let pos_ms = self.position_ms_atomic.load(Ordering::Relaxed);
        let dur_atomic = self.duration_ms_atomic.load(Ordering::Relaxed);
        let dur_ms = if dur_atomic > 0 {
            dur_atomic
        } else {
            dst.duration_ms
        };
        let vu = f32::from_bits(self.vu_bits_atomic.load(Ordering::Relaxed));

        if dst.is_playing != is_playing
            || dst.position_ms != pos_ms
            || dst.duration_ms != dur_ms
            || (dst.vu_level - vu).abs() > 0.01
        {
            changed = true;
        }
        dst.is_playing = is_playing;
        dst.position_ms = pos_ms;
        dst.duration_ms = dur_ms;
        dst.vu_level = vu;
        changed
    }

    pub fn take_track_finished(&self) -> bool {
        self.track_finished_flag.swap(false, Ordering::AcqRel)
    }

    pub fn has_loaded_audio(&self) -> bool {
        self.shared.lock().audio.is_some()
    }

    pub fn restore_paused_state(
        &self,
        queue: Vec<PlayableTrack>,
        queue_index: usize,
        position_ms: u64,
        duration_ms: u64,
    ) {
        if queue.is_empty() {
            return;
        }
        let idx = queue_index.min(queue.len() - 1);
        let current = queue.get(idx).cloned();
        let dur = duration_ms.max(current.as_ref().map(|t| t.duration_ms).unwrap_or(0));
        {
            let mut sh = self.shared.lock();
            sh.is_playing = false;
            sh.audio = None;
            sh.cursor_frame = 0;
        }
        self.playing_flag.store(false, Ordering::Relaxed);
        self.track_finished_flag.store(false, Ordering::Relaxed);
        self.position_ms_atomic.store(position_ms.min(dur.max(position_ms)), Ordering::Relaxed);
        self.duration_ms_atomic.store(dur, Ordering::Relaxed);
        {
            let mut snap = self.snapshot.lock();
            snap.queue = queue;
            snap.queue_index = idx;
            snap.current = current;
            snap.is_playing = false;
            snap.is_loading = false;
            snap.position_ms = position_ms;
            snap.duration_ms = dur;
            snap.last_error = None;
        }
        self.meta_version.fetch_add(1, Ordering::Release);
    }

    pub fn set_queue(&self, queue: Vec<PlayableTrack>, index: usize) {
        let mut snap = self.snapshot.lock();
        snap.queue = queue;
        snap.queue_index = index.min(snap.queue.len().saturating_sub(1));
        snap.current = snap.queue.get(snap.queue_index).cloned();
        self.meta_version.fetch_add(1, Ordering::Release);
    }

    pub fn set_loading(&self, track: PlayableTrack, loading: bool, error: Option<String>) {
        let mut snap = self.snapshot.lock();
        snap.current = Some(track);
        snap.is_loading = loading;
        snap.last_error = error;
        self.meta_version.fetch_add(1, Ordering::Release);
    }

    pub fn set_stream_metadata(&self, codec: String, bitrate_kbps: u32, is_lossless: bool) {
        let mut snap = self.snapshot.lock();
        snap.stream_codec = codec;
        snap.stream_bitrate_kbps = bitrate_kbps;
        snap.is_lossless = is_lossless;
        self.meta_version.fetch_add(1, Ordering::Release);
    }

    pub fn set_speed(&self, speed: f32) {
        let s = speed.clamp(0.5, 2.0);
        self.shared.lock().speed = s;
        let mut snap = self.snapshot.lock();
        snap.speed = s;
        self.meta_version.fetch_add(1, Ordering::Release);
    }

    pub fn load_and_play_source(
        &self,
        track: PlayableTrack,
        source_url_or_path: String,
        headers: HashMap<String, String>,
        mime_hint: String,
        quality_badge: String,
    ) {
        let play_gen = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        if let Some(prev) = self.active_cancel.lock().take() {
            prev.store(true, Ordering::Relaxed);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        *self.active_cancel.lock() = Some(Arc::clone(&cancel));

        {
            let mut snap = self.snapshot.lock();
            snap.current = Some(track.clone());
            snap.is_loading = true;
            snap.last_error = None;
            snap.quality_badge = quality_badge.clone();
            snap.duration_ms = track.duration_ms;
            snap.position_ms = 0;
        }
        {
            let mut sh = self.shared.lock();
            sh.is_playing = false;
            if let Some(prev_pcm) = sh.audio.take() {
                prev_pcm.wake_decoder();
            }
            sh.cursor_frame = 0;
        }
        self.playing_flag.store(false, Ordering::Relaxed);
        self.track_finished_flag.store(false, Ordering::Relaxed);
        self.position_ms_atomic.store(0, Ordering::Relaxed);
        self.duration_ms_atomic.store(track.duration_ms, Ordering::Relaxed);
        self.vu_bits_atomic.store(0, Ordering::Relaxed);
        self.meta_version.fetch_add(1, Ordering::Release);

        let engine = self.clone();

        if source_url_or_path.starts_with("http://") || source_url_or_path.starts_with("https://") {
            let (byte_stream, writer) = ProgressiveByteStream::new(None);
            let writer = Arc::new(writer);
            let url = source_url_or_path;
            let cancel_http = Arc::clone(&cancel);
            let engine_err = engine.clone();
            let writer_abort = Arc::clone(&writer);
            tokio::spawn(async move {
                tokio::spawn(async move {
                    while !cancel_http.load(Ordering::Relaxed) {
                        tokio::time::sleep(Duration::from_millis(120)).await;
                    }
                    writer_abort.abort();
                });
                if let Err(err) = stream_http_chunks(url, headers, Arc::clone(&writer)).await {
                    writer.fail(err.to_string());
                    if engine_err.generation.load(Ordering::Relaxed) == play_gen {
                        let mut snap = engine_err.snapshot.lock();
                        snap.is_loading = false;
                        snap.is_playing = false;
                        snap.last_error = Some(err.to_string());
                        engine_err.playing_flag.store(false, Ordering::Relaxed);
                        engine_err.meta_version.fetch_add(1, Ordering::Release);
                    }
                }
            });

            let hint = hint_for_content_type(&mime_hint);
            let cancel_dec = Arc::clone(&cancel);
            std::thread::spawn(move || {
                let eng_ready = engine.clone();
                let track_ready = track.clone();
                let badge_ready = quality_badge.clone();
                let res = decode_streaming_source(
                    Box::new(byte_stream),
                    hint,
                    cancel_dec,
                    move |pcm| {
                        if eng_ready.generation.load(Ordering::Relaxed) == play_gen {
                            eng_ready.attach_streaming_pcm(track_ready, pcm, badge_ready);
                        }
                    },
                );
                if let Err(err) = res {
                    if engine.generation.load(Ordering::Relaxed) == play_gen {
                        let mut snap = engine.snapshot.lock();
                        snap.is_loading = false;
                        snap.is_playing = false;
                        snap.last_error = Some(err.to_string());
                        engine.playing_flag.store(false, Ordering::Relaxed);
                        engine.meta_version.fetch_add(1, Ordering::Release);
                    }
                }
            });
        } else {
            // Stream local files via the bounded 16 MiB PCM window instead of loading
            // an entire uncompressed Hi-Res FLAC/WAV file into memory at once.
            let p = PathBuf::from(source_url_or_path);
            let cancel_dec = Arc::clone(&cancel);
            std::thread::spawn(move || {
                let file = match File::open(&p) {
                    Ok(f) => f,
                    Err(err) => {
                        if engine.generation.load(Ordering::Relaxed) == play_gen {
                            let mut snap = engine.snapshot.lock();
                            snap.is_loading = false;
                            snap.is_playing = false;
                            snap.last_error = Some(err.to_string());
                            engine.playing_flag.store(false, Ordering::Relaxed);
                            engine.meta_version.fetch_add(1, Ordering::Release);
                        }
                        return;
                    }
                };
                let mut hint = Hint::new();
                if let Some(ext) = p.extension().and_then(|e| e.to_str()) {
                    hint.with_extension(ext);
                }
                let eng_ready = engine.clone();
                let track_ready = track.clone();
                let badge_ready = quality_badge.clone();
                let res = decode_streaming_source(
                    Box::new(file),
                    hint,
                    cancel_dec,
                    move |pcm| {
                        if eng_ready.generation.load(Ordering::Relaxed) == play_gen {
                            eng_ready.attach_streaming_pcm(track_ready, pcm, badge_ready);
                        }
                    },
                );
                if let Err(err) = res {
                    if engine.generation.load(Ordering::Relaxed) == play_gen {
                        let mut snap = engine.snapshot.lock();
                        snap.is_loading = false;
                        snap.is_playing = false;
                        snap.last_error = Some(err.to_string());
                        engine.playing_flag.store(false, Ordering::Relaxed);
                        engine.meta_version.fetch_add(1, Ordering::Release);
                    }
                }
            });
        }
    }

    pub fn attach_streaming_pcm(
        &self,
        track: PlayableTrack,
        pcm: Arc<StreamingPcm>,
        quality_badge: String,
    ) {
        let (sr, ch, bd, dur) = {
            let d = pcm.inner.lock();
            (d.sample_rate, d.channels, d.bit_depth, d.duration_ms)
        };
        let dur_ms = dur.max(track.duration_ms);
        let fmt = PcmFormat {
            sample_rate_hz: sr,
            bit_depth: bd,
            channels: ch,
        };
        {
            let mut sh = self.shared.lock();
            sh.audio = Some(pcm);
            sh.cursor_frame = 0;
            sh.is_playing = true;
            sh.eq_chain = BiquadEqChain::new(
                sh.sample_rate_out,
                sh.channels_out as usize,
                sh.eq_enabled && !sh.bit_perfect,
                &sh.eq_bands_db,
                if sh.bit_perfect {
                    "off"
                } else {
                    &sh.headphone_profile_id
                },
            );
        }
        self.track_finished_flag.store(false, Ordering::Relaxed);
        self.position_ms_atomic.store(0, Ordering::Relaxed);
        self.duration_ms_atomic.store(dur_ms, Ordering::Relaxed);
        self.playing_flag.store(true, Ordering::Relaxed);
        {
            let mut snap = self.snapshot.lock();
            snap.current = Some(track);
            snap.is_loading = false;
            snap.is_playing = true;
            snap.duration_ms = dur_ms;
            snap.position_ms = 0;
            snap.output_format = Some(fmt);
            snap.quality_badge = quality_badge;
            snap.last_error = None;
        }
        self.meta_version.fetch_add(1, Ordering::Release);
    }

    pub fn load_decoded(
        &self,
        track: PlayableTrack,
        audio: Arc<DecodedAudio>,
        quality_badge: String,
    ) {
        let pcm = StreamingPcm::from_decoded((*audio).clone());
        self.attach_streaming_pcm(track, pcm, quality_badge);
    }

    pub fn play(&self) {
        let mut sh = self.shared.lock();
        if sh.audio.is_some() {
            sh.is_playing = true;
            self.playing_flag.store(true, Ordering::Relaxed);
            self.snapshot.lock().is_playing = true;
            self.meta_version.fetch_add(1, Ordering::Release);
        }
    }

    pub fn pause(&self) {
        let mut sh = self.shared.lock();
        sh.is_playing = false;
        sh.vu_level = 0.0;
        self.playing_flag.store(false, Ordering::Relaxed);
        self.vu_bits_atomic.store(0, Ordering::Relaxed);
        self.snapshot.lock().is_playing = false;
        self.meta_version.fetch_add(1, Ordering::Release);
    }

    pub fn toggle_play_pause(&self) {
        if self.playing_flag.load(Ordering::Relaxed) {
            self.pause();
        } else {
            self.play();
        }
    }

    pub fn seek_ms(&self, pos_ms: u64) {
        let mut sh = self.shared.lock();
        if let Some(audio) = sh.audio.as_ref().map(Arc::clone) {
            let mut d = audio.inner.lock();
            let ch = d.channels.max(1) as usize;
            let target_frame = ((pos_ms as f64 / 1000.0) * d.sample_rate as f64) as usize;
            let buf_end_frame = d.base_frame + (d.samples.len() / ch);
            if target_frame >= d.base_frame && target_frame < buf_end_frame {
                sh.cursor_frame = target_frame;
                audio.playback_frame_hint.store(target_frame, Ordering::Relaxed);
            } else {
                d.samples.clear();
                d.base_frame = target_frame;
                d.finished = false;
                sh.cursor_frame = target_frame;
                audio.playback_frame_hint.store(target_frame, Ordering::Relaxed);
                audio.seek_request_ms.store(pos_ms as i64, Ordering::Release);
                audio.wake_decoder();
            }
            drop(d);
            self.track_finished_flag.store(false, Ordering::Relaxed);
            self.position_ms_atomic.store(pos_ms, Ordering::Relaxed);
            self.snapshot.lock().position_ms = pos_ms;
            self.meta_version.fetch_add(1, Ordering::Release);
        }
    }

    pub fn set_volume(&self, volume: f32) {
        let v = volume.clamp(0.0, 1.0);
        self.shared.lock().volume = v;
        self.snapshot.lock().volume = v;
        self.meta_version.fetch_add(1, Ordering::Release);
    }

    pub fn set_eq(
        &self,
        enabled: bool,
        preset: String,
        bands_db: [f32; 10],
        headphone_profile_id: String,
    ) {
        {
            let mut sh = self.shared.lock();
            sh.eq_enabled = enabled;
            sh.eq_bands_db = bands_db;
            sh.headphone_profile_id = headphone_profile_id.clone();
            sh.eq_chain = BiquadEqChain::new(
                sh.sample_rate_out,
                sh.channels_out as usize,
                enabled && !sh.bit_perfect,
                &bands_db,
                if sh.bit_perfect {
                    "off"
                } else {
                    &headphone_profile_id
                },
            );
        }
        let mut snap = self.snapshot.lock();
        snap.eq_enabled = enabled;
        snap.eq_preset = preset;
        snap.eq_bands_db = bands_db;
        snap.headphone_profile_id = headphone_profile_id.clone();
        snap.bit_perfect_status = if enabled {
            BitPerfectReason::PeqActive
        } else if headphone_profile_id != "off" {
            BitPerfectReason::DspActive
        } else if snap.bit_perfect_requested {
            BitPerfectReason::BitPerfectActive
        } else {
            BitPerfectReason::SharedMode
        };
        self.meta_version.fetch_add(1, Ordering::Release);
    }

    pub fn set_bit_perfect(&self, enabled: bool) {
        {
            let mut sh = self.shared.lock();
            sh.bit_perfect = enabled;
            sh.eq_chain = BiquadEqChain::new(
                sh.sample_rate_out,
                sh.channels_out as usize,
                sh.eq_enabled && !enabled,
                &sh.eq_bands_db,
                if enabled { "off" } else { &sh.headphone_profile_id },
            );
        }
        let mut snap = self.snapshot.lock();
        snap.bit_perfect_requested = enabled;
        snap.bit_perfect_status = if !enabled {
            BitPerfectReason::SharedMode
        } else if snap.eq_enabled {
            BitPerfectReason::PeqActive
        } else {
            BitPerfectReason::BitPerfectActive
        };
        self.meta_version.fetch_add(1, Ordering::Release);
    }

    pub fn cycle_repeat(&self) -> RepeatMode {
        let mut snap = self.snapshot.lock();
        snap.repeat_mode = snap.repeat_mode.cycle();
        self.meta_version.fetch_add(1, Ordering::Release);
        snap.repeat_mode
    }

    pub fn set_repeat_mode(&self, mode: RepeatMode) {
        let mut snap = self.snapshot.lock();
        snap.repeat_mode = mode;
        self.meta_version.fetch_add(1, Ordering::Release);
    }

    pub fn toggle_shuffle(&self) -> bool {
        let mut snap = self.snapshot.lock();
        snap.shuffle_enabled = !snap.shuffle_enabled;
        self.meta_version.fetch_add(1, Ordering::Release);
        snap.shuffle_enabled
    }

    pub fn set_shuffle(&self, enabled: bool) {
        let mut snap = self.snapshot.lock();
        snap.shuffle_enabled = enabled;
        self.meta_version.fetch_add(1, Ordering::Release);
    }

    pub fn ensure_output_stream(&self, preferred_device_name: Option<&str>) {
        let host = cpal::default_host();
        let device = preferred_device_name
            .and_then(|target| {
                host.output_devices()
                    .ok()?
                    .find(|d| d.name().ok().as_deref() == Some(target))
            })
            .or_else(|| host.default_output_device());

        let Some(device) = device else {
            return;
        };
        let resolved_dev_name = device.name().unwrap_or_else(|_| "System Default".to_string());
        self.snapshot.lock().output_device_name = resolved_dev_name;
        let Ok(default_cfg) = device.default_output_config() else {
            return;
        };
        let out_rate = default_cfg.sample_rate().0;
        let out_channels = default_cfg.channels();
        {
            let mut sh = self.shared.lock();
            sh.sample_rate_out = out_rate;
            sh.channels_out = out_channels;
            sh.eq_chain = BiquadEqChain::new(
                out_rate,
                out_channels as usize,
                sh.eq_enabled && !sh.bit_perfect,
                &sh.eq_bands_db,
                if sh.bit_perfect {
                    "off"
                } else {
                    &sh.headphone_profile_id
                },
            );
        }

        let shared = Arc::clone(&self.shared);
        let pos_atomic = Arc::clone(&self.position_ms_atomic);
        let dur_atomic = Arc::clone(&self.duration_ms_atomic);
        let vu_atomic = Arc::clone(&self.vu_bits_atomic);
        let playing_flag = Arc::clone(&self.playing_flag);
        let track_finished_flag = Arc::clone(&self.track_finished_flag);
        // Reusable scratch buffer so steady-state callbacks perform zero heap allocations.
        let mut scratch_src: Vec<f32> = Vec::with_capacity(16_384);

        let stream = device.build_output_stream(
            &default_cfg.into(),
            move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
                let Some(mut sh) = shared.try_lock() else {
                    data.fill(0.0);
                    return;
                };
                if !sh.is_playing {
                    data.fill(0.0);
                    sh.vu_level *= 0.82;
                    vu_atomic.store(sh.vu_level.to_bits(), Ordering::Relaxed);
                    return;
                }
                let Some(pcm) = sh.audio.as_ref().map(Arc::clone) else {
                    data.fill(0.0);
                    sh.vu_level = 0.0;
                    vu_atomic.store(0, Ordering::Relaxed);
                    return;
                };

                let dst_ch = sh.channels_out.max(1) as usize;
                let dst_rate = sh.sample_rate_out.max(1) as f64;
                let out_frames = data.len() / dst_ch;
                let speed = sh.speed.max(0.25) as f64;
                let mut cursor = sh.cursor_frame;

                // Copy only the required source window and release `pcm.inner` immediately.
                let (src_rate, src_ch, base_frame, total_src_frames, win_start, win_frames, finished, dur_ms) = {
                    let Some(d) = pcm.inner.try_lock() else {
                        data.fill(0.0);
                        return;
                    };
                    let sr = d.sample_rate.max(1);
                    let ch = d.channels.max(1) as usize;
                    let base_f = d.base_frame;
                    let buf_frames = d.samples.len() / ch;
                    let total = base_f + buf_frames;
                    if cursor < base_f {
                        let seek_pending = pcm.seek_request_ms.load(Ordering::Acquire) >= 0;
                        if seek_pending || buf_frames == 0 {
                            data.fill(0.0);
                            return;
                        }
                        cursor = base_f;
                        sh.cursor_frame = cursor;
                    }
                    let ratio = (sr as f64 * speed) / dst_rate;
                    let win_start = cursor.saturating_sub(1).max(base_f);
                    let needed_end = cursor + ((out_frames as f64 * ratio).ceil() as usize) + 3;
                    let win_end = needed_end.min(total);
                    scratch_src.clear();
                    if win_start < win_end {
                        let elem_start = (win_start - base_f) * ch;
                        let elem_end = (win_end - base_f) * ch;
                        copy_deque_range(&d.samples, elem_start, elem_end, &mut scratch_src);
                    }
                    (sr, ch, base_f, total, win_start, win_end.saturating_sub(win_start), d.finished, d.duration_ms)
                };

                if dur_ms > 0 {
                    dur_atomic.store(dur_ms, Ordering::Relaxed);
                }

                if total_src_frames == base_frame || cursor >= total_src_frames {
                    data.fill(0.0);
                    if finished && total_src_frames > 0 && pcm.seek_request_ms.load(Ordering::Acquire) < 0 {
                        sh.is_playing = false;
                        playing_flag.store(false, Ordering::Relaxed);
                        track_finished_flag.store(true, Ordering::Release);
                    }
                    return;
                }

                let rate_ratio = (src_rate as f64 * speed) / dst_rate;
                let mut pos_f = cursor as f64;
                let mut reached_end = false;

                if (rate_ratio - 1.0).abs() < 1e-4 && src_ch == dst_ch {
                    let avail = win_frames.saturating_sub(cursor - win_start);
                    let copy_frames = out_frames.min(avail);
                    let src_base = (cursor - win_start) * src_ch;
                    data[..copy_frames * dst_ch]
                        .copy_from_slice(&scratch_src[src_base..src_base + copy_frames * dst_ch]);
                    if copy_frames < out_frames {
                        data[copy_frames * dst_ch..].fill(0.0);
                        reached_end = true;
                        if finished {
                            sh.is_playing = false;
                            playing_flag.store(false, Ordering::Relaxed);
                            track_finished_flag.store(true, Ordering::Release);
                        }
                    }
                    pos_f += copy_frames as f64;
                } else {
                    for f in 0..out_frames {
                        let abs_idx = pos_f.floor() as usize;
                        if abs_idx >= total_src_frames || abs_idx < win_start {
                            data[f * dst_ch..].fill(0.0);
                            if finished && abs_idx >= total_src_frames {
                                sh.is_playing = false;
                                playing_flag.store(false, Ordering::Relaxed);
                                track_finished_flag.store(true, Ordering::Release);
                            }
                            reached_end = true;
                            break;
                        }
                        let local1 = abs_idx - win_start;
                        if local1 >= win_frames {
                            data[f * dst_ch..].fill(0.0);
                            reached_end = true;
                            break;
                        }
                        let t = (pos_f - abs_idx as f64) as f32;
                        let local0 = local1.saturating_sub(1);
                        let local2 = (local1 + 1).min(win_frames - 1);
                        let local3 = (local1 + 2).min(win_frames - 1);
                        for c in 0..dst_ch {
                            let sc = c.min(src_ch - 1);
                            let y0 = scratch_src[local0 * src_ch + sc];
                            let y1 = scratch_src[local1 * src_ch + sc];
                            let y2 = scratch_src[local2 * src_ch + sc];
                            let y3 = scratch_src[local3 * src_ch + sc];
                            data[f * dst_ch + c] = catmull_rom(y0, y1, y2, y3, t);
                        }
                        pos_f += rate_ratio;
                    }
                }

                sh.cursor_frame = if reached_end && !finished {
                    total_src_frames
                } else {
                    (pos_f.floor() as usize).min(total_src_frames)
                };
                pcm.playback_frame_hint.store(sh.cursor_frame, Ordering::Relaxed);
                if total_src_frames.saturating_sub(sh.cursor_frame) < (src_rate as usize * 8) {
                    pcm.wake_decoder();
                }
                let pos_ms = ((sh.cursor_frame as u64) * 1000) / (src_rate as u64);
                pos_atomic.store(pos_ms, Ordering::Relaxed);

                if !sh.bit_perfect {
                    sh.eq_chain.process_interleaved(data);
                    let vol = sh.volume;
                    for s in data.iter_mut() {
                        *s *= vol;
                    }
                }

                let peak = data.iter().fold(0.0_f32, |acc, &x| acc.max(x.abs()));
                sh.vu_level = sh.vu_level * 0.7 + peak.clamp(0.0, 1.0) * 0.3;
                vu_atomic.store(sh.vu_level.to_bits(), Ordering::Relaxed);
            },
            |_err| {},
            Some(Duration::from_millis(200)),
        );

        if let Ok(stream) = stream {
            let _ = stream.play();
            *self._stream_holder.lock() = Some(SendStream(stream));
        }
    }
}

#[inline]
fn copy_deque_range(dq: &VecDeque<f32>, start: usize, end: usize, dst: &mut Vec<f32>) {
    let (s1, s2) = dq.as_slices();
    let len1 = s1.len();
    if start < len1 {
        let e1 = end.min(len1);
        dst.extend_from_slice(&s1[start..e1]);
    }
    if end > len1 {
        let s2_start = start.saturating_sub(len1);
        let s2_end = (end - len1).min(s2.len());
        if s2_start < s2_end {
            dst.extend_from_slice(&s2[s2_start..s2_end]);
        }
    }
}

#[inline]
fn catmull_rom(y0: f32, y1: f32, y2: f32, y3: f32, t: f32) -> f32 {
    let t2 = t * t;
    let t3 = t2 * t;
    0.5 * ((2.0 * y1)
        + (-y0 + y2) * t
        + (2.0 * y0 - 5.0 * y1 + 4.0 * y2 - y3) * t2
        + (-y0 + 3.0 * y1 - 3.0 * y2 + y3) * t3)
}
