use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use anyhow::{Context, Result};
use symphonia::core::audio::{AudioBufferRef, SampleBuffer, SignalSpec};
use symphonia::core::codecs::{CODEC_TYPE_NULL, DecoderOptions};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::{FormatOptions, SeekMode, SeekTo};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;

const MAX_PCM_BYTES: usize = 1024 * 1024;
const MAX_PREFETCH_BYTES: usize = 768 * 1024;
const WINDOW_LOOKBEHIND_BYTES: u64 = 256 * 1024;
const WINDOW_SLIDE_TRIGGER_BYTES: u64 = 512 * 1024;
const MAX_BYTE_BUF_CAP: usize = 1536 * 1024;

#[derive(Debug, Clone)]
pub struct DecodedAudio {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
    pub channels: u16,
    pub bit_depth: u16,
    pub duration_ms: u64,
}

/// Bounded sliding-window PCM buffer written incrementally by the decode thread and
/// read wait-free by the CPAL audio callback (capped at ~16 MiB regardless of track length).
pub struct StreamingPcm {
    pub inner: parking_lot::Mutex<StreamingPcmData>,
    pub playback_frame_hint: AtomicUsize,
    pub seek_request_ms: AtomicI64,
    wake: (Mutex<()>, Condvar),
}

pub struct StreamingPcmData {
    pub samples: VecDeque<f32>,
    /// Absolute frame index of `samples[0]`.
    pub base_frame: usize,
    pub sample_rate: u32,
    pub channels: u16,
    pub bit_depth: u16,
    pub duration_ms: u64,
    pub finished: bool,
}

impl StreamingPcm {
    pub fn from_decoded(d: DecodedAudio) -> Arc<Self> {
        Arc::new(Self {
            inner: parking_lot::Mutex::new(StreamingPcmData {
                samples: d.samples.into(),
                base_frame: 0,
                sample_rate: d.sample_rate,
                channels: d.channels,
                bit_depth: d.bit_depth,
                duration_ms: d.duration_ms,
                finished: true,
            }),
            playback_frame_hint: AtomicUsize::new(0),
            seek_request_ms: AtomicI64::new(-1),
            wake: (Mutex::new(()), Condvar::new()),
        })
    }

    pub fn new_empty(sample_rate: u32, channels: u16, bit_depth: u16, duration_ms: u64) -> Arc<Self> {
        let initial_cap =
            (sample_rate.min(48_000) as usize).max(8_000) * (channels.max(1) as usize) * 2;
        Arc::new(Self {
            inner: parking_lot::Mutex::new(StreamingPcmData {
                samples: VecDeque::with_capacity(initial_cap),
                base_frame: 0,
                sample_rate,
                channels,
                bit_depth,
                duration_ms,
                finished: false,
            }),
            playback_frame_hint: AtomicUsize::new(0),
            seek_request_ms: AtomicI64::new(-1),
            wake: (Mutex::new(()), Condvar::new()),
        })
    }

    pub fn wake_decoder(&self) {
        self.wake.1.notify_all();
    }
}

struct ByteBufferState {
    buf: Vec<u8>,
    window_start: u64,
    decoder_pos: u64,
    total_len: Option<u64>,
    range_seekable: bool,
    pending_seek: Option<u64>,
    stream_gen: u64,
    eof: bool,
    error: Option<String>,
    aborted: bool,
}

#[derive(Clone)]
pub struct ProgressiveByteStream {
    shared: Arc<(Mutex<ByteBufferState>, Condvar)>,
    window_notify: Arc<tokio::sync::Notify>,
    pos: u64,
}

impl ProgressiveByteStream {
    pub fn new(total_len: Option<u64>) -> (Self, ProgressiveByteWriter) {
        let shared = Arc::new((
            Mutex::new(ByteBufferState {
                buf: Vec::new(),
                window_start: 0,
                decoder_pos: 0,
                total_len,
                range_seekable: false,
                pending_seek: None,
                stream_gen: 0,
                eof: false,
                error: None,
                aborted: false,
            }),
            Condvar::new(),
        ));
        let window_notify = Arc::new(tokio::sync::Notify::new());
        (
            Self {
                shared: Arc::clone(&shared),
                window_notify: Arc::clone(&window_notify),
                pos: 0,
            },
            ProgressiveByteWriter {
                shared,
                window_notify,
            },
        )
    }
}

