pub mod artist_parser;
pub mod database;
pub mod http;
pub mod models;
pub mod noctalia;
pub mod prefs;
pub mod theme;

pub use artist_parser::{
    clean_song_artist, clean_song_title, languages_of, normalize_for_match, primary_artist_name,
    split_artist_credits,
};
pub use database::{
    AlbumStatRow, AppDatabase, ArtistStatRow, GenreStatRow, ListeningPersonality, LocalPlayEntry,
    LocalStatsSummary, PendingListen, PodcastProgressRow, SavedPlaylist, StatsTimeRange,
    StreamCacheEntry, TrackStatRow,
};
pub use http::shared_http_client;
pub use models::{
    AudioQualityTier, DownloadedTrack, MusicVideoStream, NavDestination, PlayableTrack, RepeatMode,
    ResolvedStream, ResolvedStreamCache, SettingsSection,
};
pub use noctalia::{
    NoctaliaLoad, default_noctalia_fallback, detect_noctalia_source, hex_label,
    load_noctalia_palette, load_noctalia_palette_or_default,
};
pub use prefs::{HomeFeedMode, MiniPlayerStyle, NowPlayingStyle, Prefs, ThemeVariant, UiVibe};
pub use theme::{WavePalette, WaveRadius, WaveSpacing};
