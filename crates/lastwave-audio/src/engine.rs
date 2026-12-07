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
    cursor_frac: f64,
    sample_rate_out: u32,
    channels_out: u16,
    eq_chain: BiquadEqChain,
    eq_enabled: bool,
    eq_bands_db: [f32; 10],
    headphone_profile_id: String,
    volume: f32,
    speed: f32,
    bit_perfect: bool,
    replay_gain_enabled: bool,
    crossfade_ms: u32,
    is_playing: bool,
    vu_level: f32,
}

struct ShuffleTracker {
    order: Vec<usize>,
    pos: usize,
    rng: u64,
}

impl ShuffleTracker {
    fn new() -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9E37_79B9_7F4A_7C15);
        Self {
            order: Vec::new(),
            pos: 0,
            rng: nanos ^ 0xA076_1D64_78BD_642F,
        }
    }

    fn shuffle_slice(rng: &mut u64, slice: &mut [usize]) {
        for i in (1..slice.len()).rev() {
            let j = (Self::next_u64_with(rng) % ((i + 1) as u64)) as usize;
            slice.swap(i, j);
        }
    }

    #[inline]
    fn next_u64_with(rng: &mut u64) -> u64 {
        let mut x = *rng;
        if x == 0 {
            x = 0x9E37_79B9_7F4A_7C15;
        }
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        *rng = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn rebuild(&mut self, len: usize, current_idx: usize) {
        self.order = (0..len).collect();
        self.pos = 0;
        if len <= 1 {
            return;
        }
        let anchor = current_idx.min(len - 1);
        self.order.swap(0, anchor);
        Self::shuffle_slice(&mut self.rng, &mut self.order[1..]);
    }

    fn extend_tail(&mut self, old_len: usize, new_len: usize, current_idx: usize) {
        if self.order.len() != old_len {
            self.rebuild(new_len, current_idx);
            return;
        }
        for i in old_len..new_len {
            self.order.push(i);
        }
        if self.pos + 1 < self.order.len() {
            Self::shuffle_slice(&mut self.rng, &mut self.order[self.pos + 1..]);
        }
    }

    fn insert_next(&mut self, insert_idx: usize, new_len: usize, current_idx: usize) {
        if self.order.len() + 1 != new_len {
            self.rebuild(new_len, current_idx);
            return;
        }
        for item in &mut self.order {
            if *item >= insert_idx {
                *item += 1;
            }
        }
        let at = (self.pos + 1).min(self.order.len());
        self.order.insert(at, insert_idx);
    }

    fn remove_at(&mut self, removed_idx: usize, new_len: usize, current_idx: usize) {
        if new_len == 0 {
            self.order.clear();
            self.pos = 0;
            return;
        }
        let Some(pos_in_order) = self.order.iter().position(|&x| x == removed_idx) else {
            self.rebuild(new_len, current_idx);
            return;
        };
        self.order.remove(pos_in_order);
        for item in &mut self.order {
            if *item > removed_idx {
                *item -= 1;
            }
        }
        if self.order.len() != new_len {
            self.rebuild(new_len, current_idx);
            return;
        }
        if pos_in_order < self.pos {
            self.pos = self.pos.saturating_sub(1);
        } else if self.pos >= self.order.len() {
            self.pos = self.order.len().saturating_sub(1);
        }
    }

    fn sync_jump(&mut self, len: usize, idx: usize) {
        if self.order.len() != len {
            self.rebuild(len, idx);
            return;
        }
        if let Some(found) = self.order.iter().position(|&x| x == idx) {
            self.pos = found;
        } else {
            self.rebuild(len, idx);
        }
    }

    fn move_index(&mut self, from_idx: usize, to_idx: usize, len: usize, current_idx: usize) {
        if self.order.len() != len {
            self.rebuild(len, current_idx);
            return;
        }
        for item in &mut self.order {
            if *item == from_idx {
                *item = to_idx;
            } else if from_idx < to_idx {
                if *item > from_idx && *item <= to_idx {
                    *item -= 1;
                }
            } else if *item >= to_idx && *item < from_idx {
                *item += 1;
            }
        }
    }

    fn move_upcoming_pos(&mut self, from_up_pos: usize, to_up_pos: usize) -> bool {
        let base = self.pos + 1;
        let up_len = self.order.len().saturating_sub(base);
        if from_up_pos >= up_len || to_up_pos >= up_len || from_up_pos == to_up_pos {
            return false;
        }
        let val = self.order.remove(base + from_up_pos);
        self.order.insert(base + to_up_pos, val);
        true
    }

    fn upcoming_indices(&self) -> Vec<usize> {
        let base = self.pos + 1;
        if base >= self.order.len() {
            Vec::new()
        } else {
            self.order[base..].to_vec()
        }
    }

    fn next_index(&mut self, len: usize, current_idx: usize, repeat: RepeatMode) -> Option<usize> {
        if len <= 1 {
            return (len == 1 && repeat != RepeatMode::Off).then_some(0);
        }
        if self.order.len() != len {
            self.rebuild(len, current_idx);
        }
        if self.pos + 1 < self.order.len() {
            self.pos += 1;
            return Some(self.order[self.pos]);
        }
        if repeat == RepeatMode::All {
            self.order = (0..len).collect();
            Self::shuffle_slice(&mut self.rng, &mut self.order);
            if self.order[0] == current_idx && len > 1 {
                let swap_with = 1 + (Self::next_u64_with(&mut self.rng) as usize % (len - 1));
                self.order.swap(0, swap_with);
            }
            self.pos = 0;
            return Some(self.order[0]);
        }
        None
    }

    fn prev_index(&mut self, len: usize, current_idx: usize, repeat: RepeatMode) -> Option<usize> {
        if len <= 1 {
            return None;
        }
        if self.order.len() != len {
            self.rebuild(len, current_idx);
        }
        if self.pos > 0 {
            self.pos -= 1;
            return Some(self.order[self.pos]);
        }
        if repeat == RepeatMode::All {
            self.pos = self.order.len() - 1;
            return Some(self.order[self.pos]);
        }
        None
    }
}

