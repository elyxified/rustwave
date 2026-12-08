pub mod addons;
pub mod discord_rpc;
pub mod jam;
pub mod jiosaavn;
pub mod lastfm;
pub mod library;
pub mod listenbrainz;
pub mod lyrics;
pub mod mpris;
pub mod playlist_import;
pub mod podcasts;
pub mod spotify_auth;

pub use addons::{AddonClient, AddonQuota};
pub use discord_rpc::{
    DiscordIpcClient, DiscordPresenceHandle, LASTWAVE_DISCORD_APP_ID, LASTWAVE_DISCORD_LOGO,
    RUSTWAVE_DEFAULT_JAM_URL, RUSTWAVE_DISCORD_LOGO, RUSTWAVE_GITHUB_URL,
};
pub use jam::{
    JAM_DEFAULT_SERVER, JAM_MODE_COLLABORATIVE, JAM_MODE_HOST_ONLY, JAM_STATIONS, JamChatLine,
    JamClient, JamPerson, JamPhase, JamRemote, JamReply, JamSnapshot, JamStation, JamTrack,
};
pub use lastfm::LastFmClient;
pub use library::{download_track_to_disk, scan_local_folders};
pub use listenbrainz::{
    LISTENBRAINZ_DEFAULT_SERVER, ListenBrainzClient, ListenBrainzPlaylistSummary,
    ListenBrainzRange, ListenBrainzRecentItem, ListenBrainzStats, ListenBrainzTopArtist,
    ListenBrainzTopRelease, ListenBrainzTopTrack, SubmitOutcome, clean_lb_token,
    normalize_lb_server, user_profile_url,
};
pub use lyrics::{
    LyricLine, LyricLineGroup, LyricStanza, LyricSyllable, LyricsProviderId, LyricsRepository,
    LyricsResult, VocalRole, assemble_stanzas, decrypt_kugou_krc, parse_better_karaoke,
    parse_kugou_krc, parse_lrc, parse_ttml, split_syllable_chars,
};
pub use mpris::spawn_mpris_service;
pub use playlist_import::{
    ImportedPlaylistReport, PlaylistLinkPage, PlaylistLinkRow, PlaylistLinkSource,
    detect_playlist_link, extract_playlist_id, import_playlist_from_link, import_playlist_page,
};
pub use podcasts::{PodcastEpisode, PodcastFeed, fetch_podcast_feed, parse_podcast_rss};
pub use spotify_auth::{
    SpotifyAuth, SpotifyHomeItem, SpotifyHomeSection, SpotifyPlaylistContent,
    SpotifyPlaylistSummary, SpotifySecret, SpotifySessionCheck, SpotifyTrackRow, SpotifyWebApi,
    clean_sp_dc, generate_otp, new_spotify_device_id,
};
