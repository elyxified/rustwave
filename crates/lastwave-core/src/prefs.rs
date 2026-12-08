use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::database::AppDatabase;
use crate::models::AudioQualityTier;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum UiVibe {
    #[default]
    Sleek,
    Glass,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemeVariant {
    #[default]
    Graphite,
    Amoled,
    Pearl,
    Noctalia,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum NowPlayingStyle {
    #[default]
    FullBleed,
    Minimal,
    Immersive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MiniPlayerStyle {
    Classic,
    Compact,
    Card,
    Ambient,
    #[default]
    Lyrics,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum HomeFeedMode {
    #[default]
    Blended,
    Spotify,
    Local,
}

impl HomeFeedMode {
    pub const ALL: &'static [HomeFeedMode] = &[
        HomeFeedMode::Blended,
        HomeFeedMode::Spotify,
        HomeFeedMode::Local,
    ];

    pub fn label(self) -> &'static str {
        match self {
            HomeFeedMode::Blended => "Blended",
            HomeFeedMode::Spotify => "Spotify Home",
            HomeFeedMode::Local => "Local & Mixes",
        }
    }
}

/// Persistent preferences mirroring `LastWave-Desktop` `lw_*` keys.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub lw_lastfm_api_key: String,
    pub lw_lastfm_api_secret: String,
    pub lw_sessionkey: String,
    pub lw_username: String,
    pub lw_guest_mode: bool,

    pub lw_prefer_lossless_streaming: bool,
    pub lw_jiosaavn_enabled: bool,
    pub lw_lossless_quality: i32,
    pub lw_download_quality: i32,
    pub lw_addon_urls: Vec<String>,

    pub lw_close_to_tray: bool,
    pub lw_mini_style: MiniPlayerStyle,
    pub lw_now_playing_style: NowPlayingStyle,
    pub lw_theme_variant: ThemeVariant,
    pub lw_ui_vibe: UiVibe,
    pub lw_ui_scale: f32,

    pub lw_autoplay_similar: bool,
    pub lw_crossfade_enabled: bool,
    pub lw_crossfade_seconds: u32,
    pub lw_automix_enabled: bool,
    pub lw_skip_silence: bool,
    pub lw_replay_gain_enabled: bool,
    pub lw_bit_perfect: bool,
    pub lw_exclusive_output: bool,
    pub lw_audio_device_id: String,

    pub lw_eq_enabled: bool,
    pub lw_eq_preset: String,
    pub lw_eq_bands_db: [f32; 10],
    pub lw_headphone_profile_id: String,
    pub lw_playback_speed: f32,

    pub lw_word_by_word_lyrics: bool,
    pub lw_char_by_char_lyrics: bool,
    pub lw_lyrics_glow: bool,
    pub lw_preferred_lyrics_provider: String,
    pub lw_romanize_lyrics: bool,
    pub lw_translate_lyrics: bool,
    pub lw_translation_target_lang: String,

    pub lw_download_embed_lyrics: bool,
    pub lw_download_dir: String,

    pub lw_dynamic_accent: bool,
    pub lw_wavy_progress_bar: bool,
    pub lw_experimental_canvas_visualizer: bool,
    pub lw_lyrics_offset_ms: i64,
    pub lw_now_playing_lyrics_visible: bool,
    pub lw_animated_artwork: bool,
    pub lw_lyrics_font_scale: f32,
    pub lw_animations_enabled: bool,

    pub lw_rail_width: f32,
    pub lw_right_panel_width: f32,
    pub lw_now_playing_split: f32,
    pub lw_settings_sidebar_width: f32,

    pub lw_window_width: f32,
    pub lw_window_height: f32,
    pub lw_window_x: Option<f32>,
    pub lw_window_y: Option<f32>,

    pub lw_discord_rpc_enabled: bool,
    pub lw_mpris_enabled: bool,
    pub lw_scrobbling_enabled: bool,
    pub lw_verbose_logs: bool,

    pub lw_jam_display_name: String,
    pub lw_jam_server_url: String,

    pub lw_spotify_sp_dc: String,
    pub lw_spotify_otp_secret: String,
    pub lw_spotify_device_id: String,

    pub lw_home_feed_mode: HomeFeedMode,
    pub lw_home_show_quick_picks: bool,
    pub lw_home_include_yt: bool,

    pub lw_lb_token: String,
    pub lw_lb_user: String,
    pub lw_lb_server: String,
    pub lw_lb_scrobbling_enabled: bool,

    pub lw_volume: f32,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            lw_lastfm_api_key: String::new(),
            lw_lastfm_api_secret: String::new(),
            lw_sessionkey: String::new(),
            lw_username: String::new(),
            lw_guest_mode: true,
            lw_prefer_lossless_streaming: true,
            lw_jiosaavn_enabled: true,
            lw_lossless_quality: AudioQualityTier::MaxHiRes.code(),
            lw_download_quality: AudioQualityTier::MaxHiRes.code(),
            lw_addon_urls: Vec::new(),
            lw_close_to_tray: false,
            lw_mini_style: MiniPlayerStyle::Lyrics,
            lw_now_playing_style: NowPlayingStyle::FullBleed,
            lw_theme_variant: ThemeVariant::Graphite,
            lw_ui_vibe: UiVibe::Sleek,
            lw_ui_scale: 1.0,
            lw_autoplay_similar: true,
            lw_crossfade_enabled: false,
            lw_crossfade_seconds: 5,
            lw_automix_enabled: false,
            lw_skip_silence: false,
            lw_replay_gain_enabled: true,
            lw_bit_perfect: false,
            lw_exclusive_output: false,
            lw_audio_device_id: String::new(),
            lw_eq_enabled: false,
            lw_eq_preset: "Default".to_string(),
            lw_eq_bands_db: [0.0; 10],
            lw_headphone_profile_id: "off".to_string(),
            lw_playback_speed: 1.0,
            lw_word_by_word_lyrics: true,
            lw_char_by_char_lyrics: true,
            lw_lyrics_glow: true,
            lw_preferred_lyrics_provider: "auto".to_string(),
            lw_romanize_lyrics: false,
            lw_translate_lyrics: false,
            lw_translation_target_lang: "en".to_string(),
            lw_download_embed_lyrics: true,
            lw_download_dir: AppDatabase::default_data_dir()
                .join("downloads")
                .to_string_lossy()
                .to_string(),
            lw_dynamic_accent: true,
            lw_wavy_progress_bar: true,
            lw_experimental_canvas_visualizer: true,
            lw_lyrics_offset_ms: 0,
            lw_now_playing_lyrics_visible: true,
            lw_animated_artwork: true,
            lw_lyrics_font_scale: 1.0,
            lw_animations_enabled: true,
            lw_rail_width: 210.0,
            lw_right_panel_width: 360.0,
            lw_now_playing_split: 0.44,
            lw_settings_sidebar_width: 215.0,
            lw_window_width: 1320.0,
            lw_window_height: 840.0,
            lw_window_x: None,
            lw_window_y: None,
            lw_discord_rpc_enabled: true,
            lw_mpris_enabled: true,
            lw_scrobbling_enabled: true,
            lw_verbose_logs: false,
            lw_jam_display_name: String::new(),
            lw_jam_server_url: String::new(),
            lw_spotify_sp_dc: String::new(),
            lw_spotify_otp_secret: String::new(),
            lw_spotify_device_id: String::new(),
            lw_home_feed_mode: HomeFeedMode::Blended,
            lw_home_show_quick_picks: true,
            lw_home_include_yt: false,
            lw_lb_token: String::new(),
            lw_lb_user: String::new(),
            lw_lb_server: String::new(),
            lw_lb_scrobbling_enabled: true,
            lw_volume: 0.85,
        }
    }
}