pub struct ProgressiveByteWriter {
    shared: Arc<(Mutex<ByteBufferState>, Condvar)>,
    window_notify: Arc<tokio::sync::Notify>,
}

impl ProgressiveByteWriter {
    pub fn set_total_len(&self, total: Option<u64>) {
        let (lock, cv) = &*self.shared;
        let mut st = lock.lock().unwrap();
        st.total_len = total;
        cv.notify_all();
    }

    pub fn set_range_seekable(&self, seekable: bool) {
        let (lock, cv) = &*self.shared;
        let mut st = lock.lock().unwrap();
        st.range_seekable = seekable;
        cv.notify_all();
    }

    pub fn current_gen(&self) -> u64 {
        self.shared.0.lock().unwrap().stream_gen
    }

    pub fn take_seek(&self) -> Option<(u64, u64)> {
        let (lock, cv) = &*self.shared;
        let mut st = lock.lock().unwrap();
        let pos = st.pending_seek.take()?;
        st.buf = Vec::new();
        st.window_start = pos;
        st.decoder_pos = pos;
        st.eof = false;
        cv.notify_all();
        Some((pos, st.stream_gen))
    }

    pub fn push(&self, chunk: &[u8]) {
        let (lock, cv) = &*self.shared;
        let mut st = lock.lock().unwrap();
        if !st.aborted && st.pending_seek.is_none() {
            st.buf.extend_from_slice(chunk);
        }
        cv.notify_all();
    }

    pub fn push_for_gen(&self, expected_gen: u64, chunk: &[u8]) -> bool {
        let (lock, cv) = &*self.shared;
        let mut st = lock.lock().unwrap();
        if st.aborted || st.stream_gen != expected_gen || st.pending_seek.is_some() {
            return false;
        }
        st.buf.extend_from_slice(chunk);
        cv.notify_all();
        true
    }

    pub fn finish(&self) {
        let (lock, cv) = &*self.shared;
        let mut st = lock.lock().unwrap();
        st.eof = true;
        if st.range_seekable && st.buf.capacity() > MAX_BYTE_BUF_CAP {
            st.buf.shrink_to(MAX_BYTE_BUF_CAP.max(st.buf.len()));
        } else {
            st.buf.shrink_to_fit();
        }
        cv.notify_all();
        self.window_notify.notify_waiters();
    }

    pub fn finish_for_gen(&self, expected_gen: u64) {
        let (lock, cv) = &*self.shared;
        let mut st = lock.lock().unwrap();
        if st.stream_gen != expected_gen || st.pending_seek.is_some() {
            return;
        }
        st.eof = true;
        if st.range_seekable && st.buf.capacity() > MAX_BYTE_BUF_CAP {
            st.buf.shrink_to(MAX_BYTE_BUF_CAP.max(st.buf.len()));
        } else {
            st.buf.shrink_to_fit();
        }
        cv.notify_all();
        self.window_notify.notify_waiters();
    }

    pub fn fail(&self, msg: String) {
        let (lock, cv) = &*self.shared;
        let mut st = lock.lock().unwrap();
        st.error = Some(msg);
        st.eof = true;
        cv.notify_all();
        self.window_notify.notify_waiters();
    }

    pub fn abort(&self) {
        let (lock, cv) = &*self.shared;
        let mut st = lock.lock().unwrap();
        st.aborted = true;
        st.eof = true;
        st.pending_seek = None;
        st.buf = Vec::new();
        cv.notify_all();
        self.window_notify.notify_waiters();
    }

    pub fn is_aborted(&self) -> bool {
        self.shared.0.lock().unwrap().aborted
    }

    pub async fn wait_for_window(&self) {
        loop {
            let notified = self.window_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let st = self.shared.0.lock().unwrap();
                let rel_dec = st.decoder_pos.saturating_sub(st.window_start) as usize;
                let buffered_ahead = st.buf.len().saturating_sub(rel_dec);
                if st.aborted
                    || st.pending_seek.is_some()
                    || (st.eof && st.pending_seek.is_none())
                    || buffered_ahead < MAX_PREFETCH_BYTES
                {
                    return;
                }
            }
            notified.await;
        }
    }

    pub async fn wait_for_seek_or_abort(&self) -> Option<(u64, u64)> {
        loop {
            let notified = self.window_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let (lock, cv) = &*self.shared;
                let mut st = lock.lock().unwrap();
                if st.aborted {
                    return None;
                }
                if let Some(pos) = st.pending_seek.take() {
                    st.buf = Vec::new();
                    st.window_start = pos;
                    st.decoder_pos = pos;
                    st.eof = false;
                    cv.notify_all();
                    return Some((pos, st.stream_gen));
                }
            }
            notified.await;
        }
    }
}

