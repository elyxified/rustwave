pub mod api;
pub mod clients;
pub mod matcher;
pub mod models;

pub use api::{InnerTubeClient, InnerTubeError};
pub use clients::PlayerClient;
pub use matcher::{is_disallowed_music_title, is_radio_duplicate, score_track_candidate};
pub use models::{
    SearchResults, YouTubeAlbumResult, YouTubeEntityKind, YouTubeMusicEntity,
    YouTubePlaylistResult, YtArtistPage, YtHomeShelf,
};
