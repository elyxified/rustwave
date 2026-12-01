use std::collections::{HashMap, VecDeque};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// Quality tier constants mirroring LastWave Desktop (`AudioQualityTiers`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(i32)]
pub enum AudioQualityTier {
    YoutubeOnly = -1,
    DataSaver = 4,
    Mp3320 = 5,
    CdLossless = 6,
    HiRes96 = 7,
    MaxHiRes = 27,
    DolbyAtmos = 28,
}

impl AudioQualityTier {
    pub const ALL: [Self; 7] = [
        Self::YoutubeOnly,
        Self::DataSaver,
        Self::Mp3320,
        Self::CdLossless,
        Self::HiRes96,
        Self::MaxHiRes,
        Self::DolbyAtmos,
    ];

    pub fn from_code(code: i32) -> Self {
        match code {
            -1 => Self::YoutubeOnly,
            4 => Self::DataSaver,
            5 => Self::Mp3320,
            6 => Self::CdLossless,
            7 => Self::HiRes96,
            27 => Self::MaxHiRes,
            28 => Self::DolbyAtmos,
            _ => Self::MaxHiRes,
        }
    }

    pub fn code(self) -> i32 {
        self as i32
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::YoutubeOnly => "Opus · YouTube",
            Self::DataSaver => "Data saver",
            Self::Mp3320 => "320k MP3",
            Self::CdLossless => "Lossless · 16/44.1",
            Self::HiRes96 => "Hi-Res · 24/96",
            Self::MaxHiRes => "Hi-Res · 24/192",
            Self::DolbyAtmos => "Dolby Atmos",
        }
    }

    pub fn short_badge(
        is_lossless: bool,
        bit_depth: u16,
        sampling_rate_khz: f32,
        codec: &str,
    ) -> String {
        let upper = codec.to_uppercase();
        if upper.contains("ATMOS") || upper.contains("DOLBY") {
            return "ATMOS".to_string();
        }
        if !is_lossless {
            return if upper.is_empty() {
                "OPUS".to_string()
            } else {
                upper
            };
        }
        if bit_depth >= 24 && sampling_rate_khz >= 88.0 {
            return "HI-RES".to_string();
        }
        if bit_depth >= 24 {
            return "HI-RES".to_string();
        }
        "LOSSLESS".to_string()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum RepeatMode {
    #[default]
    Off,
    All,
    One,
}

impl RepeatMode {
    pub fn cycle(self) -> Self {
        match self {
            Self::Off => Self::All,
            Self::All => Self::One,
            Self::One => Self::Off,
        }
    }

    pub fn mpris_loop_status(self) -> &'static str {
        match self {
            Self::Off => "None",
            Self::All => "Playlist",
            Self::One => "Track",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayableTrack {
    pub title: String,
    pub artist: String,
    #[serde(default)]
    pub album: String,
    #[serde(default)]
    pub artwork_url: String,
    #[serde(default)]
    pub video_id: String,
    #[serde(default)]
    pub playback_url: String,
    #[serde(default)]
    pub playback_mime_type: String,
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub album_browse_id: String,
}

impl PlayableTrack {
    pub fn new(title: impl Into<String>, artist: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            artist: artist.into(),
            album: String::new(),
            artwork_url: String::new(),
            video_id: String::new(),
            playback_url: String::new(),
            playback_mime_type: String::new(),
            duration_ms: 0,
            album_browse_id: String::new(),
        }
    }

    pub fn media_id(&self) -> String {
        if !self.playback_url.is_empty() {
            format!("local:{}", self.playback_url)
        } else if !self.video_id.is_empty() {
            self.video_id.clone()
        } else {
            format!(
                "query:{}|{}",
                self.artist.to_lowercase(),
                self.title.to_lowercase()
            )
        }
    }

    pub fn queue_key(&self) -> String {
        format!(
            "{}|{}",
            self.title.to_lowercase(),
            self.artist.to_lowercase()
        )
    }

    pub fn duration(&self) -> Duration {
        Duration::from_millis(self.duration_ms)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolvedStream {
    pub url: String,
    pub mime_type: String,
    pub bitrate_kbps: u32,
    pub audio_codec: String,
    pub cache_key: String,
    pub request_headers: HashMap<String, String>,
    pub is_lossless: bool,
    pub bit_depth: u16,
    pub sampling_rate_khz: f32,
    pub artwork_url: String,
    pub album_title: String,
    pub expires_at_ms: Option<i64>,
    pub watchtime_url: String,
}

impl ResolvedStream {
    pub fn is_expired(&self) -> bool {
        let Some(exp_ms) = self.expires_at_ms else {
            return false;
        };
        if exp_ms <= 0 {
            return false;
        }
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        // Drop two minutes before signed URL expiry.
        now_ms >= exp_ms - 120_000
    }

    pub fn quality_badge(&self) -> String {
        AudioQualityTier::short_badge(
            self.is_lossless,
            self.bit_depth,
            self.sampling_rate_khz,
            &self.audio_codec,
        )
    }
}

/// Bounded LRU cache of resolved stream URLs.
pub struct ResolvedStreamCache {
    max_entries: usize,
    entries: HashMap<String, ResolvedStream>,
    order: VecDeque<String>,
}

impl ResolvedStreamCache {
    pub fn new(max_entries: usize) -> Self {
        Self {
            max_entries: max_entries.max(1),
            entries: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    pub fn get(&mut self, key: &str) -> Option<ResolvedStream> {
        let expired = self.entries.get(key).map(|s| s.is_expired()).unwrap_or(false);
        if expired {
            self.entries.remove(key);
            self.order.retain(|k| k != key);
            return None;
        }
        if let Some(stream) = self.entries.get(key).cloned() {
            self.order.retain(|k| k != key);
            self.order.push_back(key.to_string());
            return Some(stream);
        }
        None
    }

    pub fn put(&mut self, key: impl Into<String>, stream: ResolvedStream) {
        let key = key.into();
        if key.is_empty() || stream.url.is_empty() || stream.is_expired() {
            return;
        }
        self.order.retain(|k| k != &key);
        self.entries.insert(key.clone(), stream);
        self.order.push_back(key);
        while self.entries.len() > self.max_entries {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
            }
        }
    }

    pub fn invalidate(&mut self, key: &str) {
        self.entries.remove(key);
        self.order.retain(|k| k != key);
    }

    pub fn invalidate_prefix(&mut self, prefix: &str) {
        self.entries.retain(|k, _| !k.starts_with(prefix));
        self.order.retain(|k| !k.starts_with(prefix));
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MusicVideoStream {
    pub label: String,
    pub height: u32,
    pub bitrate: u32,
    pub url: String,
    pub mime_type: String,
    pub request_headers: HashMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadedTrack {
    pub id: i64,
    pub track_key: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub artwork_url: String,
    pub file_path: String,
    pub file_size_bytes: u64,
    pub format_badge: String,
    pub duration_ms: u64,
    pub bitrate_kbps: u32,
    pub is_lossless: bool,
    pub has_lyrics: bool,
    pub lrc_file_path: String,
    pub downloaded_at_millis: i64,
    pub tag_status: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum NavDestination {
    Home,
    Stats,
    Search,
    LikedSongs,
    Podcasts,
    Playlists,
    Library,
    Jam,
    Settings,
    NowPlaying,
}

impl NavDestination {
    pub const RAIL_LISTEN: [Self; 3] = [Self::Home, Self::Stats, Self::Search];
    pub const RAIL_COLLECTION: [Self; 3] = [Self::LikedSongs, Self::Podcasts, Self::Playlists];
    pub const RAIL_OFFLINE: [Self; 1] = [Self::Library];
    pub const RAIL_SYSTEM: [Self; 2] = [Self::Jam, Self::Settings];

    pub fn label(self) -> &'static str {
        match self {
            Self::Home => "Home",
            Self::Stats => "Stats",
            Self::Search => "Search",
            Self::LikedSongs => "Liked Songs",
            Self::Podcasts => "Podcasts",
            Self::Playlists => "Playlists",
            Self::Library => "Library",
            Self::Jam => "Jam",
            Self::Settings => "Settings",
            Self::NowPlaying => "Now Playing",
        }
    }

    pub fn route(self) -> &'static str {
        match self {
            Self::Home => "/home",
            Self::Stats => "/stats",
            Self::Search => "/search",
            Self::LikedSongs => "/liked",
            Self::Podcasts => "/podcasts",
            Self::Playlists => "/playlists",
            Self::Library => "/library",
            Self::Jam => "/jam",
            Self::Settings => "/settings",
            Self::NowPlaying => "/now",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum SettingsSection {
    #[default]
    General,
    Playback,
    Audio,
    Downloads,
    Library,
    Lyrics,
    Appearance,
    LastFm,
    Integrations,
    Sources,
    Experimental,
    About,
}

impl SettingsSection {
    pub const ALL: [Self; 12] = [
        Self::General,
        Self::Playback,
        Self::Audio,
        Self::Downloads,
        Self::Library,
        Self::Lyrics,
        Self::Appearance,
        Self::LastFm,
        Self::Integrations,
        Self::Sources,
        Self::Experimental,
        Self::About,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Playback => "Playback",
            Self::Audio => "Audio",
            Self::Downloads => "Downloads",
            Self::Library => "Library",
            Self::Lyrics => "Lyrics",
            Self::Appearance => "Appearance",
            Self::LastFm => "Last.fm",
            Self::Integrations => "Integrations",
            Self::Sources => "Sources",
            Self::Experimental => "Experimental",
            Self::About => "About",
        }
    }
}