impl Read for ProgressiveByteStream {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        let (lock, cv) = &*self.shared;
        let mut st = lock.lock().unwrap();
        loop {
            if st.aborted {
                return Ok(0);
            }
            if st.pending_seek.is_none()
                && st.range_seekable
                && (self.pos < st.window_start
                    || (st.eof
                        && st
                            .total_len
                            .is_some_and(|tot| self.pos < tot && (self.pos - st.window_start) as usize >= st.buf.len())))
            {
                let target = self.pos;
                st.buf = Vec::new();
                st.window_start = target;
                st.decoder_pos = target;
                st.eof = false;
                st.pending_seek = Some(target);
                st.stream_gen = st.stream_gen.wrapping_add(1);
                self.window_notify.notify_waiters();
            }
            if st.pending_seek.is_some() {
                st = cv.wait(st).unwrap();
                continue;
            }
            if let Some(ref err) = st.error {
                let end_abs = st.window_start + st.buf.len() as u64;
                if self.pos >= end_abs {
                    return Err(std::io::Error::new(std::io::ErrorKind::Other, err.clone()));
                }
            }
            if self.pos >= st.window_start {
                let rel = (self.pos - st.window_start) as usize;
                if rel < st.buf.len() {
                    let avail = st.buf.len() - rel;
                    let n = avail.min(out.len());
                    out[..n].copy_from_slice(&st.buf[rel..rel + n]);
                    self.pos += n as u64;
                    if self.pos > st.decoder_pos {
                        st.decoder_pos = self.pos;
                    }
                    // Slide window on Range-seekable HTTP streams so only ~1 MiB stays in RAM.
                    if st.range_seekable
                        && st.decoder_pos > st.window_start + WINDOW_SLIDE_TRIGGER_BYTES
                    {
                        let target_start = st.decoder_pos - WINDOW_LOOKBEHIND_BYTES;
                        let drop_n = (target_start.saturating_sub(st.window_start)) as usize;
                        let drain_n = drop_n.min(st.buf.len());
                        if drain_n > 0 {
                            st.buf.drain(..drain_n);
                            st.window_start += drain_n as u64;
                            if st.buf.capacity() > MAX_BYTE_BUF_CAP
                                && st.buf.len() <= MAX_BYTE_BUF_CAP
                            {
                                st.buf.shrink_to(MAX_BYTE_BUF_CAP);
                            }
                        }
                    }
                    let rel_dec = st.decoder_pos.saturating_sub(st.window_start) as usize;
                    if st.buf.len().saturating_sub(rel_dec) < MAX_PREFETCH_BYTES {
                        self.window_notify.notify_waiters();
                    }
                    return Ok(n);
                }
            }
            if st.eof {
                return Ok(0);
            }
            st = cv.wait(st).unwrap();
        }
    }
}

impl Seek for ProgressiveByteStream {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        let (lock, _) = &*self.shared;
        let mut st = lock.lock().unwrap();
        let base_len = st
            .total_len
            .unwrap_or_else(|| st.window_start + st.buf.len() as u64) as i64;
        let next: i64 = match pos {
            SeekFrom::Start(offset) => offset as i64,
            SeekFrom::Current(delta) => self.pos as i64 + delta,
            SeekFrom::End(delta) => base_len + delta,
        };
        if next < 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "negative seek",
            ));
        }
        let target = next as u64;
        self.pos = target;
        let end_abs = st.window_start + st.buf.len() as u64;
        if target >= st.window_start && target <= end_abs {
            st.decoder_pos = target;
        } else if st.range_seekable {
            st.buf = Vec::new();
            st.window_start = target;
            st.decoder_pos = target;
            st.eof = false;
            st.pending_seek = Some(target);
            st.stream_gen = st.stream_gen.wrapping_add(1);
        } else {
            st.decoder_pos = target;
        }
        self.window_notify.notify_waiters();
        Ok(self.pos)
    }
}

