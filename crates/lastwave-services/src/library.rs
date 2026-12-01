use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use lofty::prelude::{Accessor, AudioFile, TaggedFileExt};
use lofty::probe::Probe;
use reqwest::Client;

use lastwave_core::{AppDatabase, DownloadedTrack, PlayableTrack};

static LIB_HTTP_CLIENT: LazyLock<Client> = LazyLock::new(|| {
    Client::builder()
        .timeout(Duration::from_secs(60))
        .pool_max_idle_per_host(4)
        .build()
        .unwrap_or_else(|_| Client::new())
});

const AUDIO_EXTENSIONS: &[&str] = &["flac", "mp3", "m4a", "opus", "ogg", "wav", "aac"];

pub fn scan_local_folders(folders: &[String]) -> Vec<PlayableTrack> {
    let mut out = Vec::new();
    for folder in folders {
        scan_dir_recursive(Path::new(folder), &mut out);
    }
    out.sort_by_cached_key(|a| a.title.to_lowercase());
    out
}

fn scan_dir_recursive(dir: &Path, out: &mut Vec<PlayableTrack>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            scan_dir_recursive(&path, out);
        } else if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            if AUDIO_EXTENSIONS.contains(&ext.to_lowercase().as_str()) {
                out.push(read_track_tags(&path));
            }
        }
    }
}

pub fn read_track_tags(path: &Path) -> PlayableTrack {
    let fallback_title = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Unknown Track")
        .to_string();

    let mut track = PlayableTrack {
        title: fallback_title,
        artist: "Local Audio".to_string(),
        album: String::new(),
        artwork_url: String::new(),
        video_id: String::new(),
        playback_url: path.to_string_lossy().to_string(),
        playback_mime_type: String::new(),
        duration_ms: 0,
        album_browse_id: String::new(),
    };

    if let Ok(tagged) = Probe::open(path).and_then(|p| p.read()) {
        track.duration_ms = tagged.properties().duration().as_millis() as u64;
        if let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) {
            if let Some(t) = tag.title() {
                if !t.is_empty() {
                    track.title = t.to_string();
                }
            }
            if let Some(a) = tag.artist() {
                if !a.is_empty() {
                    track.artist = a.to_string();
                }
            }
            if let Some(al) = tag.album() {
                track.album = al.to_string();
            }
        }
    }
    track
}

pub async fn download_track_to_disk(
    track: &PlayableTrack,
    stream_url: &str,
    headers: &HashMap<String, String>,
    dest_dir: &Path,
    ext: &str,
    db: Option<&AppDatabase>,
) -> Result<DownloadedTrack> {
    std::fs::create_dir_all(dest_dir)?;
    let safe_artist = sanitize_filename(&track.artist);
    let safe_title = sanitize_filename(&track.title);
    let file_path: PathBuf = dest_dir.join(format!("{safe_artist} - {safe_title}.{ext}"));

    let mut req = LIB_HTTP_CLIENT.get(stream_url);
    for (k, v) in headers {
        req = req.header(k, v);
    }
    let mut resp = req.send().await?.error_for_status()?;
    let tmp_path = file_path.with_extension(format!("{ext}.part"));
    let mut file = std::io::BufWriter::new(std::fs::File::create(&tmp_path)?);
    let mut total_written: u64 = 0;
    while let Some(chunk) = resp.chunk().await? {
        file.write_all(&chunk)?;
        total_written += chunk.len() as u64;
    }
    file.flush()?;
    drop(file);
    std::fs::rename(&tmp_path, &file_path)?;

    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);

    let record = DownloadedTrack {
        id: 0,
        track_key: track.queue_key(),
        title: track.title.clone(),
        artist: track.artist.clone(),
        album: track.album.clone(),
        artwork_url: track.artwork_url.clone(),
        file_path: file_path.to_string_lossy().to_string(),
        file_size_bytes: total_written,
        format_badge: ext.to_uppercase(),
        duration_ms: track.duration_ms,
        bitrate_kbps: 0,
        is_lossless: ext.eq_ignore_ascii_case("flac"),
        has_lyrics: false,
        lrc_file_path: String::new(),
        downloaded_at_millis: now_ms,
        tag_status: "downloaded".into(),
    };

    if let Some(db) = db {
        db.save_downloaded_track(&record)?;
    }

    Ok(record)
}

fn sanitize_filename(input: &str) -> String {
    let cleaned: String = input
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || " -_.,()".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "track".to_string()
    } else {
        trimmed.to_string()
    }
}