impl Prefs {
    pub fn default_path() -> PathBuf {
        AppDatabase::default_data_dir().join("preferences.json")
    }

    pub fn load_default() -> Self {
        Self::load_from(&Self::default_path())
    }

    pub fn load_from(path: &Path) -> Self {
        let Ok(raw) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        match serde_json::from_str::<Self>(&raw) {
            Ok(p) => p,
            Err(_) => {
                // Quarantine corrupt prefs file just like Dart Prefs.load()
                let corrupt = path.with_extension("json.corrupt");
                let _ = std::fs::rename(path, corrupt);
                Self::default()
            }
        }
    }

    pub fn save_default(&self) -> Result<()> {
        self.save_to(&Self::default_path())
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("json.tmp");
        let data = serde_json::to_string_pretty(self)?;
        std::fs::write(&tmp, data)?;
        std::fs::rename(tmp, path)?;
        Ok(())
    }

    pub fn is_lastfm_configured(&self) -> bool {
        !self.lw_lastfm_api_key.is_empty() && !self.lw_lastfm_api_secret.is_empty()
    }

    pub fn is_authenticated(&self) -> bool {
        !self.lw_username.is_empty() && !self.lw_sessionkey.is_empty()
    }

    pub fn is_spotify_connected(&self) -> bool {
        !self.lw_spotify_sp_dc.trim().is_empty()
    }

    pub fn is_listenbrainz_connected(&self) -> bool {
        !self.lw_lb_token.trim().is_empty()
    }

    pub fn lossless_tier(&self) -> AudioQualityTier {
        AudioQualityTier::from_code(self.lw_lossless_quality)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_vibe_defaults_to_sleek_and_roundtrips() {
        let mut prefs = Prefs::default();
        assert_eq!(prefs.lw_ui_vibe, UiVibe::Sleek);

        prefs.lw_ui_vibe = UiVibe::Glass;
        let json = serde_json::to_string(&prefs).unwrap();
        let parsed: Prefs = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.lw_ui_vibe, UiVibe::Glass);

        // Missing field in older config files must deserialize cleanly to Sleek.
        let legacy: Prefs = serde_json::from_str("{}").unwrap();
        assert_eq!(legacy.lw_ui_vibe, UiVibe::Sleek);
        assert!(legacy.lw_lb_scrobbling_enabled);
        assert!(!legacy.is_listenbrainz_connected());
    }
}