impl MediaSource for ProgressiveByteStream {
    fn is_seekable(&self) -> bool {
        self.shared.0.lock().unwrap().total_len.is_some()
    }

    fn byte_len(&self) -> Option<u64> {
        self.shared.0.lock().unwrap().total_len
    }
}

/// Decodes a local audio file into interleaved f32 PCM.
pub fn decode_audio_file(path: &Path) -> Result<DecodedAudio> {
    let file =
        File::open(path).with_context(|| format!("failed opening audio file {}", path.display()))?;
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    decode_mss_full(mss, hint)
}

/// Decodes raw audio bytes into interleaved f32 PCM.
pub fn decode_audio_bytes(bytes: Vec<u8>, content_type: &str) -> Result<DecodedAudio> {
    let hint = hint_for_content_type(content_type);
    let mss = MediaSourceStream::new(Box::new(Cursor::new(bytes)), Default::default());
    decode_mss_full(mss, hint)
}

pub fn hint_for_content_type(content_type: &str) -> Hint {
    let mut hint = Hint::new();
    let lower = content_type.to_lowercase();
    if lower.contains("webm") {
        hint.with_extension("webm");
    } else if lower.contains("mp4") || lower.contains("m4a") || lower.contains("aac") {
        hint.with_extension("m4a");
    } else if lower.contains("flac") {
        hint.with_extension("flac");
    } else if lower.contains("ogg") || lower.contains("opus") {
        hint.with_extension("ogg");
    } else if lower.contains("mpeg") || lower.contains("mp3") {
        hint.with_extension("mp3");
    } else if lower.contains("wav") {
        hint.with_extension("wav");
    }
    hint
}

