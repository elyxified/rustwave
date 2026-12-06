use lastwave_core::PlayableTrack;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum YouTubeEntityKind {
    Artist,
    Album,
    Playlist,
    Mix,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct YouTubeMusicEntity {
    pub kind: YouTubeEntityKind,
    pub name: String,
    pub artist: String,
    pub subtitle: String,
    pub browse_id: String,
    pub playlist_id: String,
    pub artwork_url: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct YtHomeShelf {
    pub title: String,
    pub subtitle: String,
    pub tracks: Vec<PlayableTrack>,
    pub track_cards: Vec<PlayableTrack>,
    pub entities: Vec<YouTubeMusicEntity>,
}

impl YtHomeShelf {
    pub fn is_renderable(&self) -> bool {
        !self.tracks.is_empty() || !self.track_cards.is_empty() || !self.entities.is_empty()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct YouTubeAlbumResult {
    pub browse_id: String,
    pub title: String,
    pub artist: String,
    pub artwork_url: String,
    pub year: String,
    pub tracks: Vec<PlayableTrack>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct YouTubePlaylistResult {
    pub id: String,
    pub title: String,
    pub author: String,
    pub artwork_url: String,
    pub track_count: usize,
    pub tracks: Vec<PlayableTrack>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct YtArtistPage {
    pub browse_id: String,
    pub name: String,
    pub artwork_url: String,
    #[serde(default)]
    pub banner_url: String,
    pub subscribers: String,
    #[serde(default)]
    pub monthly_listeners: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub shuffle_playlist_id: String,
    #[serde(default)]
    pub radio_playlist_id: String,
    pub songs: Vec<PlayableTrack>,
    #[serde(default)]
    pub song_play_counts: Vec<String>,
    #[serde(default)]
    pub albums: Vec<YouTubeMusicEntity>,
    #[serde(default)]
    pub singles: Vec<YouTubeMusicEntity>,
    #[serde(default)]
    pub featured_on: Vec<YouTubeMusicEntity>,
    #[serde(default)]
    pub artist_playlists: Vec<YouTubeMusicEntity>,
    #[serde(default)]
    pub videos: Vec<PlayableTrack>,
    #[serde(default)]
    pub related_artists: Vec<YouTubeMusicEntity>,
    pub shelves: Vec<YtHomeShelf>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SearchResults {
    pub songs: Vec<PlayableTrack>,
    pub entities: Vec<YouTubeMusicEntity>,
}