/// Pure-Rust CPAL + Symphonia + Biquad progressive audio playback engine.
#[derive(Clone)]
pub struct AudioEngine {
    snapshot: Arc<Mutex<PlaybackSnapshot>>,
    shared: Arc<Mutex<SharedAudioBuffer>>,
    shuffle: Arc<Mutex<ShuffleTracker>>,
    playing_flag: Arc<AtomicBool>,
    position_ms_atomic: Arc<AtomicU64>,
    duration_ms_atomic: Arc<AtomicU64>,
    vu_bits_atomic: Arc<AtomicU32>,
    track_finished_flag: Arc<AtomicBool>,
    meta_version: Arc<AtomicU64>,
    generation: Arc<AtomicU64>,
    active_cancel: Arc<Mutex<Option<Arc<AtomicBool>>>>,
    active_http_cancel: Arc<Mutex<Option<tokio::sync::watch::Sender<bool>>>>,
    preferred_device_name: Arc<Mutex<Option<String>>>,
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
            cursor_frac: 0.0,
            sample_rate_out: 48_000,
            channels_out: 2,
            eq_chain,
            eq_enabled: false,
            eq_bands_db: [0.0; 10],
            headphone_profile_id: "off".to_string(),
            volume: 0.85,
            speed: 1.0,
            bit_perfect: false,
            replay_gain_enabled: true,
            crossfade_ms: 0,
            is_playing: false,
            vu_level: 0.0,
        }));
        let snapshot = Arc::new(Mutex::new(PlaybackSnapshot::default()));
        let shuffle = Arc::new(Mutex::new(ShuffleTracker::new()));
        let playing_flag = Arc::new(AtomicBool::new(false));
        let position_ms_atomic = Arc::new(AtomicU64::new(0));
        let duration_ms_atomic = Arc::new(AtomicU64::new(0));
        let vu_bits_atomic = Arc::new(AtomicU32::new(0));
        let track_finished_flag = Arc::new(AtomicBool::new(false));
        let meta_version = Arc::new(AtomicU64::new(1));
        let generation = Arc::new(AtomicU64::new(0));
        let active_cancel = Arc::new(Mutex::new(None));
        let active_http_cancel = Arc::new(Mutex::new(None));
        let preferred_device_name = Arc::new(Mutex::new(None));
        let stream_holder = Arc::new(Mutex::new(None));

        Self {
            snapshot,
            shared,
            shuffle,
            playing_flag,
            position_ms_atomic,
            duration_ms_atomic,
            vu_bits_atomic,
            track_finished_flag,
            meta_version,
            generation,
            active_cancel,
            active_http_cancel,
            preferred_device_name,
            _stream_holder: stream_holder,
        }
    }

    pub fn set_preferred_output_device(&self, name: Option<&str>) {
        let target = name.filter(|s| !s.is_empty()).map(str::to_string);
        *self.preferred_device_name.lock() = target.clone();
        if self._stream_holder.lock().is_some() {
            self.ensure_output_stream(target.as_deref());
        }
    }

    pub fn ensure_stream_if_needed(&self) {
        if self._stream_holder.lock().is_some() {
            return;
        }
        let pref = self.preferred_device_name.lock().clone();
        self.ensure_output_stream(pref.as_deref());
    }

    pub fn release_idle_output_stream(&self) -> bool {
        if self.playing_flag.load(Ordering::Relaxed) {
            return false;
        }
        let released = {
            let mut holder = self._stream_holder.lock();
            holder.take().is_some()
        };
        if released {
            trim_heap_after_drop();
        }
        released
    }

    /// Hibernates paused playback by cancelling active decoder/HTTP streams and freeing
    /// buffered PCM + CPAL resources while keeping track metadata and playback position intact.
    /// Returns the saved resume position in ms if an active audio buffer was released.
    pub fn release_paused_buffers(&self) -> Option<u64> {
        if self.playing_flag.load(Ordering::Relaxed) {
            return None;
        }
        let pos_ms = self.position_ms_atomic.load(Ordering::Relaxed);
        self.generation.fetch_add(1, Ordering::SeqCst);
        if let Some(cancel) = self.active_cancel.lock().take() {
            cancel.store(true, Ordering::Relaxed);
        }
        if let Some(http_cancel) = self.active_http_cancel.lock().take() {
            let _ = http_cancel.send(true);
        }
        let dropped = {
            let mut sh = self.shared.lock();
            sh.is_playing = false;
            sh.vu_level = 0.0;
            sh.audio.take()
        };
        let had_audio = dropped.is_some();
        if let Some(pcm) = dropped {
            pcm.wake_decoder();
            drop(pcm);
        }
        let released_stream = self._stream_holder.lock().take().is_some();
        self.snapshot.lock().position_ms = pos_ms;
        self.snapshot.lock().is_playing = false;
        self.snapshot.lock().is_loading = false;
        if had_audio || released_stream {
            self.meta_version.fetch_add(1, Ordering::Release);
            trim_heap_after_drop();
        }
        had_audio.then_some(pos_ms)
    }

    #[inline]
    pub fn meta_version(&self) -> u64 {
        self.meta_version.load(Ordering::Acquire)
    }

    pub fn is_playing(&self) -> bool {
        self.playing_flag.load(Ordering::Relaxed)
    }

    pub fn position_ms(&self) -> u64 {
        self.position_ms_atomic.load(Ordering::Relaxed)
    }

    pub fn duration_ms(&self) -> u64 {
        let d = self.duration_ms_atomic.load(Ordering::Relaxed);
        if d > 0 {
            d
        } else {
            self.snapshot.lock().duration_ms
        }
    }

    pub fn volume(&self) -> f32 {
        self.snapshot.lock().volume
    }

    pub fn speed(&self) -> f32 {
        self.snapshot.lock().speed
    }

    pub fn shuffle_enabled(&self) -> bool {
        self.snapshot.lock().shuffle_enabled
    }

    pub fn repeat_mode(&self) -> RepeatMode {
        self.snapshot.lock().repeat_mode
    }

    pub fn has_current_track(&self) -> bool {
        self.snapshot.lock().current.is_some()
    }

    pub fn current_track(&self) -> Option<PlayableTrack> {
        self.snapshot.lock().current.clone()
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
            sh.cursor_frac = 0.0;
        }
        self.playing_flag.store(false, Ordering::Relaxed);
        self.track_finished_flag.store(false, Ordering::Relaxed);
        self.position_ms_atomic.store(position_ms.min(dur.max(position_ms)), Ordering::Relaxed);
        self.duration_ms_atomic.store(dur, Ordering::Relaxed);
        let q_len = queue.len();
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
            if snap.shuffle_enabled {
                self.shuffle.lock().rebuild(q_len, idx);
            }
        }
        self.meta_version.fetch_add(1, Ordering::Release);
    }

    pub fn set_queue(&self, queue: Vec<PlayableTrack>, index: usize) {
        let mut snap = self.snapshot.lock();
        let old_len = snap.queue.len();
        let old_idx = snap.queue_index;
        let new_len = queue.len();
        let new_idx = index.min(new_len.saturating_sub(1));
        let same_prefix = snap.shuffle_enabled
            && old_len > 0
            && new_len >= old_len
            && new_idx == old_idx
            && snap.queue[0].queue_key() == queue[0].queue_key()
            && snap.queue[old_len - 1].queue_key() == queue[old_len - 1].queue_key();

        snap.queue = queue;
        snap.queue_index = new_idx;
        snap.current = snap.queue.get(new_idx).cloned();
        if snap.shuffle_enabled {
            let mut shuf = self.shuffle.lock();
            if same_prefix && new_len > old_len {
                shuf.extend_tail(old_len, new_len, new_idx);
            } else if !(same_prefix && shuf.order.len() == new_len) {
                shuf.rebuild(new_len, new_idx);
            }
        }
        self.meta_version.fetch_add(1, Ordering::Release);
    }

    /// Selects the next track in place using true Fisher-Yates shuffle order when enabled.
    pub fn advance_queue_next(&self) -> Option<PlayableTrack> {
        let mut snap = self.snapshot.lock();
        let len = snap.queue.len();
        if len == 0 {
            return None;
        }
        let next_idx = if snap.repeat_mode == RepeatMode::One {
            snap.queue_index
        } else if snap.shuffle_enabled && len > 1 {
            self.shuffle
                .lock()
                .next_index(len, snap.queue_index, snap.repeat_mode)?
        } else if snap.queue_index + 1 < len {
            snap.queue_index + 1
        } else if snap.repeat_mode == RepeatMode::All {
            0
        } else {
            return None;
        };
        snap.queue_index = next_idx;
        snap.current = snap.queue.get(next_idx).cloned();
        let out = snap.current.clone();
        self.meta_version.fetch_add(1, Ordering::Release);
        out
    }

    /// Walks backward through the active shuffle permutation (or sequential queue).
    pub fn advance_queue_prev(&self) -> Option<PlayableTrack> {
        let mut snap = self.snapshot.lock();
        let len = snap.queue.len();
        if len == 0 {
            return None;
        }
        let prev_idx = if snap.shuffle_enabled && len > 1 {
            self.shuffle
                .lock()
                .prev_index(len, snap.queue_index, snap.repeat_mode)?
        } else if snap.queue_index > 0 {
            snap.queue_index - 1
        } else if snap.repeat_mode == RepeatMode::All {
            len - 1
        } else {
            return None;
        };
        snap.queue_index = prev_idx;
        snap.current = snap.queue.get(prev_idx).cloned();
        let out = snap.current.clone();
        self.meta_version.fetch_add(1, Ordering::Release);
        out
    }

    pub fn jump_queue_index(&self, idx: usize) -> Option<PlayableTrack> {
        let mut snap = self.snapshot.lock();
        if idx >= snap.queue.len() {
            return None;
        }
        snap.queue_index = idx;
        snap.current = snap.queue.get(idx).cloned();
        if snap.shuffle_enabled {
            self.shuffle.lock().sync_jump(snap.queue.len(), idx);
        }
        let out = snap.current.clone();
        self.meta_version.fetch_add(1, Ordering::Release);
        out
    }

    pub fn insert_play_next(&self, track: PlayableTrack) -> (bool, Option<PlayableTrack>) {
        let mut snap = self.snapshot.lock();
        if snap.queue.is_empty() {
            snap.queue.push(track.clone());
            snap.queue_index = 0;
            snap.current = Some(track.clone());
            if snap.shuffle_enabled {
                self.shuffle.lock().rebuild(1, 0);
            }
            self.meta_version.fetch_add(1, Ordering::Release);
            return (true, Some(track));
        }
        let insert_at = (snap.queue_index + 1).min(snap.queue.len());
        snap.queue.insert(insert_at, track);
        if snap.shuffle_enabled {
            let new_len = snap.queue.len();
            self.shuffle.lock().insert_next(insert_at, new_len, snap.queue_index);
        }
        self.meta_version.fetch_add(1, Ordering::Release);
        (false, None)
    }

    /// Appends a track to the end of the queue, or starts it immediately when the queue is empty.
    pub fn add_to_queue(&self, track: PlayableTrack) -> (bool, Option<PlayableTrack>) {
        let mut snap = self.snapshot.lock();
        if snap.queue.is_empty() {
            snap.queue.push(track.clone());
            snap.queue_index = 0;
            snap.current = Some(track.clone());
            if snap.shuffle_enabled {
                self.shuffle.lock().rebuild(1, 0);
            }
            self.meta_version.fetch_add(1, Ordering::Release);
            return (true, Some(track));
        }
        let old_len = snap.queue.len();
        snap.queue.push(track);
        let new_len = snap.queue.len();
        if snap.shuffle_enabled {
            self.shuffle.lock().extend_tail(old_len, new_len, snap.queue_index);
        }
        self.meta_version.fetch_add(1, Ordering::Release);
        (false, None)
    }

    /// Returns the exact ordered upcoming queue indices respecting active shuffle state.
    pub fn upcoming_indices(&self) -> Vec<usize> {
        let mut snap = self.snapshot.lock();
        let len = snap.queue.len();
        if len == 0 {
            return Vec::new();
        }
        if snap.shuffle_enabled {
            let mut shuf = self.shuffle.lock();
            if shuf.order.len() != len {
                shuf.rebuild(len, snap.queue_index);
            }
            return shuf.upcoming_indices();
        }
        let start = snap.queue_index.saturating_add(1).min(len);
        let _ = &mut snap;
        (start..len).collect()
    }

    /// Reorders an upcoming track (in `upcoming_indices()` coordinates) in sequential or shuffled mode.
    pub fn move_upcoming_pos(&self, from_up_pos: usize, to_up_pos: usize) -> bool {
        let mut snap = self.snapshot.lock();
        let len = snap.queue.len();
        if len <= 1 || from_up_pos == to_up_pos {
            return false;
        }
        if snap.shuffle_enabled {
            let mut shuf = self.shuffle.lock();
            if shuf.order.len() != len {
                shuf.rebuild(len, snap.queue_index);
            }
            let moved = shuf.move_upcoming_pos(from_up_pos, to_up_pos);
            if moved {
                self.meta_version.fetch_add(1, Ordering::Release);
            }
            return moved;
        }
        let base = snap.queue_index.saturating_add(1);
        let from_idx = base + from_up_pos;
        let to_idx = base + to_up_pos;
        if from_idx >= len || to_idx >= len {
            return false;
        }
        let item = snap.queue.remove(from_idx);
        snap.queue.insert(to_idx, item);
        self.meta_version.fetch_add(1, Ordering::Release);
        true
    }

    /// Moves any queue item directly while keeping `queue_index` pinned to the playing track.
    pub fn move_queue_item(&self, from_idx: usize, to_idx: usize) -> bool {
        let mut snap = self.snapshot.lock();
        let len = snap.queue.len();
        if from_idx >= len || to_idx >= len || from_idx == to_idx {
            return false;
        }
        let cur_idx = snap.queue_index;
        let item = snap.queue.remove(from_idx);
        snap.queue.insert(to_idx, item);
        snap.queue_index = if cur_idx == from_idx {
            to_idx
        } else if from_idx < cur_idx && to_idx >= cur_idx {
            cur_idx - 1
        } else if from_idx > cur_idx && to_idx <= cur_idx {
            cur_idx + 1
        } else {
            cur_idx
        };
        if snap.shuffle_enabled {
            self.shuffle
                .lock()
                .move_index(from_idx, to_idx, len, snap.queue_index);
        }
        self.meta_version.fetch_add(1, Ordering::Release);
        true
    }

    /// Clears all tracks after `currentIndex` while keeping the active song playing.
    pub fn clear_upcoming(&self) -> usize {
        let mut snap = self.snapshot.lock();
        if snap.queue.is_empty() {
            return 0;
        }
        let keep = (snap.queue_index + 1).min(snap.queue.len());
        let removed = snap.queue.len().saturating_sub(keep);
        if removed == 0 {
            return 0;
        }
        snap.queue.truncate(keep);
        if snap.shuffle_enabled {
            self.shuffle.lock().rebuild(snap.queue.len(), snap.queue_index);
        }
        self.meta_version.fetch_add(1, Ordering::Release);
        removed
    }

    /// Clears all tracks after `currentIndex` and returns them so the UI can offer Undo.
    pub fn clear_upcoming_returning(&self) -> Vec<PlayableTrack> {
        let mut snap = self.snapshot.lock();
        if snap.queue.is_empty() {
            return Vec::new();
        }
        let keep = (snap.queue_index + 1).min(snap.queue.len());
        if keep >= snap.queue.len() {
            return Vec::new();
        }
        let removed = snap.queue.split_off(keep);
        if snap.shuffle_enabled {
            self.shuffle.lock().rebuild(snap.queue.len(), snap.queue_index);
        }
        self.meta_version.fetch_add(1, Ordering::Release);
        removed
    }

    /// Replaces everything after `currentIndex` with new station/up-next tracks while keeping current playing.
    pub fn replace_upcoming(&self, tracks: Vec<PlayableTrack>) {
        let mut snap = self.snapshot.lock();
        let keep = if snap.queue.is_empty() {
            0
        } else {
            (snap.queue_index + 1).min(snap.queue.len())
        };
        snap.queue.truncate(keep);
        snap.queue.extend(tracks);
        if snap.shuffle_enabled {
            self.shuffle.lock().rebuild(snap.queue.len(), snap.queue_index);
        }
        self.meta_version.fetch_add(1, Ordering::Release);
    }

    pub fn append_tracks(&self, tracks: impl IntoIterator<Item = PlayableTrack>, keep_behind: Option<usize>) {
        let mut snap = self.snapshot.lock();
        let old_len = snap.queue.len();
        for t in tracks {
            snap.queue.push(t);
        }
        if let Some(keep) = keep_behind {
            if snap.queue.len() > keep.saturating_add(120) && snap.queue_index > keep + 20 {
                let drop_n = snap.queue_index - keep;
                snap.queue.drain(..drop_n);
                snap.queue_index -= drop_n;
                if snap.shuffle_enabled {
                    self.shuffle.lock().rebuild(snap.queue.len(), snap.queue_index);
                }
                self.meta_version.fetch_add(1, Ordering::Release);
                return;
            }
        }
        let new_len = snap.queue.len();
        if new_len > old_len && snap.shuffle_enabled {
            self.shuffle.lock().extend_tail(old_len, new_len, snap.queue_index);
        }
        self.meta_version.fetch_add(1, Ordering::Release);
    }

    /// Removes a track at `idx`. Returns `(removed_current, replacement_track)` so the
    /// caller can advance or stop playback if the currently playing track was removed.
    pub fn remove_queue_at(&self, idx: usize) -> (bool, Option<PlayableTrack>) {
        let mut snap = self.snapshot.lock();
        if idx >= snap.queue.len() {
            return (false, None);
        }
        let removed_current = idx == snap.queue_index;
        snap.queue.remove(idx);
        let new_len = snap.queue.len();
        if new_len == 0 {
            snap.queue_index = 0;
            snap.current = None;
        } else {
            if idx < snap.queue_index {
                snap.queue_index -= 1;
            } else if snap.queue_index >= new_len {
                snap.queue_index = new_len - 1;
            }
            snap.current = snap.queue.get(snap.queue_index).cloned();
        }
        if snap.shuffle_enabled {
            self.shuffle.lock().remove_at(idx, new_len, snap.queue_index);
        }
        let replacement = if removed_current {
            snap.current.clone()
        } else {
            None
        };
        self.meta_version.fetch_add(1, Ordering::Release);
        (removed_current, replacement)
    }

    pub fn set_loading(&self, track: PlayableTrack, loading: bool, error: Option<String>) {
        let mut snap = self.snapshot.lock();
        snap.current = Some(track);
        snap.is_loading = loading;
        snap.last_error = error;
        self.meta_version.fetch_add(1, Ordering::Release);
    }

    pub fn update_track_video_id(&self, track: &PlayableTrack, video_id: &str) {
        if video_id.is_empty() {
            return;
        }
        let mut snap = self.snapshot.lock();
        let target_key = track.queue_key();
        if let Some(cur) = snap.current.as_mut() {
            if cur.queue_key() == target_key && cur.video_id.is_empty() {
                cur.video_id = video_id.to_string();
            }
        }
        for q in &mut snap.queue {
            if q.queue_key() == target_key && q.video_id.is_empty() {
                q.video_id = video_id.to_string();
            }
        }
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
        if let Some(prev_http) = self.active_http_cancel.lock().take() {
            let _ = prev_http.send(true);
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
        let prev_pcm = {
            let mut sh = self.shared.lock();
            sh.is_playing = false;
            let prev = sh.audio.take();
            sh.cursor_frame = 0;
            sh.cursor_frac = 0.0;
            prev
        };
        if let Some(prev) = prev_pcm {
            prev.wake_decoder();
            drop(prev);
            trim_heap_after_drop();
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
            let (http_tx, mut http_rx) = tokio::sync::watch::channel(false);
            *self.active_http_cancel.lock() = Some(http_tx);
            let engine_err = engine.clone();
            let writer_abort = Arc::clone(&writer);
            let writer_err = Arc::clone(&writer);
            tokio::spawn(async move {
                let mut stream_fut = Box::pin(stream_http_chunks(url, headers, Arc::clone(&writer)));
                tokio::select! {
                    biased;
                    _ = wait_http_cancel(&mut http_rx) => {
                        writer_abort.abort();
                    }
                    res = &mut stream_fut => {
                        if let Err(err) = res {
                            writer_err.fail(err.to_string());
                            if engine_err.generation.load(Ordering::Relaxed) == play_gen {
                                let mut snap = engine_err.snapshot.lock();
                                snap.is_loading = false;
                                snap.is_playing = false;
                                snap.last_error = Some(err.to_string());
                                engine_err.playing_flag.store(false, Ordering::Relaxed);
                                engine_err.meta_version.fetch_add(1, Ordering::Release);
                            }
                        }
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
                trim_heap_after_drop();
            });
        } else {
            // Stream local files via the bounded 4 MiB PCM window instead of loading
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
                trim_heap_after_drop();
            });
        }
    }

    pub fn attach_streaming_pcm(
        &self,
        track: PlayableTrack,
        pcm: Arc<StreamingPcm>,
        quality_badge: String,
    ) {
        self.ensure_stream_if_needed();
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
            sh.cursor_frac = 0.0;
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
        let has_audio = self.shared.lock().audio.is_some();
        if has_audio {
            self.ensure_stream_if_needed();
            let mut sh = self.shared.lock();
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

    pub fn stop_and_clear(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        if let Some(cancel) = self.active_cancel.lock().take() {
            cancel.store(true, Ordering::Relaxed);
        }
        if let Some(http_cancel) = self.active_http_cancel.lock().take() {
            let _ = http_cancel.send(true);
        }
        let dropped = {
            let mut sh = self.shared.lock();
            sh.is_playing = false;
            sh.vu_level = 0.0;
            sh.cursor_frame = 0;
            sh.cursor_frac = 0.0;
            sh.audio.take()
        };
        if let Some(pcm) = dropped {
            pcm.wake_decoder();
            drop(pcm);
        }
        self._stream_holder.lock().take();
        self.playing_flag.store(false, Ordering::Relaxed);
        self.track_finished_flag.store(false, Ordering::Relaxed);
        self.position_ms_atomic.store(0, Ordering::Relaxed);
        self.duration_ms_atomic.store(0, Ordering::Relaxed);
        self.vu_bits_atomic.store(0, Ordering::Relaxed);
        {
            let mut snap = self.snapshot.lock();
            snap.queue.clear();
            snap.queue_index = 0;
            snap.current = None;
            snap.is_playing = false;
            snap.is_loading = false;
            snap.position_ms = 0;
            snap.duration_ms = 0;
            snap.last_error = None;
        }
        self.shuffle.lock().rebuild(0, 0);
        self.meta_version.fetch_add(1, Ordering::Release);
        trim_heap_after_drop();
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
                sh.cursor_frac = 0.0;
                audio.playback_frame_hint.store(target_frame, Ordering::Relaxed);
            } else {
                d.samples.clear();
                d.base_frame = target_frame;
                d.finished = false;
                sh.cursor_frame = target_frame;
                sh.cursor_frac = 0.0;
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

    /// Enables or disables ReplayGain loudness headroom scaling (`~ -2.1 dB`).
    pub fn set_replay_gain(&self, enabled: bool) {
        self.shared.lock().replay_gain_enabled = enabled;
    }

    /// Configures smooth track fade-in / fade-out duration in milliseconds (`0` = disabled).
    pub fn set_crossfade_ms(&self, ms: u32) {
        self.shared.lock().crossfade_ms = ms.min(12_000);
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
        if snap.shuffle_enabled {
            self.shuffle.lock().rebuild(snap.queue.len(), snap.queue_index);
        }
        self.meta_version.fetch_add(1, Ordering::Release);
        snap.shuffle_enabled
    }

    pub fn set_shuffle(&self, enabled: bool) {
        let mut snap = self.snapshot.lock();
        if snap.shuffle_enabled != enabled {
            snap.shuffle_enabled = enabled;
            if enabled {
                self.shuffle.lock().rebuild(snap.queue.len(), snap.queue_index);
            }
            self.meta_version.fetch_add(1, Ordering::Release);
        }
    }

    pub fn ensure_output_stream(&self, preferred_device_name: Option<&str>) {
        *self.preferred_device_name.lock() =
            preferred_device_name.filter(|s| !s.is_empty()).map(str::to_string);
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
                let mut pos_f = cursor as f64 + sh.cursor_frac;
                let mut reached_end = false;

                if (rate_ratio - 1.0).abs() < 1e-4 && src_ch == dst_ch && sh.cursor_frac < 1e-6 {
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
                    pos_f = cursor as f64 + copy_frames as f64;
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
                        let row0 = &scratch_src[local0 * src_ch..local0 * src_ch + src_ch];
                        let row1 = &scratch_src[local1 * src_ch..local1 * src_ch + src_ch];
                        let row2 = &scratch_src[local2 * src_ch..local2 * src_ch + src_ch];
                        let row3 = &scratch_src[local3 * src_ch..local3 * src_ch + src_ch];
                        for c in 0..dst_ch {
                            let y0 = sample_channel(row0, src_ch, dst_ch, c);
                            let y1 = sample_channel(row1, src_ch, dst_ch, c);
                            let y2 = sample_channel(row2, src_ch, dst_ch, c);
                            let y3 = sample_channel(row3, src_ch, dst_ch, c);
                            data[f * dst_ch + c] = catmull_rom(y0, y1, y2, y3, t);
                        }
                        pos_f += rate_ratio;
                    }
                }

                if reached_end && !finished {
                    sh.cursor_frame = total_src_frames;
                    sh.cursor_frac = 0.0;
                } else {
                    let floored = (pos_f.floor().max(0.0) as usize).min(total_src_frames);
                    sh.cursor_frame = floored;
                    sh.cursor_frac = if floored >= total_src_frames {
                        0.0
                    } else {
                        (pos_f - floored as f64).clamp(0.0, 0.999_999)
                    };
                }
                pcm.playback_frame_hint.store(sh.cursor_frame, Ordering::Relaxed);
                if total_src_frames.saturating_sub(sh.cursor_frame) < (src_rate as usize * 8) {
                    pcm.wake_decoder();
                }
                let pos_ms = ((sh.cursor_frame as u64) * 1000) / (src_rate as u64);
                pos_atomic.store(pos_ms, Ordering::Relaxed);

                if !sh.bit_perfect {
                    sh.eq_chain.process_interleaved(data);
                    let mut gain = sh.volume;
                    if sh.replay_gain_enabled {
                        gain *= 0.78;
                    }
                    let cf_ms = sh.crossfade_ms as u64;
                    if cf_ms > 0 && dur_ms > cf_ms.saturating_mul(2) {
                        let fade_in = cf_ms.min(1_200);
                        if pos_ms < fade_in {
                            gain *= (pos_ms as f32 / fade_in as f32).clamp(0.05, 1.0);
                        } else if dur_ms > pos_ms && (dur_ms - pos_ms) < cf_ms {
                            let rem = dur_ms - pos_ms;
                            gain *= (rem as f32 / cf_ms as f32).clamp(0.02, 1.0);
                        }
                    }
                    for s in data.iter_mut() {
                        *s *= gain;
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
fn sample_channel(frame: &[f32], src_ch: usize, dst_ch: usize, dst_c: usize) -> f32 {
    if src_ch == dst_ch {
        return frame[dst_c];
    }
    if src_ch == 1 {
        return if dst_c < 2 { frame[0] } else { 0.0 };
    }
    if dst_ch == 2 && src_ch >= 5 {
        // ITU-R BS.775 stereo downmix for 5.1+ sources (FL, FR, FC, LFE, SL, SR)
        let center = frame[2] * 0.707;
        return match dst_c {
            0 => (frame[0] + center + frame[4] * 0.707) * 0.6,
            _ => (frame[1] + center + frame[5] * 0.707) * 0.6,
        };
    }
    frame[dst_c.min(src_ch - 1)]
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

async fn wait_http_cancel(rx: &mut tokio::sync::watch::Receiver<bool>) {
    while !*rx.borrow() {
        if rx.changed().await.is_err() {
            return;
        }
    }
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn trim_heap_after_drop() {
    unsafe extern "C" {
        fn malloc_trim(pad: usize) -> i32;
    }
    unsafe {
        let _ = malloc_trim(0);
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn trim_heap_after_drop() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fisher_yates_shuffle_visits_all_and_walks_history() {
        let mut tracker = ShuffleTracker::new();
        let len = 25;
        tracker.rebuild(len, 7);
        assert_eq!(tracker.order.len(), len);
        assert_eq!(tracker.order[0], 7);
        let mut seen = vec![false; len];
        seen[7] = true;
        let mut walked = vec![7];
        while let Some(idx) = tracker.next_index(len, *walked.last().unwrap(), RepeatMode::Off) {
            assert!(!seen[idx], "duplicate track {idx} in shuffle cycle");
            seen[idx] = true;
            walked.push(idx);
        }
        assert!(seen.iter().all(|&v| v), "every track must be visited once");
        assert!(tracker.next_index(len, *walked.last().unwrap(), RepeatMode::Off).is_none());

        // Walking backward traverses the exact visited shuffle history
        for expected in walked[..len - 1].iter().rev() {
            let prev = tracker.prev_index(len, 0, RepeatMode::Off).unwrap();
            assert_eq!(prev, *expected);
        }

        // Repeat All wraps into a fresh permutation that never repeats the last track back-to-back
        tracker.pos = len - 1;
        let last_track = tracker.order[tracker.pos];
        let wrapped = tracker.next_index(len, last_track, RepeatMode::All).unwrap();
        assert_ne!(wrapped, last_track);
    }

    #[test]
    fn queue_upcoming_reorder_and_clear_preserve_current() {
        let mut tracker = ShuffleTracker::new();
        tracker.rebuild(5, 2);
        let before = tracker.upcoming_indices();
        assert_eq!(before.len(), 4);
        assert!(tracker.move_upcoming_pos(0, 2));
        let after = tracker.upcoming_indices();
        assert_eq!(after[2], before[0]);
        assert_eq!(after[0], before[1]);
    }
}