/// Streams a `MediaSource` progressively into `StreamingPcm`, invoking `on_ready`
/// once the stream header + initial PCM frames are decoded so playback can begin immediately.
pub fn decode_streaming_source<F>(
    source: Box<dyn MediaSource>,
    hint: Hint,
    cancel: Arc<AtomicBool>,
    on_ready: F,
) -> Result<()>
where
    F: FnOnce(Arc<StreamingPcm>),
{
    let mss = MediaSourceStream::new(source, Default::default());
    let probed = symphonia::default::get_probe().format(
        &hint,
        mss,
        &FormatOptions::default(),
        &MetadataOptions::default(),
    )?;
    let mut format = probed.format;

    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .context("no supported audio track found")?;

    let track_id = track.id;
    let codec_params = track.codec_params.clone();
    let sample_rate = codec_params.sample_rate.unwrap_or(48_000);
    let channels = codec_params
        .channels
        .map(|c| c.count() as u16)
        .unwrap_or(2);
    let bit_depth = codec_params.bits_per_sample.unwrap_or(16) as u16;
    let duration_ms = codec_params
        .n_frames
        .map(|frames| (frames * 1000) / (sample_rate.max(1) as u64))
        .unwrap_or(0);

    let ch_usize = channels.max(1) as usize;
    let time_base = codec_params.time_base;
    let bytes_per_frame = ch_usize * std::mem::size_of::<f32>();
    let max_window_frames = (MAX_PCM_BYTES / bytes_per_frame).max(sample_rate.max(1) as usize * 3);
    let keep_behind_frames = (max_window_frames / 4).min(sample_rate.max(1) as usize);
    let max_ahead_frames = max_window_frames
        .saturating_sub(keep_behind_frames)
        .max(sample_rate.max(1) as usize * 2);
    let min_trim_frames = (sample_rate.max(1) as usize / 2).max(4096);

    let mut decoder =
        symphonia::default::get_codecs().make(&codec_params, &DecoderOptions::default())?;

    let pcm = StreamingPcm::new_empty(sample_rate, channels, bit_depth, duration_ms);
    let mut ready_cb = Some(on_ready);
    // Prebuffer ~0.33s of decoded PCM (Spotifast-style fast start) before starting CPAL output.
    let min_prebuffer_samples = ((sample_rate as usize / 3).max(4_096)) * ch_usize;
    let flush_threshold_samples = (sample_rate as usize / 12).max(4096) * ch_usize;
    let mut pending_samples: Vec<f32> = Vec::with_capacity(flush_threshold_samples * 2);
    let mut total_decoded_samples: usize = 0;
    let mut sample_buf: Option<(SampleBuffer<f32>, SignalSpec, usize)> = None;

    loop {
        if cancel.load(Ordering::Relaxed) {
            break;
        }

        // Handle out-of-window seek requests directly in the compressed container stream.
        let seek_req = pcm.seek_request_ms.swap(-1, Ordering::AcqRel);
        if seek_req >= 0 {
            let target_time = Time::from(Duration::from_millis(seek_req as u64));
            let seek_res = format
                .seek(
                    SeekMode::Accurate,
                    SeekTo::Time {
                        time: target_time,
                        track_id: Some(track_id),
                    },
                )
                .or_else(|_| {
                    format.seek(
                        SeekMode::Coarse,
                        SeekTo::Time {
                            time: target_time,
                            track_id: Some(track_id),
                        },
                    )
                });
            if let Ok(seeked) = seek_res {
                decoder.reset();
                pending_samples.clear();
                let actual_frame = if let Some(tb) = time_base {
                    let t = tb.calc_time(seeked.actual_ts);
                    ((t.seconds as f64 + t.frac) * sample_rate as f64).round() as usize
                } else {
                    ((seek_req as f64 / 1000.0) * sample_rate as f64).round() as usize
                };
                let mut data = pcm.inner.lock();
                data.samples.clear();
                data.base_frame = actual_frame;
                data.finished = false;
            }
        }

        // Enforce 16 MiB bounded sliding window & trim consumed samples behind playhead.
        let should_wait = {
            let cursor = pcm.playback_frame_hint.load(Ordering::Relaxed);
            let mut data = pcm.inner.lock();
            let buf_frames = data.samples.len() / ch_usize;
            if cursor > data.base_frame + keep_behind_frames {
                let drop_frames = (cursor - keep_behind_frames - data.base_frame).min(buf_frames);
                if drop_frames >= min_trim_frames {
                    data.samples.drain(..drop_frames * ch_usize);
                    data.base_frame += drop_frames;
                    if data.samples.capacity() > max_window_frames * ch_usize * 2 {
                        data.samples.shrink_to(max_window_frames * ch_usize);
                    }
                }
            }
            let end_frame = data.base_frame + (data.samples.len() / ch_usize);
            end_frame.saturating_sub(cursor) >= max_ahead_frames
        };
        if should_wait {
            let g = pcm.wake.0.lock().unwrap();
            let _ = pcm.wake.1.wait_timeout(g, Duration::from_millis(30));
            continue;
        }

        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymphoniaError::IoError(err))
                if err.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                let total_end_frame = {
                    let mut data = pcm.inner.lock();
                    if !pending_samples.is_empty() {
                        data.samples.extend(pending_samples.drain(..));
                    }
                    data.finished = true;
                    let end_f = data.base_frame + (data.samples.len() / ch_usize);
                    if data.duration_ms == 0 && sample_rate > 0 {
                        data.duration_ms = (end_f as u64 * 1000) / (sample_rate as u64);
                    }
                    end_f
                };
                if total_decoded_samples == 0 && total_end_frame == 0 && !cancel.load(Ordering::Relaxed)
                {
                    anyhow::bail!("Stream produced zero audio frames");
                }
                if let Some(cb) = ready_cb.take() {
                    cb(Arc::clone(&pcm));
                }
                pending_samples.clear();
                pending_samples.shrink_to_fit();
                sample_buf = None;
                // Wait cleanly at EOF so user can still scrub backward without keeping huge PCM in RAM.
                while !cancel.load(Ordering::Relaxed) && pcm.seek_request_ms.load(Ordering::Acquire) < 0
                {
                    let g = pcm.wake.0.lock().unwrap();
                    let _ = pcm.wake.1.wait_timeout(g, Duration::from_millis(120));
                }
                if cancel.load(Ordering::Relaxed) {
                    return Ok(());
                }
                continue;
            }
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(_) => break,
        };

        if packet.track_id() != track_id {
            continue;
        }

        match decoder.decode(&packet) {
            Ok(decoded) => {
                let samples = copy_decoded_interleaved(decoded, &mut sample_buf);
                pending_samples.extend_from_slice(samples);
                total_decoded_samples += samples.len();

                let should_flush = pending_samples.len() >= flush_threshold_samples
                    || (ready_cb.is_some() && total_decoded_samples >= min_prebuffer_samples);
                if should_flush {
                    let len = {
                        let mut data = pcm.inner.lock();
                        data.samples.extend(pending_samples.drain(..));
                        data.samples.len()
                    };
                    if len >= min_prebuffer_samples {
                        if let Some(cb) = ready_cb.take() {
                            cb(Arc::clone(&pcm));
                        }
                    }
                }
            }
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(_) => break,
        }
    }

    let final_len = {
        let mut data = pcm.inner.lock();
        if !pending_samples.is_empty() {
            data.samples.extend(pending_samples.drain(..));
        }
        data.finished = true;
        let total_frames = data.base_frame + (data.samples.len() / ch_usize);
        if data.duration_ms == 0 && sample_rate > 0 {
            data.duration_ms = (total_frames as u64 * 1000) / (sample_rate as u64);
        }
        total_frames
    };
    if final_len == 0 && total_decoded_samples == 0 && !cancel.load(Ordering::Relaxed) {
        anyhow::bail!("Stream produced zero audio frames");
    }
    if let Some(cb) = ready_cb.take() {
        cb(pcm);
    }

    Ok(())
}

/// Fetches an HTTP audio stream in sliding `Range` chunks into `ProgressiveByteWriter`,
/// supporting transparent seek restarts when playback scrubs outside the active byte window.
pub async fn stream_http_chunks(
    url: String,
    headers: HashMap<String, String>,
    writer: Arc<ProgressiveByteWriter>,
) -> Result<()> {
    let client = lastwave_core::shared_http_client();

    let chunk_size: u64 = 384 * 1024;
    let mut offset: u64 = 0;
    let mut cur_gen = writer.current_gen();

    let mut first_req = client.get(&url).header("Range", format!("bytes=0-{}", chunk_size - 1));
    for (k, v) in &headers {
        first_req = first_req.header(k, v);
    }
    let mut first_resp = match first_req.send().await.and_then(|r| r.error_for_status()) {
        Ok(r) => r,
        Err(err) => {
            writer.fail(err.to_string());
            return Err(err.into());
        }
    };

    if first_resp.status() == reqwest::StatusCode::OK {
        // Server ignored Range and returned the full body stream.
        writer.set_range_seekable(false);
        writer.set_total_len(first_resp.content_length());
        while let Some(chunk) = first_resp.chunk().await? {
            if writer.is_aborted() {
                return Ok(());
            }
            writer.push(&chunk);
            writer.wait_for_window().await;
        }
        writer.finish();
        return Ok(());
    }

    // 206 Partial Content: parse Content-Range: bytes 0-393215/3449447
    let total_len = first_resp
        .headers()
        .get(reqwest::header::CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.rsplit('/').next())
        .and_then(|n| n.parse::<u64>().ok());
    writer.set_range_seekable(true);
    writer.set_total_len(total_len);

    while let Some(chunk) = first_resp.chunk().await? {
        if writer.is_aborted() {
            return Ok(());
        }
        if let Some((seek_pos, gen)) = writer.take_seek() {
            offset = seek_pos;
            cur_gen = gen;
            break;
        }
        if !chunk.is_empty() && writer.push_for_gen(cur_gen, &chunk) {
            offset += chunk.len() as u64;
        }
    }
    drop(first_resp);

    loop {
        if writer.is_aborted() {
            return Ok(());
        }
        if let Some((seek_pos, gen)) = writer.take_seek() {
            offset = seek_pos;
            cur_gen = gen;
        }
        if total_len.is_some_and(|tot| offset >= tot) {
            writer.finish_for_gen(cur_gen);
            match writer.wait_for_seek_or_abort().await {
                Some((seek_pos, gen)) => {
                    offset = seek_pos;
                    cur_gen = gen;
                    continue;
                }
                None => return Ok(()),
            }
        }
        writer.wait_for_window().await;
        if writer.is_aborted() {
            return Ok(());
        }
        if let Some((seek_pos, gen)) = writer.take_seek() {
            offset = seek_pos;
            cur_gen = gen;
            continue;
        }

        let end = match total_len {
            Some(tot) if tot > offset => (offset + chunk_size - 1).min(tot - 1),
            _ => offset + chunk_size - 1,
        };
        let mut resp_opt = None;
        let mut last_err = None;
        for attempt in 0..2 {
            if let Some((seek_pos, gen)) = writer.take_seek() {
                offset = seek_pos;
                cur_gen = gen;
                break;
            }
            let mut req = client.get(&url).header("Range", format!("bytes={offset}-{end}"));
            for (k, v) in &headers {
                req = req.header(k, v);
            }
            match req.send().await {
                Ok(resp) if resp.status() == reqwest::StatusCode::RANGE_NOT_SATISFIABLE => {
                    writer.finish_for_gen(cur_gen);
                    match writer.wait_for_seek_or_abort().await {
                        Some((seek_pos, gen)) => {
                            offset = seek_pos;
                            cur_gen = gen;
                            resp_opt = None;
                            last_err = None;
                            break;
                        }
                        None => return Ok(()),
                    }
                }
                Ok(resp) if resp.status().is_success() => {
                    resp_opt = Some(resp);
                    break;
                }
                Ok(resp) => {
                    last_err = Some(anyhow::anyhow!("Stream HTTP {}", resp.status()));
                }
                Err(err) => {
                    last_err = Some(err.into());
                }
            }
            if attempt == 0 {
                tokio::time::sleep(Duration::from_millis(120)).await;
            }
        }
        if resp_opt.is_none() && last_err.is_none() {
            continue;
        }
        let mut stream_resp = match resp_opt {
            Some(r) => r,
            None => {
                let err = last_err.unwrap_or_else(|| anyhow::anyhow!("Stream chunk fetch failed"));
                writer.fail(err.to_string());
                return Err(err);
            }
        };
        let mut got_any = false;
        let mut sought = false;
        while let Some(chunk) = stream_resp.chunk().await? {
            if writer.is_aborted() {
                return Ok(());
            }
            if let Some((seek_pos, gen)) = writer.take_seek() {
                offset = seek_pos;
                cur_gen = gen;
                sought = true;
                break;
            }
            if !chunk.is_empty() {
                if writer.push_for_gen(cur_gen, &chunk) {
                    got_any = true;
                    offset += chunk.len() as u64;
                }
            }
        }
        if sought {
            continue;
        }
        if !got_any {
            writer.finish_for_gen(cur_gen);
            match writer.wait_for_seek_or_abort().await {
                Some((seek_pos, gen)) => {
                    offset = seek_pos;
                    cur_gen = gen;
                }
                None => return Ok(()),
            }
        }
    }
}

fn decode_mss_full(mss: MediaSourceStream, hint: Hint) -> Result<DecodedAudio> {
    let probed = symphonia::default::get_probe().format(
        &hint,
        mss,
        &FormatOptions::default(),
        &MetadataOptions::default(),
    )?;
    let mut format = probed.format;

    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .context("no supported audio track found")?;

    let track_id = track.id;
    let codec_params = track.codec_params.clone();
    let sample_rate = codec_params.sample_rate.unwrap_or(48_000);
    let channels = codec_params
        .channels
        .map(|c| c.count() as u16)
        .unwrap_or(2);
    let bit_depth = codec_params.bits_per_sample.unwrap_or(16) as u16;
    let duration_ms = codec_params
        .n_frames
        .map(|frames| (frames * 1000) / (sample_rate.max(1) as u64))
        .unwrap_or(0);

    let mut decoder =
        symphonia::default::get_codecs().make(&codec_params, &DecoderOptions::default())?;

    let mut samples: Vec<f32> = Vec::new();
    let mut sample_buf: Option<(SampleBuffer<f32>, SignalSpec, usize)> = None;

    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymphoniaError::IoError(err))
                if err.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(_) => break,
        };

        if packet.track_id() != track_id {
            continue;
        }

        match decoder.decode(&packet) {
            Ok(decoded) => {
                samples.extend_from_slice(copy_decoded_interleaved(decoded, &mut sample_buf));
            }
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(_) => break,
        }
    }

    let final_duration_ms = if duration_ms > 0 {
        duration_ms
    } else if sample_rate > 0 && channels > 0 {
        let frames = samples.len() as u64 / (channels as u64);
        (frames * 1000) / (sample_rate as u64)
    } else {
        0
    };

    Ok(DecodedAudio {
        samples,
        sample_rate,
        channels,
        bit_depth,
        duration_ms: final_duration_ms,
    })
}

fn copy_decoded_interleaved<'a>(
    decoded: AudioBufferRef<'_>,
    sample_buf: &'a mut Option<(SampleBuffer<f32>, SignalSpec, usize)>,
) -> &'a [f32] {
    let spec = *decoded.spec();
    let frames = decoded.frames();
    let need_realloc = match sample_buf {
        Some((_, prev_spec, cap_frames)) => *prev_spec != spec || frames > *cap_frames,
        None => true,
    };
    if need_realloc {
        let cap_frames = decoded.capacity().max(frames).max(1);
        *sample_buf = Some((
            SampleBuffer::<f32>::new(cap_frames as u64, spec),
            spec,
            cap_frames,
        ));
    }
    let (buf, _, _) = sample_buf.as_mut().expect("sample_buf initialized");
    buf.copy_interleaved_ref(decoded);
    buf.samples()
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn streaming_pcm_defaults_bounded_and_wakes_cleanly() {
        let pcm = StreamingPcm::new_empty(48_000, 2, 16, 240_000);
        let d = pcm.inner.lock();
        assert_eq!(d.base_frame, 0);
        assert!(d.samples.capacity() < 48_000 * 2 * 10);
        drop(d);
        pcm.seek_request_ms.store(12_000, Ordering::Release);
        pcm.wake_decoder();
        assert_eq!(pcm.seek_request_ms.load(Ordering::Acquire), 12_000);
    }

    #[test]
    fn progressive_byte_stream_slides_window_and_triggers_range_seek() {
        let (mut stream, writer) = ProgressiveByteStream::new(Some(2 * 1024 * 1024));
        writer.set_range_seekable(true);
        let block = vec![0x5Au8; 768 * 1024];
        writer.push(&block);

        let mut scratch = vec![0u8; 64 * 1024];
        for _ in 0..10 {
            let n = stream.read(&mut scratch).unwrap();
            assert_eq!(n, scratch.len());
        }
        {
            let st = stream.shared.0.lock().unwrap();
            assert!(
                st.window_start > 0,
                "expected byte window to slide once decoder passed 512 KiB"
            );
            assert!(
                st.buf.len() <= 512 * 1024,
                "expected retained lookbehind + ahead to stay bounded, got {}",
                st.buf.len()
            );
        }

        // Seeking backward before window_start must request an HTTP Range restart.
        let pos = stream.seek(SeekFrom::Start(4096)).unwrap();
        assert_eq!(pos, 4096);
        let req = writer.take_seek().expect("pending Range seek");
        assert_eq!(req.0, 4096);
    }
}

#[cfg(test)]
mod live_tests {
    use super::*;
    use lastwave_core::AudioQualityTier;
    use lastwave_innertube::InnerTubeClient;

    #[tokio::test]
    #[ignore]
    async fn live_decodes_youtube_aac_stream() {
        let yt = InnerTubeClient::new();
        let stream = yt
            .resolve_stream("dQw4w9WgXcQ", AudioQualityTier::MaxHiRes, None)
            .await
            .expect("resolve_stream");
        println!(
            "Resolved: codec={} mime={} bitrate={} url_len={}",
            stream.audio_codec,
            stream.mime_type,
            stream.bitrate_kbps,
            stream.url.len()
        );
        let (byte_stream, writer) = ProgressiveByteStream::new(None);
        let writer = Arc::new(writer);
        let url = stream.url.clone();
        let headers = stream.request_headers.clone();
        tokio::spawn(async move {
            let _ = stream_http_chunks(url, headers, writer).await;
        });
        let hint = hint_for_content_type(&stream.mime_type);
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = tokio::sync::oneshot::channel();
        let mut tx = Some(tx);
        let cancel2 = Arc::clone(&cancel);
        std::thread::spawn(move || {
            let _ = decode_streaming_source(Box::new(byte_stream), hint, cancel2, move |pcm| {
                if let Some(tx) = tx.take() {
                    let _ = tx.send(pcm);
                }
            });
        });
        let pcm = rx.await.expect("ready");
        let len = pcm.inner.lock().samples.len();
        println!("First audio ready! buffered_samples={len}");
        cancel.store(true, Ordering::Relaxed);
        assert!(len > 0);
    }
}
