use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use iced::widget::{canvas, image as iced_image, scrollable, text_input};
use iced::{Point, Size, Subscription, Task};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use lastwave_audio::{
    AudioEngine, DacDevice, EQ_MAX_GAIN_DB, EqualizerPresets, PlaybackSnapshot,
    enumerate_output_devices,
};
use lastwave_core::{
    AppDatabase, AudioQualityTier, DownloadedTrack, HomeFeedMode, MiniPlayerStyle, NavDestination,
    NoctaliaLoad, NowPlayingStyle, PlayableTrack, Prefs, SettingsSection, ThemeVariant, UiVibe,
    WavePalette, default_noctalia_fallback, detect_noctalia_source, load_noctalia_palette,
    primary_artist_name, shared_http_client,
};
use lastwave_core::database::{
    LocalPlayEntry, LocalStatsSummary, SavedPlaylist, StatsTimeRange,
};
use lastwave_innertube::{
    InnerTubeClient, InnerTubeError, SearchResults, YouTubeAlbumResult, YouTubeEntityKind,
    YouTubeMusicEntity, YouTubePlaylistResult, YtArtistPage, YtHomeShelf,
    is_disallowed_music_title, is_radio_duplicate,
};
use lastwave_services::{
    AddonClient, DiscordPresenceHandle, ImportedPlaylistReport, JAM_DEFAULT_SERVER,
    JAM_MODE_COLLABORATIVE, JamClient, JamPhase, JamRemote, JamSnapshot, JamTrack, LastFmClient,
    ListenBrainzClient, ListenBrainzPlaylistSummary, ListenBrainzRange, ListenBrainzStats,
    LyricStanza, LyricsProviderId, LyricsRepository, LyricsResult, PodcastFeed, SpotifyAuth,
    SpotifyHomeItem, SpotifyHomeSection, SpotifyPlaylistSummary, SpotifySessionCheck,
    SpotifyWebApi, SubmitOutcome, assemble_stanzas, clean_lb_token, clean_sp_dc,
    download_track_to_disk, fetch_podcast_feed, import_playlist_from_link, jiosaavn,
    new_spotify_device_id, normalize_lb_server, scan_local_folders, spawn_mpris_service,
};
use lastwave_services::mpris::MprisCommand;

use crate::theme::UiColors;

mod icons;
mod settings_view;
mod theme;
mod views;

pub(crate) type TrackQueue = Arc<Vec<PlayableTrack>>;

pub(crate) fn empty_track_queue() -> TrackQueue {
    static EMPTY: OnceLock<TrackQueue> = OnceLock::new();
    Arc::clone(EMPTY.get_or_init(|| Arc::new(Vec::new())))
}

fn build_snap_queue(snap: &PlaybackSnapshot) -> TrackQueue {
    if !snap.queue.is_empty() {
        Arc::new(snap.queue.clone())
    } else if let Some(cur) = &snap.current {
        Arc::new(vec![cur.clone()])
    } else {
        empty_track_queue()
    }
}

fn build_downloaded_queue(downloaded: &[DownloadedTrack]) -> TrackQueue {
    if downloaded.is_empty() {
        return empty_track_queue();
    }
    Arc::new(
        downloaded
            .iter()
            .map(|d| PlayableTrack {
                title: d.title.clone(),
                artist: d.artist.clone(),
                album: d.album.clone(),
                artwork_url: d.artwork_url.clone(),
                video_id: String::new(),
                playback_url: d.file_path.clone(),
                playback_mime_type: String::new(),
                duration_ms: d.duration_ms,
                album_browse_id: String::new(),
            })
            .collect(),
    )
}

fn build_podcast_queues(feeds: &[PodcastFeed]) -> Vec<TrackQueue> {
    feeds
        .iter()
        .map(|feed| {
            Arc::new(
                feed.episodes
                    .iter()
                    .take(15)
                    .map(|ep| PlayableTrack {
                        title: ep.title.clone(),
                        artist: feed.title.clone(),
                        album: "Podcast".into(),
                        artwork_url: feed.artwork_url.clone(),
                        video_id: String::new(),
                        playback_url: ep.audio_url.clone(),
                        playback_mime_type: "audio/mpeg".into(),
                        duration_ms: 0,
                        album_browse_id: String::new(),
                    })
                    .collect(),
            )
        })
        .collect()
}

fn build_saved_playlist_queues(playlists: &[SavedPlaylist]) -> HashMap<i64, TrackQueue> {
    playlists
        .iter()
        .map(|pl| (pl.id, Arc::new(pl.tracks.clone())))
        .collect()
}

static ACTIVE_POINTER_DRAG: AtomicBool = AtomicBool::new(false);
static LAST_CURSOR_BITS: AtomicU64 = AtomicU64::new(0);

fn store_cursor_pos(pos: Point) {
    let packed = ((pos.x.to_bits() as u64) << 32) | (pos.y.to_bits() as u64);
    LAST_CURSOR_BITS.store(packed, Ordering::Relaxed);
}

fn load_cursor_pos() -> Point {
    let packed = LAST_CURSOR_BITS.load(Ordering::Relaxed);
    if packed == 0 {
        return Point::new(200.0, 200.0);
    }
    Point::new(
        f32::from_bits((packed >> 32) as u32),
        f32::from_bits(packed as u32),
    )
}

static MPRIS_SHARED_RX: LazyLock<Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<MprisCommand>>>> =
    LazyLock::new(|| Mutex::new(None));

fn mpris_command_stream() -> impl iced::futures::Stream<Item = MprisCommand> {
    iced::stream::channel(16, |mut tx| async move {
        use iced::futures::SinkExt;
        let rx_opt = MPRIS_SHARED_RX.lock().take();
        if let Some(mut rx) = rx_opt {
            while let Some(cmd) = rx.recv().await {
                if tx.send(cmd).await.is_err() {
                    break;
                }
            }
        } else {
            std::future::pending::<()>().await;
        }
    })
}

/// Watches the active Noctalia color file off the UI thread and only notifies
/// the app when its path or modification time changes (zero idle redraws).
fn noctalia_watch_stream() -> impl iced::futures::Stream<Item = ()> {
    iced::stream::channel(2, |mut tx| async move {
        use iced::futures::SinkExt;
        let mut last = detect_noctalia_source();
        loop {
            tokio::time::sleep(Duration::from_secs(3)).await;
            let cur = detect_noctalia_source();
            if cur != last {
                last = cur;
                if tx.send(()).await.is_err() {
                    break;
                }
            }
        }
    })
}

const APP_ICON_PNG: &[u8] = include_bytes!("../../../assets/icons/rustwave-64.png");
const SPACE_GROTESK_TTF: &[u8] = include_bytes!("../../../assets/fonts/SpaceGrotesk.ttf");

struct LeanTokioExecutor(tokio::runtime::Runtime);

impl iced::Executor for LeanTokioExecutor {
    fn new() -> Result<Self, std::io::Error> {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .max_blocking_threads(2)
            .thread_keep_alive(Duration::from_secs(3))
            .thread_stack_size(512 * 1024)
            .thread_name("rw-io")
            .enable_all()
            .build()
            .map(Self)
    }

    fn spawn(&self, future: impl std::future::Future<Output = ()> + Send + 'static) {
        let _ = self.0.spawn(future);
    }

    fn enter<R>(&self, f: impl FnOnce() -> R) -> R {
        let _guard = self.0.enter();
        f()
    }
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn tune_glibc_arenas() {
    unsafe extern "C" {
        fn mallopt(param: i32, value: i32) -> i32;
    }
    // M_MMAP_THRESHOLD = -3: keep allocations >= 32 KiB on direct mmap/munmap and disable
    // glibc's dynamic mmap threshold scaling (which otherwise rises to 32 MiB and retains
    // freed 4-16 MiB audio/image buffers in RSS). M_TRIM_THRESHOLD = -4; M_ARENA_MAX = -8.
    // Single arena keeps malloc_trim effective without multi-MiB per-thread subheaps.
    unsafe {
        let _ = mallopt(-3, 32 * 1024);
        let _ = mallopt(-4, 32 * 1024);
        let _ = mallopt(-8, 1);
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn tune_glibc_arenas() {}

#[cfg(feature = "mimalloc")]
system_mimalloc::use_mimalloc!();

#[cfg(all(target_os = "linux", target_env = "gnu", not(feature = "mimalloc")))]
fn trim_glibc_heap() {
    unsafe extern "C" {
        fn malloc_trim(pad: usize) -> i32;
    }
    unsafe {
        let _ = malloc_trim(0);
    }
}

#[cfg(feature = "mimalloc")]
fn trim_glibc_heap() {
    unsafe extern "C" {
        fn mi_collect(force: bool);
    }
    unsafe {
        mi_collect(true);
    }
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        unsafe extern "C" {
            fn malloc_trim(pad: usize) -> i32;
        }
        unsafe {
            let _ = malloc_trim(0);
        }
    }
}

#[cfg(not(any(all(target_os = "linux", target_env = "gnu"), feature = "mimalloc")))]
fn trim_glibc_heap() {}

/// Prunes hundreds of unused/archaic system script fonts from `cosmic_text`'s `fontdb`
/// so `Shaping::Advanced` never maps ~60 MB of `.ttf`/`.otf` files and parses ~40 MB of
/// fallback font tables on rare Unicode glyphs in search results.
fn prune_system_fonts() {
    let Ok(mut fs) = iced::advanced::graphics::text::font_system().write() else {
        return;
    };
    let raw = fs.raw();
    let sans_default = raw
        .db()
        .family_name(&iced::advanced::graphics::text::cosmic_text::fontdb::Family::SansSerif)
        .to_ascii_lowercase();
    let mono_default = raw
        .db()
        .family_name(&iced::advanced::graphics::text::cosmic_text::fontdb::Family::Monospace)
        .to_ascii_lowercase();

    let to_remove: Vec<_> = raw
        .db()
        .faces()
        .filter_map(|face| {
            let is_binary = matches!(
                face.source,
                iced::advanced::graphics::text::cosmic_text::fontdb::Source::Binary(_)
            );
            if is_binary {
                return None;
            }
            let keep_family = face.families.iter().any(|(fam, _)| {
                let lower = fam.to_ascii_lowercase();
                lower == sans_default
                    || lower == mono_default
                    || is_essential_font_family(&lower)
            });
            let normal_style = matches!(
                face.style,
                iced::advanced::graphics::text::cosmic_text::Style::Normal
            );
            let main_weight = face.weight.0 == 400 || face.weight.0 == 700;
            if keep_family && normal_style && main_weight {
                None
            } else {
                Some(face.id)
            }
        })
        .collect();

    if !to_remove.is_empty() {
        let db = raw.db_mut();
        for id in to_remove {
            db.remove_face(id);
        }
    }
}

fn is_essential_font_family(lower: &str) -> bool {
    if lower.starts_with("iced-icons")
        || lower.starts_with("space grotesk")
        || lower.starts_with("fira")
        || lower.starts_with("adwaita sans")
        || lower.starts_with("inter")
        || lower.starts_with("roboto")
        || lower.starts_with("cantarell")
        || lower.starts_with("ubuntu")
        || lower.starts_with("dejavu sans")
        || lower.starts_with("liberation sans")
        || lower.starts_with("segoe")
        || lower.starts_with("sf ")
        || lower.starts_with("system-ui")
    {
        return true;
    }
    let canonical = lower.strip_suffix(" ui").unwrap_or(lower);
    matches!(
        canonical,
        "noto sans"
            | "noto sans mono"
            | "noto sans symbols"
            | "noto sans symbols 2"
            | "noto sans arabic"
            | "noto sans devanagari"
            | "noto sans bengali"
            | "noto sans gujarati"
            | "noto sans gurmukhi"
            | "noto sans tamil"
            | "noto sans telugu"
            | "noto sans kannada"
            | "noto sans malayalam"
            | "noto sans thai"
            | "noto sans hebrew"
            | "noto sans cjk jp"
            | "noto sans cjk kr"
            | "noto sans cjk sc"
            | "noto sans cjk tc"
            | "noto sans jp"
            | "noto sans kr"
            | "noto sans sc"
            | "noto sans tc"
    )
}

fn is_hw_vulkan_icd_name(file_name: &str) -> bool {
    let lower = file_name.to_ascii_lowercase();
    lower.ends_with(".json")
        && !lower.contains("lvp")
        && !lower.contains("lavapipe")
        && !lower.contains("swiftshader")
}

#[cfg(target_os = "linux")]
fn has_hardware_vulkan_icd() -> bool {
    let has_dri_render = std::fs::read_dir("/dev/dri")
        .ok()
        .map(|it| {
            it.flatten().any(|e| {
                e.file_name()
                    .to_str()
                    .is_some_and(|n| n.starts_with("renderD"))
            })
        })
        .unwrap_or(false);
    if !has_dri_render {
        return false;
    }
    for dir in [
        "/usr/share/vulkan/icd.d",
        "/etc/vulkan/icd.d",
        "/usr/local/share/vulkan/icd.d",
        "/run/opengl-driver/share/vulkan/icd.d",
    ] {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for e in entries.flatten() {
            if is_hw_vulkan_icd_name(&e.file_name().to_string_lossy()) {
                return true;
            }
        }
    }
    false
}

fn launch_app() -> iced::Result {
    let saved_prefs = Prefs::load_default();
    let init_w = saved_prefs.lw_window_width.clamp(920.0, 7680.0);
    let init_h = saved_prefs.lw_window_height.clamp(620.0, 4320.0);
    let init_pos = match (saved_prefs.lw_window_x, saved_prefs.lw_window_y) {
        (Some(x), Some(y))
            if x.is_finite()
                && y.is_finite()
                && (-4000.0..=12000.0).contains(&x)
                && (-4000.0..=12000.0).contains(&y) =>
        {
            iced::window::Position::Specific(Point::new(x, y))
        }
        _ => iced::window::Position::Default,
    };

    let icon = image::load_from_memory(APP_ICON_PNG).ok().and_then(|img| {
        let rgba = img.to_rgba8();
        let (w, h) = (rgba.width(), rgba.height());
        iced::window::icon::from_rgba(rgba.into_raw(), w, h).ok()
    });
    #[cfg(target_os = "linux")]
    let platform_specific = iced::window::settings::PlatformSpecific {
        application_id: "rustwave".to_string(),
        ..Default::default()
    };
    #[cfg(not(target_os = "linux"))]
    let platform_specific = iced::window::settings::PlatformSpecific::default();

    iced::application("RustWave", LastWaveApp::update, LastWaveApp::view)
        .font(SPACE_GROTESK_TTF)
        .default_font(iced::Font::with_name("Space Grotesk"))
        .executor::<LeanTokioExecutor>()
        .subscription(LastWaveApp::subscription)
        .theme(LastWaveApp::theme)
        .scale_factor(LastWaveApp::scale_factor)
        .window(iced::window::Settings {
            size: Size::new(init_w, init_h),
            position: init_pos,
            min_size: Some(Size::new(920.0, 620.0)),
            icon,
            exit_on_close_request: false,
            platform_specific,
            ..Default::default()
        })
        .run_with(LastWaveApp::new)
}

fn main() -> iced::Result {
    tune_glibc_arenas();
    tracing_subscriber::fmt()
        .with_env_filter("rustwave=info,lastwave=info,warn")
        .init();

    #[cfg(target_os = "linux")]
    let auto_vulkan = {
        let explicit = std::env::var_os("WGPU_BACKEND").is_some()
            || std::env::var_os("ICED_BACKEND").is_some();
        if std::env::var_os("WGPU_POWER_PREFERENCE").is_none() {
            // Single-thread startup before executor/wgpu initialization.
            unsafe {
                std::env::set_var("WGPU_POWER_PREFERENCE", "low");
            }
        }
        if !explicit && has_hardware_vulkan_icd() {
            // Selecting Vulkan directly avoids probing GLES (libgallium + libLLVM, ~110 MB RSS).
            unsafe {
                std::env::set_var("WGPU_BACKEND", "vulkan");
            }
            true
        } else {
            false
        }
    };
    #[cfg(not(target_os = "linux"))]
    let auto_vulkan = false;

    let res = launch_app();
    #[cfg(target_os = "linux")]
    if res.is_err() && auto_vulkan {
        unsafe {
            std::env::remove_var("WGPU_BACKEND");
        }
        return launch_app();
    }
    res
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SearchFilter {
    All,
    Songs,
    Albums,
    Artists,
    Playlists,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArtistDiscographyTab {
    PopularReleases,
    Albums,
    SinglesAndEps,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StatsTab {
    Overview,
    Tracks,
    Artists,
    Albums,
    Genres,
    History,
}

impl StatsTab {
    pub(crate) const ALL: [Self; 6] = [
        Self::Overview,
        Self::Tracks,
        Self::Artists,
        Self::Albums,
        Self::Genres,
        Self::History,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Tracks => "Top Tracks",
            Self::Artists => "Top Artists",
            Self::Albums => "Top Albums",
            Self::Genres => "Genres",
            Self::History => "History",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StatsSort {
    Plays,
    Time,
    Recent,
    AZ,
}

impl StatsSort {
    pub(crate) const ALL: [Self; 4] = [Self::Plays, Self::Time, Self::Recent, Self::AZ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Plays => "Plays",
            Self::Time => "Time",
            Self::Recent => "Recent",
            Self::AZ => "A–Z",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RowTrackAction {
    Like,
    Download,
}

#[derive(Debug, Clone)]
pub(crate) enum DetailView {
    None,
    Album(YouTubeAlbumResult),
    Artist(YtArtistPage),
    Playlist(YouTubePlaylistResult),
    SavedPlaylist(i64),
}

/// Lightweight navigation history route key (Spotifast-style) so Back/Forward stacks
/// never retain dozens of cloned Artist/Album/Playlist payloads in RAM.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DetailTarget {
    None,
    Album(String),
    Artist(String),
    Playlist(String),
    SavedPlaylist(i64),
}

impl DetailTarget {
    fn from_detail(detail: &DetailView) -> Self {
        match detail {
            DetailView::None => Self::None,
            DetailView::Album(a) => Self::Album(a.browse_id.clone()),
            DetailView::Artist(a) => Self::Artist(a.browse_id.clone()),
            DetailView::Playlist(p) => Self::Playlist(p.id.clone()),
            DetailView::SavedPlaylist(id) => Self::SavedPlaylist(*id),
        }
    }

    fn matches(&self, detail: &DetailView) -> bool {
        match (self, detail) {
            (Self::None, DetailView::None) => true,
            (Self::Album(x), DetailView::Album(y)) => x == &y.browse_id,
            (Self::Artist(x), DetailView::Artist(y)) => x == &y.browse_id,
            (Self::Playlist(x), DetailView::Playlist(y)) => x == &y.id,
            (Self::SavedPlaylist(x), DetailView::SavedPlaylist(y)) => x == y,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum RightPanelKind {
    None,
    Queue,
    Equalizer,
    Lyrics,
    FormatDetails,
    Canvas,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LibraryFolderFilter {
    All,
    Downloaded,
    ImportedPlaylists,
    LocalFiles,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
struct PersistedSessionState {
    nav: NavDestination,
    right_panel: RightPanelKind,
    settings_section: SettingsSection,
    rail_expanded: bool,
    queue: Vec<PlayableTrack>,
    queue_index: usize,
    position_ms: u64,
    duration_ms: u64,
}

impl Default for PersistedSessionState {
    fn default() -> Self {
        Self {
            nav: NavDestination::Home,
            right_panel: RightPanelKind::None,
            settings_section: SettingsSection::General,
            rail_expanded: true,
            queue: Vec::new(),
            queue_index: 0,
            position_ms: 0,
            duration_ms: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResizeTarget {
    LeftRail,
    RightPanel,
    NowPlayingSplit,
    SettingsSidebar,
}

#[derive(Debug, Clone)]
pub(crate) struct TrackContextMenu {
    pub track: PlayableTrack,
    pub queue: TrackQueue,
    pub index: usize,
    pub position: Point,
    pub playlist_sublist_open: bool,
}

#[derive(Debug, Clone)]
pub(crate) enum ArtworkPayload {
    Rgba(u32, u32, Vec<u8>),
    Bytes(Vec<u8>),
}

#[derive(Debug, Clone)]
pub(crate) enum Message {
    Tick,
    MprisCmd(MprisCommand),
    CursorMoved(Point),
    WindowMoved(Point),
    WindowResized(Size),
    CloseRequested,
    StartResize(ResizeTarget),
    EndResize,
    LyricsPointerPressed,
    NowPlayingLyricsScrolled(scrollable::Viewport),
    SideLyricsScrolled(scrollable::Viewport),
    TrackListScrolled(scrollable::Viewport),
    ResyncLyrics,
    SeekLyricLine(f32),
    Navigate(NavDestination),
    NavBack,
    NavForward,
    ToggleRail,
    ToggleQueue,
    ToggleEqualizer,
    ToggleLyrics,
    ToggleFormatDetails,
    ToggleCanvas,
    ToggleCommandPalette,
    CommandQueryChanged(String),
    DismissBanner,

    HomeLoaded(Result<Vec<YtHomeShelf>, String>),
    SpotifyHomeLoaded(Result<Vec<SpotifyHomeSection>, String>),
    OpenSpotifyHomeItem(SpotifyHomeItem),
    SelectHomeFeedMode(HomeFeedMode),
    ToggleHomeQuickPicks,
    ToggleHomeIncludeYt,
    RefreshHome,
    OpenSpotifyIntegrations,
    SearchInputChanged(String),
    TopSearchInputChanged(String),
    TopSearchSubmitted,
    FocusTopSearch,
    SearchFilterChanged(SearchFilter),
    SubmitSearch,
    ClearSearchQuery,
    ClearSearchHistory,
    SearchCompleted(u64, Result<SearchResults, String>),
    OpenEntity(YouTubeMusicEntity),
    AlbumLoaded(Result<YouTubeAlbumResult, String>),
    ArtistLoaded(Result<YtArtistPage, String>),
    HistoryDetailRestored(NavDestination, Result<DetailView, String>),
    ArtistDirectFallback(String),
    AlbumDirectFallback(String),
    ArtistBannerLoaded(String, Option<iced_image::Handle>),
    SetArtistDiscographyTab(ArtistDiscographyTab),
    ToggleArtistDiscographyExpanded,
    CycleArtistPopularLimit,
    PlayArtistAll(bool),
    StartArtistRadio,
    PlayArtistLiked,
    ToggleFollowArtist,
    PlaylistLoaded(Result<YouTubePlaylistResult, String>),
    BackFromDetail,

    PlayTrack(TrackQueue, usize),
    QueueRowAction(RowTrackAction, TrackQueue, usize),
    PlayNext(PlayableTrack),
    QueueTrack(PlayableTrack),
    StartSongStation(PlayableTrack),
    StationLoaded(String, Result<Vec<PlayableTrack>, String>),
    ToggleLike(PlayableTrack),
    OpenTrackMenu(TrackQueue, usize),
    CloseTrackMenu,
    ToggleContextPlaylistSublist,
    AddTrackToPlaylist(i64, PlayableTrack),
    GoToAlbumOfTrack(PlayableTrack),
    GoToArtistOfTrack(PlayableTrack),
    ExcludeTrack(PlayableTrack),
    RemoveExclusion(String),

    StreamResolved(PlayableTrack, Result<lastwave_core::ResolvedStream, String>),
    TogglePlayPause,
    NextTrack,
    PrevTrack,
    SeekChanged(f32),
    SeekDeltaSecs(i64),
    VolumeChanged(f32),
    VolumeDelta(f32),
    ToggleMute,
    ToggleShuffle,
    CycleRepeat,
    LikeCurrentTrack,
    ToggleNowPlaying,
    JumpQueue(usize),
    RemoveQueue(usize),
    ToggleQueueLock,
    ClearQueue,
    UndoClearQueue,
    QueueFilterChanged(String),
    SaveQueueAsPlaylist,
    ShufflePlayQueue(TrackQueue),
    QueueAllTracks(TrackQueue),
    SelectLibraryFilter(LibraryFolderFilter),
    RadioLoaded(String, Result<Vec<PlayableTrack>, String>),

    LyricsLoaded(String, Result<LyricsResult, String>),
    SelectLyricsProvider(LyricsProviderId),
    RetryLyricsAnotherSource,
    AdjustLyricsOffsetMs(i64),
    ToggleNowPlayingLyricsVisible,
    ToggleLyricsGlow,
    ToggleAnimationsEnabled,
    CycleLyricsTextSize,
    ToggleNowPlayingMenu,
    CloseNowPlayingMenu,
    ToggleWindowFullscreen,
    ArtworkLoaded(String, Option<ArtworkPayload>),
    HeroArtworkLoaded(String, Option<ArtworkPayload>),

    ToggleEqEnabled,
    SelectEqPreset(String),
    EqBandChanged(usize, f32),
    SelectHeadphoneProfile(String),

    SelectSettingsSection(SettingsSection),
    SettingsSearchChanged(String),
    ToggleCloseToTray,
    ToggleVerboseLogging,
    ExportBackup,
    ImportBackup,
    ClearCachedData,
    ToggleCrossfade,
    CrossfadeSecondsChanged(u32),
    ToggleAutomix,
    ToggleSkipSilence,
    ToggleReplayGain,
    PlaybackSpeedChanged(f32),
    SelectQualityTier(AudioQualityTier),
    SelectDownloadQuality(AudioQualityTier),
    DownloadDirChanged(String),
    ToggleDownloadEmbedLyrics,
    TogglePreferLossless,
    ToggleJioSaavn,
    ToggleBitPerfect,
    ToggleExclusiveOutput,
    SelectOutputDevice(String),
    RefreshDevices,
    ToggleWordByWordLyrics,
    ToggleCharByCharLyrics,
    SelectDefaultLyricsProvider(LyricsProviderId),
    ToggleRomanizeLyrics,
    ToggleTranslateLyrics,
    TranslationLangChanged(String),
    SelectTheme(ThemeVariant),
    SelectUiVibe(UiVibe),
    ToggleDynamicAccent,
    ToggleWavyProgressBar,
    SelectNowPlayingStyle(NowPlayingStyle),
    SelectMiniPlayerStyle(MiniPlayerStyle),
    UiScaleChanged(f32),
    ToggleDiscordRpc,
    ToggleMpris,
    ToggleAutoplay,
    ToggleScrobbling,
    DisconnectLastFm,
    ToggleExperimentalCanvas,
    NoctaliaAutoReload,

    NewPlaylistTitleChanged(String),
    CreatePlaylist,
    DeletePlaylist(i64),
    OpenSavedPlaylist(i64),
    AddTrackToFirstPlaylist(PlayableTrack),
    PlaylistImportUrlChanged(String),
    ImportPlaylistFromLink,
    PlaylistImported(Result<ImportedPlaylistReport, String>),

    LocalFolderInputChanged(String),
    AddLocalFolder,
    ScanLocalLibrary,
    DownloadTrack(PlayableTrack),
    DownloadCompleted(Result<DownloadedTrack, String>),

    PodcastUrlChanged(String),
    FetchPodcast,
    PodcastFetched(Result<PodcastFeed, String>),

    LastFmKeyChanged(String),
    LastFmSecretChanged(String),
    SaveLastFmKeys,
    AddonUrlInputChanged(String),
    AddAddonUrl,
    RemoveAddonUrl(String),
    JamRoomInputChanged(String),
    JamNameChanged(String),
    JamServerChanged(String),
    JamToggleCollaborative,
    JamToggleAllowBrowser,
    JamCreateRoom,
    JamJoinRoom(String),
    JamLeaveRoom,
    JamChatInputChanged(String),
    JamSendChat,
    JamSetReply(Option<(String, String, String)>),
    JamGrantHost(String),
    JamRevokeHost(String),
    JamTransferAdmin(String),
    JamToggleWebGuests,
    JamCopyInvite,
    JamClearNotice,
    JamRefreshCounts,
    JamCountsLoaded(HashMap<String, usize>),
    JamTrackMatched(PlayableTrack, u64, bool),
    QueueRowPressed(usize, usize),
    ReloadNoctaliaTheme,
    OpenSettingsSection(SettingsSection),
    SpotifySpDcInputChanged(String),
    ConnectSpotifySpDc,
    SpotifyConnected(String, SpotifySessionCheck, Option<String>),
    DisconnectSpotify,
    LoadSpotifyPlaylists,
    SpotifyPlaylistsLoaded(Result<Vec<SpotifyPlaylistSummary>, String>),
    ImportSpotifyPlaylist(String, String),
    ListenBrainzTokenInputChanged(String),
    ListenBrainzServerInputChanged(String),
    ToggleListenBrainzScrobbling,
    ConnectListenBrainz,
    ListenBrainzConnected(String, String, Result<String, String>),
    DisconnectListenBrainz,
    FlushListenBrainzQueue,
    ListenBrainzQueueFlushed(usize, usize),
    ListenBrainzScrobbleResult(String, String, String, u64, i64, SubmitOutcome),
    LoadListenBrainzStats,
    SelectListenBrainzRange(ListenBrainzRange),
    ListenBrainzStatsLoaded(Result<ListenBrainzStats, String>),
    LoadListenBrainzPlaylists,
    ListenBrainzPlaylistsLoaded(Result<Vec<ListenBrainzPlaylistSummary>, String>),
    ImportListenBrainzPlaylist(String, String),
    ListenBrainzPlaylistImported(Result<(String, usize), String>),
    PlayTrackDirect(PlayableTrack),
    SelectStatsRange(StatsTimeRange),
    RefreshStats,
    SelectStatsTab(StatsTab),
    SetStatsSort(StatsSort),
    StatsSearchChanged(String),
    ToggleStatsActivityMetric,
    SelectStatsDay(Option<String>),
    PlayStatsTrack {
        title: String,
        artist: String,
        album: String,
        artwork_url: String,
        video_id: String,
    },
    OpenStatsArtist(String),
    OpenStatsAlbum {
        album: String,
        artist: String,
    },
    PlayStatsGenre(String),
    LocalTracksLoaded(Vec<PlayableTrack>),
    OutputDevicesLoaded(Vec<DacDevice>),
    PickPlaylistCover(i64),
    ClearPlaylistCover(i64),
    PickTrackCover(PlayableTrack),
    ClearTrackCover(PlayableTrack),
    CustomPlaylistCoverSaved(i64, Result<Option<String>, String>),
    CustomTrackCoverSaved(String, Result<Option<String>, String>),
}

pub(crate) struct LastWaveApp {
    pub db: AppDatabase,
    pub prefs: Prefs,
    pub audio: AudioEngine,
    pub innertube: InnerTubeClient,
    pub lyrics_repo: LyricsRepository,
    pub mpris_sub_gen: u64,

    pub snap: PlaybackSnapshot,
    pub snap_queue: TrackQueue,
    pub snap_queue_version: u64,
    pub nav: NavDestination,
    pub detail: DetailView,
    pub detail_queue: TrackQueue,
    pub artist_video_queue: TrackQueue,
    pub artist_banner: Option<(String, iced_image::Handle)>,
    pub artist_discography_tab: ArtistDiscographyTab,
    pub artist_discography_expanded: bool,
    pub artist_popular_limit: usize,
    pub followed_artists: HashMap<String, YouTubeMusicEntity>,
    pub track_scroll_id: scrollable::Id,
    pub track_scroll_y: f32,
    pub track_view_h: f32,
    pub nav_back: Vec<(NavDestination, DetailTarget)>,
    pub nav_forward: Vec<(NavDestination, DetailTarget)>,
    pub recent_detail_cache: VecDeque<DetailView>,
    pub rail_expanded: bool,
    pub right_panel: RightPanelKind,
    pub resizing: Option<ResizeTarget>,
    pub window_size: Size,
    pub window_pos: Option<Point>,
    pub window_geom_dirty_at: Option<Instant>,
    pub prefs_dirty_at: Option<Instant>,
    pub last_session_saved_at: Instant,
    pub last_discord_sync_at: Instant,
    pub last_active_eviction: Instant,
    pub command_palette_open: bool,
    pub command_query: String,

    pub home_shelves: Vec<YtHomeShelf>,
    pub home_shelf_queues: Vec<(TrackQueue, TrackQueue)>,
    pub home_loading: bool,
    pub home_error: Option<String>,
    pub spotify_home_sections: Vec<SpotifyHomeSection>,
    pub spotify_home_loading: bool,
    pub spotify_home_error: Option<String>,
    pub home_local_recent: TrackQueue,
    pub home_local_favorites: TrackQueue,
    pub app_logo_handle: iced_image::Handle,

    pub search_query: String,
    pub search_filter: SearchFilter,
    pub search_results: SearchResults,
    pub search_queue: TrackQueue,
    pub search_history: Vec<String>,
    pub search_loading: bool,
    pub search_error: Option<String>,
    pub search_seq: u64,
    pub top_search_id: text_input::Id,
    pub radio_seeds: HashSet<String>,
    pub radio_inflight_seed: Option<String>,
    pub endless_radio_pending_advance: bool,

    pub lyrics: Option<LyricsResult>,
    pub lyrics_stanzas: Vec<LyricStanza>,
    pub lyrics_loading: bool,
    pub lyrics_for_key: String,
    pub lyrics_preferred: LyricsProviderId,
    pub lyrics_excludes: HashSet<LyricsProviderId>,
    pub lyrics_scroll_id: scrollable::Id,
    pub side_lyrics_scroll_id: scrollable::Id,
    pub lyrics_auto_follow: bool,
    pub lyrics_scroll_y: f32,
    pub lyrics_view_h: f32,
    pub lyrics_content_h: f32,
    pub side_lyrics_scroll_y: f32,
    pub side_lyrics_view_h: f32,
    pub side_lyrics_content_h: f32,
    pub lyrics_scroll_target_y: Option<f32>,
    pub lyrics_last_active_idx: Option<usize>,
    pub lyrics_prog_scroll_y: Option<f32>,
    pub lyrics_prog_scroll_at: Option<Instant>,
    pub lyrics_drag: Option<(f32, f32, bool, bool)>,
    pub last_lyrics_drag_at: Option<Instant>,

    pub artwork_cache: HashMap<String, iced_image::Handle>,
    pub artwork_order: VecDeque<String>,
    pub artwork_inflight: std::collections::HashSet<String>,
    pub artwork_tints: HashMap<String, iced::Color>,
    pub hero_artwork: Option<(String, iced_image::Handle)>,
    pub hero_artwork_inflight: Option<String>,
    pub right_panel_closing: Option<RightPanelKind>,
    pub right_panel_anim_at: Option<Instant>,
    pub now_playing_menu_open: bool,
    pub window_fullscreen: bool,
    pub audio_meta_version: u64,
    pub jam_version: u64,
    pub stream_retried_for_current: bool,
    pub discord: DiscordPresenceHandle,
    pub spotify_auth: SpotifyAuth,
    pub spotify_web: SpotifyWebApi,
    pub spotify_sp_dc_input: String,
    pub spotify_connecting: bool,
    pub spotify_status: Option<String>,
    pub spotify_playlists: Vec<SpotifyPlaylistSummary>,
    pub spotify_loading_playlists: bool,

    pub liked_tracks: Vec<PlayableTrack>,
    pub liked_queue: TrackQueue,
    pub liked_keys: HashSet<String>,
    pub playlists: Vec<SavedPlaylist>,
    pub saved_playlist_queues: HashMap<i64, TrackQueue>,
    pub custom_playlist_covers: HashMap<i64, String>,
    pub custom_track_covers: HashMap<String, String>,
    pub new_playlist_title: String,
    pub playlist_import_url: String,
    pub playlist_importing: bool,
    pub exclusions: HashSet<String>,
    pub exclusion_rows: Vec<(String, String, String)>,

    pub settings_section: SettingsSection,
    pub settings_search: String,
    pub cache_stats: (usize, usize),

    pub cursor_pos: Point,
    pub context_menu: Option<TrackContextMenu>,
    pub last_audio_error: Option<String>,
    pub local_folders: Vec<String>,
    pub local_folder_input: String,
    pub local_tracks: Vec<PlayableTrack>,
    pub local_queue: TrackQueue,
    pub downloaded_tracks: Vec<DownloadedTrack>,
    pub downloaded_queue: TrackQueue,
    pub stats: LocalStatsSummary,
    pub stats_range: StatsTimeRange,
    pub stats_tab: StatsTab,
    pub stats_sort: StatsSort,
    pub stats_search: String,
    pub stats_activity_by_time: bool,
    pub stats_selected_day: Option<String>,
    pub stats_selected_day_plays: Vec<LocalPlayEntry>,
    pub queue_locked: bool,
    pub queue_filter: String,
    pub queue_flash_until: Option<Instant>,
    pub queue_undo_cleared: Option<(Vec<PlayableTrack>, Instant)>,
    pub autoplay_pool: VecDeque<PlayableTrack>,
    pub autoplay_recent_history: VecDeque<String>,
    pub queue_drag_pending: Option<(usize, usize, Point)>,
    pub queue_drag: Option<(usize, usize)>,
    pub station_inflight_key: Option<String>,
    pub library_filter: LibraryFolderFilter,

    pub podcast_url_input: String,
    pub podcast_feeds: Vec<PodcastFeed>,
    pub podcast_queues: Vec<TrackQueue>,
    pub podcast_loading: bool,

    pub output_devices: Vec<DacDevice>,
    pub addon_url_input: String,
    pub jam: JamClient,
    pub jam_snap: JamSnapshot,
    pub jam_room_code: String,
    pub jam_name_input: String,
    pub jam_server_input: String,
    pub jam_collaborative: bool,
    pub jam_allow_browser: bool,
    pub jam_chat_input: String,
    pub jam_reply_to: Option<(String, String, String)>,
    pub jam_room_counts: HashMap<String, usize>,
    pub jam_quiet_until_ms: u64,
    pub jam_last_track_key: String,
    pub jam_last_playing: Option<bool>,
    pub jam_last_pos_ms: u64,
    pub jam_last_wall_ms: u64,
    pub jam_last_queue_key: String,
    pub jam_last_was_main_host: bool,
    pub jam_live_pos_ms: u64,
    pub jam_live_wall_ms: u64,
    pub jam_live_playing: bool,
    pub jam_last_enforce_ms: u64,
    pub pending_jam_seek_ms: Option<(String, u64, bool)>,
    pub pending_resume_ms: Option<(String, u64)>,
    pub noctalia_load: Option<NoctaliaLoad>,
    pub noctalia_last_check: Instant,
    pub top_fade_cache: canvas::Cache,
    pub bottom_fade_cache: canvas::Cache,
    pub eq_curve_cache: canvas::Cache,
    pub lastfm_client: LastFmClient,
    pub lb_client: ListenBrainzClient,
    pub lb_token_input: String,
    pub lb_server_input: String,
    pub lb_connecting: bool,
    pub lb_status: Option<String>,
    pub lb_pending_count: usize,
    pub lb_range: ListenBrainzRange,
    pub lb_stats: Option<ListenBrainzStats>,
    pub lb_stats_loading: bool,
    pub lb_stats_error: Option<String>,
    pub lb_playlists: Vec<ListenBrainzPlaylistSummary>,
    pub lb_loading_playlists: bool,
    pub status_banner: Option<String>,
    pub seek_preview_ms: Option<f32>,
    pub last_scrobbled_key: String,
    pub pre_mute_volume: f32,
    pub anim_phase: f32,
    pub idle_paused_since: Option<Instant>,
    pub idle_trimmed: bool,
    pub idle_hibernated: bool,
}

impl LastWaveApp {
    fn new() -> (Self, Task<Message>) {
        prune_system_fonts();
        let db = AppDatabase::open_default()
            .unwrap_or_else(|_| AppDatabase::in_memory().expect("in-memory sqlite"));
        let mut prefs = Prefs::load_default();
        if prefs.lw_download_dir.is_empty() {
            prefs.lw_download_dir = AppDatabase::default_data_dir()
                .join("downloads")
                .to_string_lossy()
                .into_owned();
        }
        let audio = AudioEngine::new();
        audio.set_volume(prefs.lw_volume);
        audio.set_eq(
            prefs.lw_eq_enabled,
            prefs.lw_eq_preset.clone(),
            prefs.lw_eq_bands_db,
            prefs.lw_headphone_profile_id.clone(),
        );
        audio.set_bit_perfect(prefs.lw_bit_perfect);
        audio.set_replay_gain(prefs.lw_replay_gain_enabled);
        audio.set_crossfade_ms(if prefs.lw_crossfade_enabled {
            prefs.lw_crossfade_seconds * 1000
        } else {
            0
        });
        audio.set_speed(prefs.lw_playback_speed);
        if !prefs.lw_audio_device_id.is_empty() {
            audio.set_preferred_output_device(Some(&prefs.lw_audio_device_id));
        }

        let mut mpris_sub_gen = 0_u64;
        if prefs.lw_mpris_enabled {
            let rx = spawn_mpris_service(audio.clone());
            *MPRIS_SHARED_RX.lock() = Some(rx);
            mpris_sub_gen = 1;
        }

        let innertube = InnerTubeClient::new();
        let lyrics_repo = LyricsRepository::new(Some(db.clone()));
        let liked_tracks = db.load_liked_tracks();
        let liked_queue = Arc::new(liked_tracks.clone());
        let liked_keys = db.load_liked_keys();
        let followed_artists: HashMap<String, YouTubeMusicEntity> = db
            .kv_get("followed_artists_v1")
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();
        let playlists = db.load_saved_playlists();
        let saved_playlist_queues = build_saved_playlist_queues(&playlists);
        let custom_playlist_covers: HashMap<i64, String> = db
            .kv_get("custom_playlist_covers_v1")
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();
        let custom_track_covers: HashMap<String, String> = db
            .kv_get("custom_track_covers_v1")
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();
        let exclusions = db.load_exclusion_keys();
        let exclusion_rows = db.load_exclusions();
        let cache_stats = db.snapshot_cache_stats();
        let local_folders = db.local_folders();
        let local_tracks = Vec::new();
        let local_queue = empty_track_queue();
        let downloaded_tracks = db.load_downloaded_tracks();
        let downloaded_queue = build_downloaded_queue(&downloaded_tracks);
        let search_history = db.load_search_history(12);
        let stats_range = StatsTimeRange::Days30;
        let stats = db.get_local_stats_summary_for_range(stats_range);
        let output_devices = Vec::new();
        let lastfm_client = LastFmClient::new(
            &prefs.lw_lastfm_api_key,
            &prefs.lw_lastfm_api_secret,
        );

        let lyrics_preferred = LyricsProviderId::ALL
            .iter()
            .copied()
            .find(|p| p.id() == prefs.lw_preferred_lyrics_provider)
            .unwrap_or(LyricsProviderId::Auto);

        if prefs.lw_spotify_device_id.trim().is_empty() {
            prefs.lw_spotify_device_id = new_spotify_device_id();
            let _ = prefs.save_default();
        }
        let discord = DiscordPresenceHandle::spawn_default();
        let spotify_auth = SpotifyAuth::new();
        let spotify_web = SpotifyWebApi::new(spotify_auth.clone());
        let mut persisted_session = db
            .load_playback_session()
            .and_then(|raw| serde_json::from_str::<PersistedSessionState>(&raw).ok())
            .unwrap_or_default();

        if !persisted_session.queue.is_empty() {
            audio.restore_paused_state(
                persisted_session.queue,
                persisted_session.queue_index,
                persisted_session.position_ms,
                persisted_session.duration_ms,
            );
        }

        let snap = audio.snapshot();
        let snap_queue = build_snap_queue(&snap);
        let pending_resume_ms = snap.current.as_ref().and_then(|track| {
            if snap.position_ms > 800 {
                Some((track.queue_key(), snap.position_ms))
            } else {
                None
            }
        });
        if persisted_session.nav == NavDestination::NowPlaying && snap.current.is_none() {
            persisted_session.nav = NavDestination::Home;
        }
        let restored_window_size = Size::new(
            prefs.lw_window_width.clamp(920.0, 7680.0),
            prefs.lw_window_height.clamp(620.0, 4320.0),
        );
        let restored_window_pos = match (prefs.lw_window_x, prefs.lw_window_y) {
            (Some(x), Some(y))
                if x.is_finite()
                    && y.is_finite()
                    && (-4000.0..=12000.0).contains(&x)
                    && (-4000.0..=12000.0).contains(&y) =>
            {
                Some(Point::new(x, y))
            }
            _ => None,
        };
        let spotify_status = if prefs.is_spotify_connected() {
            Some("Saved Spotify Web sp_dc cookie loaded — private playlists ready.".into())
        } else {
            None
        };

        let audio_meta_version = audio.meta_version();
        let pre_mute_volume = if prefs.lw_volume > 0.05 {
            prefs.lw_volume
        } else {
            0.85
        };
        let jam_name_input = prefs.lw_jam_display_name.clone();
        let jam_server_input = if prefs.lw_jam_server_url.trim().is_empty() {
            JAM_DEFAULT_SERVER.to_string()
        } else {
            prefs.lw_jam_server_url.clone()
        };
        let lb_server_input = prefs.lw_lb_server.clone();
        let lb_status = if prefs.is_listenbrainz_connected() {
            let user = if prefs.lw_lb_user.is_empty() {
                "connected".to_string()
            } else {
                format!("@{}", prefs.lw_lb_user)
            };
            Some(format!(
                "Connected to {} ({user}).",
                normalize_lb_server(&prefs.lw_lb_server)
            ))
        } else {
            None
        };
        let lb_pending_count = db.count_pending_lb_listens();
        let app_logo_handle = image::load_from_memory(APP_ICON_PNG)
            .map(|img| {
                let rgba = img.to_rgba8();
                let (w, h) = (rgba.width(), rgba.height());
                iced_image::Handle::from_rgba(w, h, rgba.into_raw())
            })
            .unwrap_or_else(|_| iced_image::Handle::from_bytes(APP_ICON_PNG));

        let app = Self {
            db,
            prefs,
            audio,
            innertube: innertube.clone(),
            lyrics_repo,
            mpris_sub_gen,
            snap,
            snap_queue,
            snap_queue_version: audio_meta_version,
            nav: persisted_session.nav,
            detail: DetailView::None,
            detail_queue: empty_track_queue(),
            artist_video_queue: empty_track_queue(),
            artist_banner: None,
            artist_discography_tab: ArtistDiscographyTab::PopularReleases,
            artist_discography_expanded: false,
            artist_popular_limit: 5,
            followed_artists,
            track_scroll_id: scrollable::Id::new("track_list_scroll"),
            track_scroll_y: 0.0,
            track_view_h: (restored_window_size.height - 240.0).max(320.0),
            nav_back: Vec::new(),
            nav_forward: Vec::new(),
            recent_detail_cache: VecDeque::with_capacity(2),
            rail_expanded: persisted_session.rail_expanded,
            right_panel: persisted_session.right_panel,
            resizing: None,
            window_size: restored_window_size,
            window_pos: restored_window_pos,
            window_geom_dirty_at: None,
            prefs_dirty_at: None,
            last_session_saved_at: Instant::now(),
            last_discord_sync_at: Instant::now(),
            last_active_eviction: Instant::now(),
            command_palette_open: false,
            command_query: String::new(),
            home_shelves: Vec::new(),
            home_shelf_queues: Vec::new(),
            home_loading: false,
            home_error: None,
            spotify_home_sections: Vec::new(),
            spotify_home_loading: false,
            spotify_home_error: None,
            home_local_recent: empty_track_queue(),
            home_local_favorites: empty_track_queue(),
            app_logo_handle,
            search_query: String::new(),
            search_filter: SearchFilter::All,
            search_results: SearchResults::default(),
            search_queue: empty_track_queue(),
            search_history,
            search_loading: false,
            search_error: None,
            search_seq: 0,
            lyrics: None,
            lyrics_stanzas: Vec::new(),
            lyrics_loading: false,
            lyrics_for_key: String::new(),
            lyrics_preferred,
            lyrics_excludes: HashSet::new(),
            lyrics_scroll_id: scrollable::Id::new("now_playing_lyrics_scroll"),
            side_lyrics_scroll_id: scrollable::Id::new("side_lyrics_scroll"),
            lyrics_auto_follow: true,
            lyrics_scroll_y: 0.0,
            lyrics_view_h: 0.0,
            lyrics_content_h: 0.0,
            side_lyrics_scroll_y: 0.0,
            side_lyrics_view_h: 0.0,
            side_lyrics_content_h: 0.0,
            lyrics_scroll_target_y: None,
            lyrics_last_active_idx: None,
            lyrics_prog_scroll_y: None,
            lyrics_prog_scroll_at: None,
            lyrics_drag: None,
            last_lyrics_drag_at: None,
            artwork_cache: HashMap::new(),
            artwork_order: VecDeque::new(),
            artwork_inflight: std::collections::HashSet::new(),
            artwork_tints: HashMap::new(),
            hero_artwork: None,
            hero_artwork_inflight: None,
            right_panel_closing: None,
            right_panel_anim_at: None,
            now_playing_menu_open: false,
            window_fullscreen: false,
            audio_meta_version,
            jam_version: 0,
            stream_retried_for_current: false,
            discord,
            spotify_auth,
            spotify_web,
            spotify_sp_dc_input: String::new(),
            spotify_connecting: false,
            spotify_status,
            spotify_playlists: Vec::new(),
            spotify_loading_playlists: false,
            top_search_id: text_input::Id::unique(),
            radio_seeds: HashSet::new(),
            radio_inflight_seed: None,
            endless_radio_pending_advance: false,
            liked_tracks,
            liked_queue,
            liked_keys,
            playlists,
            saved_playlist_queues,
            custom_playlist_covers,
            custom_track_covers,
            new_playlist_title: String::new(),
            playlist_import_url: String::new(),
            playlist_importing: false,
            exclusions,
            exclusion_rows,
            settings_section: persisted_session.settings_section,
            settings_search: String::new(),
            cache_stats,
            cursor_pos: Point::new(200.0, 200.0),
            context_menu: None,
            last_audio_error: None,
            local_folders,
            local_folder_input: String::new(),
            local_tracks,
            local_queue,
            downloaded_tracks,
            downloaded_queue,
            stats,
            stats_range,
            stats_tab: StatsTab::Overview,
            stats_sort: StatsSort::Plays,
            stats_search: String::new(),
            stats_activity_by_time: false,
            stats_selected_day: None,
            stats_selected_day_plays: Vec::new(),
            queue_locked: false,
            queue_filter: String::new(),
            queue_flash_until: None,
            queue_undo_cleared: None,
            autoplay_pool: VecDeque::new(),
            autoplay_recent_history: VecDeque::new(),
            queue_drag_pending: None,
            queue_drag: None,
            station_inflight_key: None,
            library_filter: LibraryFolderFilter::All,
            podcast_url_input: String::new(),
            podcast_feeds: Vec::new(),
            podcast_queues: Vec::new(),
            podcast_loading: false,
            output_devices,
            addon_url_input: String::new(),
            jam: JamClient::new(),
            jam_snap: JamSnapshot::default(),
            jam_room_code: String::new(),
            jam_name_input,
            jam_server_input,
            jam_collaborative: true,
            jam_allow_browser: false,
            jam_chat_input: String::new(),
            jam_reply_to: None,
            jam_room_counts: HashMap::new(),
            jam_quiet_until_ms: 0,
            jam_last_track_key: String::new(),
            jam_last_playing: None,
            jam_last_pos_ms: 0,
            jam_last_wall_ms: 0,
            jam_last_queue_key: String::new(),
            jam_last_was_main_host: false,
            jam_live_pos_ms: 0,
            jam_live_wall_ms: 0,
            jam_live_playing: false,
            jam_last_enforce_ms: 0,
            pending_jam_seek_ms: None,
            pending_resume_ms,
            noctalia_load: load_noctalia_palette(),
            noctalia_last_check: Instant::now(),
            top_fade_cache: canvas::Cache::new(),
            bottom_fade_cache: canvas::Cache::new(),
            eq_curve_cache: canvas::Cache::new(),
            lastfm_client,
            lb_client: ListenBrainzClient::new(),
            lb_token_input: String::new(),
            lb_server_input,
            lb_connecting: false,
            lb_status,
            lb_pending_count,
            lb_range: ListenBrainzRange::Week,
            lb_stats: None,
            lb_stats_loading: false,
            lb_stats_error: None,
            lb_playlists: Vec::new(),
            lb_loading_playlists: false,
            status_banner: None,
            seek_preview_ms: None,
            last_scrobbled_key: String::new(),
            pre_mute_volume,
            anim_phase: 0.0,
            idle_paused_since: Some(Instant::now()),
            idle_trimmed: false,
            idle_hibernated: false,
        };

        let mut app = app;
        app.rebuild_local_home_queues();
        let scan_folders = app.local_folders.clone();
        let should_fetch_yt_home = app.prefs.lw_home_include_yt
            || (!app.prefs.is_spotify_connected()
                && app.stats.recent_plays.is_empty()
                && app.playlists.is_empty()
                && app.liked_tracks.is_empty());
        let mut startup_tasks = vec![
            Task::perform(
                async move {
                    tokio::task::spawn_blocking(move || scan_local_folders(&scan_folders))
                        .await
                        .unwrap_or_default()
                },
                Message::LocalTracksLoaded,
            ),
        ];
        if should_fetch_yt_home {
            app.home_loading = true;
            startup_tasks.push(Task::perform(
                async move { innertube.fetch_home().await.map_err(|e| e.to_string()) },
                Message::HomeLoaded,
            ));
        }
        if app.prefs.is_spotify_connected() && app.prefs.lw_home_feed_mode != HomeFeedMode::Local {
            startup_tasks.push(app.load_spotify_home_task());
        }
        if let Some(cur) = app.snap.current.clone() {
            if let Some(art_task) = app.maybe_fetch_artwork(&cur.artwork_url) {
                startup_tasks.push(art_task);
            }
            if app.nav == NavDestination::NowPlaying {
                if let Some(hero_task) = app.maybe_fetch_hero_artwork(&cur.artwork_url) {
                    startup_tasks.push(hero_task);
                }
            }
            if app.right_panel == RightPanelKind::Lyrics || app.nav == NavDestination::NowPlaying {
                startup_tasks.push(app.ensure_lyrics_for_current());
            }
        }
        if app.prefs.is_listenbrainz_connected() && app.lb_pending_count > 0 {
            startup_tasks.push(app.flush_lb_queue_task());
        }
        if app.nav == NavDestination::Playlists {
            if app.prefs.is_spotify_connected() {
                startup_tasks.push(app.load_spotify_playlists_task());
            }
            if app.prefs.is_listenbrainz_connected() {
                startup_tasks.push(app.load_lb_playlists_task());
            }
        } else if app.nav == NavDestination::Stats && app.prefs.is_listenbrainz_connected() {
            startup_tasks.push(app.load_lb_stats_task());
        } else if app.nav == NavDestination::Jam {
            startup_tasks.push(app.fetch_jam_counts_task());
        }
        startup_tasks.extend(app.prefetch_sidebar_playlist_covers(16));
        let custom_track_urls: Vec<String> = app
            .custom_track_covers
            .values()
            .take(16)
            .cloned()
            .collect();
        for url in custom_track_urls {
            if let Some(t) = app.maybe_fetch_artwork(&url) {
                startup_tasks.push(t);
            }
        }
        startup_tasks.extend(app.prefetch_upcoming_queue_artwork(12));
        startup_tasks.extend(app.prefetch_active_route_artwork());
        (app, Task::batch(startup_tasks))
    }

    pub(crate) fn colors_palette(&self) -> WavePalette {
        if self.prefs.lw_theme_variant == ThemeVariant::Noctalia {
            return self
                .noctalia_load
                .as_ref()
                .map(|n| n.palette)
                .unwrap_or_else(default_noctalia_fallback);
        }
        WavePalette::for_variant(self.prefs.lw_theme_variant)
    }

    fn theme(&self) -> iced::Theme {
        if self.colors_palette().is_light {
            iced::Theme::Light
        } else {
            iced::Theme::Dark
        }
    }

    fn scale_factor(&self) -> f64 {
        self.prefs.lw_ui_scale.clamp(0.8, 1.4) as f64
    }

    pub(crate) fn colors(&self) -> UiColors {
        let mut c: UiColors = self.colors_palette().into();
        c.vibe = self.prefs.lw_ui_vibe;
        if self.prefs.lw_dynamic_accent && self.prefs.lw_theme_variant != ThemeVariant::Noctalia {
            if let Some(track) = &self.snap.current {
                let hash = track.queue_key().bytes().fold(0u32, |acc, b| {
                    acc.wrapping_mul(31).wrapping_add(b as u32)
                });
                let palette = [
                    0xFFF46B84_u32,
                    0xFF6BA6FF_u32,
                    0xFF39D98A_u32,
                    0xFFFFB454_u32,
                    0xFFA68BFF_u32,
                    0xFF3FD0C9_u32,
                ];
                let hex = palette[(hash as usize) % palette.len()];
                c.accent = crate::theme::color_from_hex(hex, 1.0);
            }
        }
        c
    }

    fn subscription(&self) -> Subscription<Message> {
        let in_transition = self.prefs.lw_animations_enabled
            && (self
                .right_panel_anim_at
                .is_some_and(|t| t.elapsed() < Duration::from_millis(200))
                || self
                    .queue_flash_until
                    .is_some_and(|t| Instant::now() < t));
        let active_anim = self.prefs.lw_animations_enabled
            && self.snap.is_playing
            && (self.right_panel == RightPanelKind::Lyrics
                || self.right_panel == RightPanelKind::Canvas
                || self.nav == NavDestination::NowPlaying
                || (self.prefs.lw_wavy_progress_bar && self.snap.duration_ms > 0)
                || self.prefs.lw_experimental_canvas_visualizer);
        let needs_idle_tick = in_transition
            || self.snap.is_playing
            || self.snap.is_loading
            || self.jam_snap.phase == JamPhase::Active
            || self.jam_snap.phase == JamPhase::Connecting
            || self.playlist_importing
            || self.queue_undo_cleared.is_some()
            || self.window_geom_dirty_at.is_some()
            || self.prefs_dirty_at.is_some()
            || self.lyrics_loading
            || self.lyrics_scroll_target_y.is_some()
            || !self.idle_trimmed
            || (self.audio.has_loaded_audio() && !self.idle_hibernated);
        let tick = if !needs_idle_tick {
            None
        } else {
            let tick_ms = if in_transition {
                16
            } else if active_anim {
                65
            } else if self.snap.is_playing || self.snap.is_loading {
                250
            } else if self.jam_snap.phase == JamPhase::Active {
                250
            } else if self.playlist_importing
                || self.window_geom_dirty_at.is_some()
                || self.prefs_dirty_at.is_some()
            {
                400
            } else {
                2500
            };
            Some(iced::time::every(Duration::from_millis(tick_ms)).map(|_| Message::Tick))
        };
        let events = iced::event::listen_with(|event, status, _id| match event {
            iced::Event::Mouse(iced::mouse::Event::CursorMoved { position }) => {
                store_cursor_pos(position);
                if ACTIVE_POINTER_DRAG.load(Ordering::Relaxed) {
                    Some(Message::CursorMoved(position))
                } else {
                    None
                }
            }
            iced::Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left)) => {
                Some(Message::LyricsPointerPressed)
            }
            iced::Event::Mouse(iced::mouse::Event::ButtonReleased(iced::mouse::Button::Left)) => {
                Some(Message::EndResize)
            }
            iced::Event::Window(iced::window::Event::Moved(pos)) => {
                Some(Message::WindowMoved(pos))
            }
            iced::Event::Window(iced::window::Event::Resized(size)) => {
                Some(Message::WindowResized(size))
            }
            iced::Event::Window(iced::window::Event::CloseRequested) => {
                Some(Message::CloseRequested)
            }
            iced::Event::Keyboard(iced::keyboard::Event::KeyPressed { key, modifiers, .. }) => {
                use iced::keyboard::key::{Key, Named};
                let not_typing = matches!(status, iced::event::Status::Ignored);
                match key {
                    Key::Named(Named::MediaPlayPause | Named::MediaPlay | Named::MediaPause) => {
                        Some(Message::TogglePlayPause)
                    }
                    Key::Named(Named::MediaTrackNext) => Some(Message::NextTrack),
                    Key::Named(Named::MediaTrackPrevious) => Some(Message::PrevTrack),
                    Key::Named(Named::AudioVolumeMute) => Some(Message::ToggleMute),
                    Key::Named(Named::AudioVolumeUp) => Some(Message::VolumeDelta(0.05)),
                    Key::Named(Named::AudioVolumeDown) => Some(Message::VolumeDelta(-0.05)),
                    Key::Character(ref c)
                        if modifiers.command() && !modifiers.alt() && c.eq_ignore_ascii_case("f") =>
                    {
                        Some(Message::FocusTopSearch)
                    }
                    Key::Character(ref c)
                        if modifiers.command() && !modifiers.alt() && c.eq_ignore_ascii_case("k") =>
                    {
                        Some(Message::ToggleCommandPalette)
                    }
                    Key::Character(ref c)
                        if modifiers.command() && !modifiers.alt() && c.eq_ignore_ascii_case("l") =>
                    {
                        Some(Message::ToggleLyrics)
                    }
                    Key::Character(ref c)
                        if modifiers.command() && modifiers.alt() && c.eq_ignore_ascii_case("p") =>
                    {
                        Some(Message::TogglePlayPause)
                    }
                    Key::Character(ref c)
                        if modifiers.command() && modifiers.alt() && c.eq_ignore_ascii_case("n") =>
                    {
                        Some(Message::NextTrack)
                    }
                    Key::Character(ref c)
                        if modifiers.command() && modifiers.alt() && c.eq_ignore_ascii_case("b") =>
                    {
                        Some(Message::PrevTrack)
                    }
                    Key::Named(Named::ArrowUp) if modifiers.command() => {
                        Some(Message::VolumeDelta(0.05))
                    }
                    Key::Named(Named::ArrowDown) if modifiers.command() => {
                        Some(Message::VolumeDelta(-0.05))
                    }
                    Key::Named(Named::ArrowLeft) if modifiers.alt() => Some(Message::NavBack),
                    Key::Named(Named::ArrowRight) if modifiers.alt() => Some(Message::NavForward),
                    Key::Named(Named::F11) => Some(Message::ToggleNowPlaying),
                    Key::Named(Named::Escape) => Some(Message::BackFromDetail),
                    Key::Named(Named::Space)
                        if not_typing && !modifiers.command() && !modifiers.alt() =>
                    {
                        Some(Message::TogglePlayPause)
                    }
                    Key::Named(Named::ArrowRight)
                        if not_typing
                            && modifiers.shift()
                            && !modifiers.command()
                            && !modifiers.alt() =>
                    {
                        Some(Message::NextTrack)
                    }
                    Key::Named(Named::ArrowLeft)
                        if not_typing
                            && modifiers.shift()
                            && !modifiers.command()
                            && !modifiers.alt() =>
                    {
                        Some(Message::PrevTrack)
                    }
                    Key::Named(Named::ArrowRight)
                        if not_typing && !modifiers.command() && !modifiers.alt() =>
                    {
                        Some(Message::SeekDeltaSecs(5))
                    }
                    Key::Named(Named::ArrowLeft)
                        if not_typing && !modifiers.command() && !modifiers.alt() =>
                    {
                        Some(Message::SeekDeltaSecs(-5))
                    }
                    Key::Character(ref c)
                        if not_typing && !modifiers.command() && !modifiers.alt() =>
                    {
                        if c.eq_ignore_ascii_case("m") {
                            Some(Message::ToggleMute)
                        } else if c.eq_ignore_ascii_case("s") {
                            Some(Message::ToggleShuffle)
                        } else if c.eq_ignore_ascii_case("r") {
                            Some(Message::CycleRepeat)
                        } else if c.eq_ignore_ascii_case("l") {
                            Some(Message::LikeCurrentTrack)
                        } else if c.eq_ignore_ascii_case("q") {
                            Some(Message::ToggleQueue)
                        } else if c.eq_ignore_ascii_case("e") {
                            Some(Message::ToggleEqualizer)
                        } else if c.eq_ignore_ascii_case("v") {
                            Some(Message::ToggleCanvas)
                        } else if c.eq_ignore_ascii_case("n") {
                            Some(Message::NextTrack)
                        } else if c.eq_ignore_ascii_case("p") {
                            Some(Message::PrevTrack)
                        } else if c == "/" {
                            Some(Message::FocusTopSearch)
                        } else {
                            None
                        }
                    }
                    _ => None,
                }
            }
            _ => None,
        });
        let mpris_sub = if self.prefs.lw_mpris_enabled && self.mpris_sub_gen > 0 {
            Some(
                Subscription::run(mpris_command_stream)
                    .with(self.mpris_sub_gen)
                    .map(|(_, cmd)| Message::MprisCmd(cmd)),
            )
        } else {
            None
        };
        let noctalia_sub = if self.prefs.lw_theme_variant == ThemeVariant::Noctalia {
            Some(Subscription::run(noctalia_watch_stream).map(|_| Message::NoctaliaAutoReload))
        } else {
            None
        };
        let mut subs = Vec::with_capacity(4);
        if let Some(t) = tick {
            subs.push(t);
        }
        if let Some(m) = mpris_sub {
            subs.push(m);
        }
        if let Some(n) = noctalia_sub {
            subs.push(n);
        }
        subs.push(events);
        Subscription::batch(subs)
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Tick => {
                let prev_ver = self.audio_meta_version;
                let prev_playing = self.snap.is_playing;
                self.audio
                    .poll_snapshot(&mut self.snap, &mut self.audio_meta_version);
                if prev_ver != self.audio_meta_version {
                    self.sync_snap_queue();
                }
                let resume_ready = self.pending_resume_ms.as_ref().is_some_and(|(key, _)| {
                    self.audio.has_loaded_audio()
                        && self
                            .snap
                            .current
                            .as_ref()
                            .is_some_and(|cur| cur.queue_key() == *key)
                });
                if resume_ready {
                    if let Some((_, target_ms)) = self.pending_resume_ms.take() {
                        if target_ms > 800 {
                            self.audio.seek_ms(target_ms);
                            self.snap = self.audio.snapshot();
                        }
                    }
                }
                if let Some(dirty_at) = self.window_geom_dirty_at {
                    if dirty_at.elapsed() >= Duration::from_millis(600) {
                        self.window_geom_dirty_at = None;
                        self.prefs_dirty_at = None;
                        let _ = self.prefs.save_default();
                    }
                }
                if let Some(dirty_at) = self.prefs_dirty_at {
                    if dirty_at.elapsed() >= Duration::from_millis(500) {
                        self.prefs_dirty_at = None;
                        let _ = self.prefs.save_default();
                    }
                }
                if self.snap.is_playing
                    && self.last_session_saved_at.elapsed() >= Duration::from_secs(12)
                {
                    self.persist_session_async();
                }
                if self.right_panel_anim_at.is_some_and(|t| t.elapsed() >= Duration::from_millis(200)) {
                    self.right_panel_anim_at = None;
                    self.right_panel_closing = None;
                }
                if self.queue_flash_until.is_some_and(|t| Instant::now() >= t) {
                    self.queue_flash_until = None;
                }
                if self
                    .queue_undo_cleared
                    .as_ref()
                    .is_some_and(|(_, at)| at.elapsed() >= Duration::from_secs(8))
                {
                    self.queue_undo_cleared = None;
                }
                if self.snap.is_playing {
                    self.anim_phase = (self.anim_phase + 0.22) % std::f32::consts::TAU;
                }
                if self.snap.last_error != self.last_audio_error {
                    self.last_audio_error = self.snap.last_error.clone();
                    if let Some(err) = self.last_audio_error.clone() {
                        if let Some(cur) = self.snap.current.clone() {
                            if !cur.video_id.is_empty() && !self.stream_retried_for_current {
                                self.stream_retried_for_current = true;
                                self.innertube.invalidate_stream(&cur.video_id, Some(&self.db));
                                self.status_banner =
                                    Some("Stream interrupted — refreshing YouTube source...".into());
                                return self.start_playing_track_inner(cur, false);
                            }
                        }
                        self.status_banner = Some(format!("Audio playback error: {err}"));
                    }
                }
                if self.snap.is_playing || self.snap.is_loading {
                    self.idle_paused_since = None;
                    self.idle_trimmed = false;
                    self.idle_hibernated = false;
                } else {
                    let idle_since = *self.idle_paused_since.get_or_insert_with(Instant::now);
                    let elapsed = idle_since.elapsed();
                    if !self.idle_trimmed && elapsed >= Duration::from_secs(4) {
                        self.idle_trimmed = true;
                        self.audio.release_idle_output_stream();
                        self.trim_artwork_cache(36);
                        self.recent_detail_cache.clear();
                        self.top_fade_cache.clear();
                        self.bottom_fade_cache.clear();
                        self.eq_curve_cache.clear();
                        if self.nav != NavDestination::NowPlaying
                            && matches!(self.detail, DetailView::None)
                        {
                            self.hero_artwork = None;
                        }
                        self.db.checkpoint_wal();
                        trim_glibc_heap();
                    }
                    if !self.idle_hibernated && elapsed >= Duration::from_secs(45) {
                        self.idle_hibernated = true;
                        if let Some(pos_ms) = self.audio.release_paused_buffers() {
                            if let Some(track) = self.snap.current.clone() {
                                if pos_ms > 800 {
                                    self.pending_resume_ms = Some((track.queue_key(), pos_ms));
                                }
                            }
                            self.refresh_snap();
                            self.persist_session_now();
                        }
                        self.trim_artwork_cache(16);
                        self.recent_detail_cache.clear();
                        if self.nav != NavDestination::NowPlaying {
                            self.hero_artwork = None;
                        }
                        trim_glibc_heap();
                    }
                }
                if self.last_active_eviction.elapsed() >= Duration::from_secs(20) {
                    self.run_periodic_eviction();
                }
                if prev_ver != self.audio_meta_version
                    || prev_playing != self.snap.is_playing
                    || self.last_discord_sync_at.elapsed() >= Duration::from_secs(2)
                {
                    self.last_discord_sync_at = Instant::now();
                    self.sync_discord_presence();
                }
                if self.audio.take_track_finished() {
                    if self.jam_snap.phase == JamPhase::Active && !self.jam_snap.is_main_host() {
                        // In a Jam session, listeners wait for the Host's authoritative track change
                        // rather than advancing independently or triggering local radio.
                        self.refresh_snap();
                    } else {
                        return self.advance_next_track();
                    }
                }
                let mut tick_tasks = Vec::new();
                if let Some(jt) = self.tick_jam_sync() {
                    tick_tasks.push(jt);
                }
                if self.snap.position_ms > 15_000 {
                    if let Some(track) = self.snap.current.as_ref() {
                        let key = track.queue_key();
                        if self.last_scrobbled_key != key {
                            self.last_scrobbled_key = key;
                            self.db.record_local_play(
                                &track.title,
                                &track.artist,
                                &track.album,
                                self.snap.duration_ms as i64,
                            );
                            if !track.artwork_url.is_empty() || !track.video_id.is_empty() {
                                self.db.save_match_cache_batch(&[(
                                    track.title.clone(),
                                    track.artist.clone(),
                                    track.clone(),
                                )]);
                            }
                            self.stats = self.db.get_local_stats_summary_for_range(self.stats_range);
                            if self.prefs.lw_scrobbling_enabled && self.prefs.is_authenticated() {
                                let client = self.lastfm_client.clone();
                                let sk = self.prefs.lw_sessionkey.clone();
                                let t = track.clone();
                                let ts = SystemTime::now()
                                    .duration_since(UNIX_EPOCH)
                                    .map(|d| d.as_secs() as i64)
                                    .unwrap_or(0);
                                tokio::spawn(async move {
                                    let _ = client
                                        .scrobble(&sk, &t.artist, &t.title, &t.album, ts)
                                        .await;
                                });
                            }
                            if self.prefs.lw_lb_scrobbling_enabled
                                && self.prefs.is_listenbrainz_connected()
                            {
                                let ts = SystemTime::now()
                                    .duration_since(UNIX_EPOCH)
                                    .map(|d| d.as_secs() as i64)
                                    .unwrap_or(0);
                                tick_tasks.push(self.submit_lb_scrobble_task(track, ts));
                            }
                        }
                    }
                }
                if self.nav == NavDestination::NowPlaying
                    && matches!(self.detail, DetailView::None)
                    && self.lyrics_drag.is_none()
                {
                    let eff_ms = self.effective_lyrics_pos_ms();
                    let new_active = self.lyrics.as_ref().and_then(|l| {
                        if l.is_synced {
                            l.active_line_index(eff_ms)
                        } else {
                            None
                        }
                    });
                    if new_active != self.lyrics_last_active_idx {
                        self.lyrics_last_active_idx = new_active;
                        if self.lyrics_auto_follow {
                            if let Some(idx) = new_active {
                                self.lyrics_scroll_target_y =
                                    Some(self.compute_now_playing_center_offset(idx));
                            }
                        }
                    }
                    if self.lyrics_auto_follow {
                        if let Some(target) = self.lyrics_scroll_target_y {
                            let diff = target - self.lyrics_scroll_y;
                            let next_y = if diff.abs() < 1.5 {
                                self.lyrics_scroll_target_y = None;
                                target
                            } else {
                                self.lyrics_scroll_y + diff * 0.34
                            };
                            self.lyrics_scroll_y = next_y;
                            self.lyrics_prog_scroll_y = Some(next_y);
                            self.lyrics_prog_scroll_at = Some(Instant::now());
                            tick_tasks.push(scrollable::scroll_to(
                                self.lyrics_scroll_id.clone(),
                                scrollable::AbsoluteOffset { x: 0.0, y: next_y },
                            ));
                        }
                    }
                }
                if tick_tasks.is_empty() {
                    Task::none()
                } else {
                    Task::batch(tick_tasks)
                }
            }
            Message::MprisCmd(cmd) => {
                match cmd {
                    MprisCommand::Next => {
                        self.pending_resume_ms = None;
                        return self.advance_next_track();
                    }
                    MprisCommand::Previous => {
                        self.pending_resume_ms = None;
                        return self.advance_prev_track();
                    }
                    MprisCommand::Play | MprisCommand::PlayPause => {
                        if !self.audio.has_loaded_audio() && !self.snap.is_loading {
                            if let Some(track) = self.snap.current.clone() {
                                return self.start_playing_track(track);
                            }
                        }
                        self.audio
                            .poll_snapshot(&mut self.snap, &mut self.audio_meta_version);
                        self.sync_snap_queue();
                        self.sync_discord_presence();
                    }
                    MprisCommand::Pause => {
                        self.audio
                            .poll_snapshot(&mut self.snap, &mut self.audio_meta_version);
                        self.sync_snap_queue();
                        self.sync_discord_presence();
                        self.persist_session_now();
                    }
                }
                Task::none()
            }
            Message::CursorMoved(pos) => {
                self.cursor_pos = pos;
                if let Some(target) = self.resizing {
                    match target {
                        ResizeTarget::LeftRail => {
                            self.prefs.lw_rail_width = pos.x.clamp(160.0, 340.0);
                        }
                        ResizeTarget::RightPanel => {
                            let max_w = (self.window_size.width * 0.58).max(340.0);
                            self.prefs.lw_right_panel_width =
                                (self.window_size.width - pos.x).clamp(280.0, max_w);
                        }
                        ResizeTarget::NowPlayingSplit => {
                            let rail_w = if self.rail_expanded && !self.window_fullscreen {
                                self.prefs.lw_rail_width
                            } else {
                                0.0
                            };
                            let right_w = if self.right_panel != RightPanelKind::None {
                                self.prefs.lw_right_panel_width
                            } else {
                                0.0
                            };
                            let avail = (self.window_size.width - rail_w - right_w - 40.0).max(400.0);
                            self.prefs.lw_now_playing_split =
                                ((pos.x - rail_w - 20.0) / avail).clamp(0.28, 0.72);
                        }
                        ResizeTarget::SettingsSidebar => {
                            let rail_w = if self.rail_expanded {
                                self.prefs.lw_rail_width
                            } else {
                                0.0
                            };
                            self.prefs.lw_settings_sidebar_width =
                                (pos.x - rail_w - 20.0).clamp(160.0, 340.0);
                        }
                    }
                    return Task::none();
                }
                if let Some((from_up, _abs_idx, start_pos)) = self.queue_drag_pending {
                    let dy = pos.y - start_pos.y;
                    if self.queue_drag.is_some() || dy.abs() > 6.0 {
                        let max_up = self.audio.upcoming_indices().len().saturating_sub(1);
                        let step = (dy / 50.0).round() as isize;
                        let target = (from_up as isize + step).clamp(0, max_up as isize) as usize;
                        self.queue_drag = Some((from_up, target));
                    }
                    return Task::none();
                }
                if let Some((start_y, start_scroll_y, did_drag, is_side)) = &mut self.lyrics_drag {
                    if *did_drag || (pos.y - *start_y).abs() > 6.0 {
                        *did_drag = true;
                        let start = *start_y;
                        let base_scroll = *start_scroll_y;
                        let side = *is_side;
                        self.last_lyrics_drag_at = Some(Instant::now());
                        if !side {
                            self.lyrics_auto_follow = false;
                            self.lyrics_scroll_target_y = None;
                            let view_h = if self.lyrics_view_h > 20.0 {
                                self.lyrics_view_h
                            } else {
                                (self.window_size.height - 235.0).max(280.0)
                            };
                            let content_h = if self.lyrics_content_h > view_h {
                                self.lyrics_content_h
                            } else {
                                self.estimate_fullscreen_lyrics_total_height()
                            };
                            let max_y = (content_h - view_h).max(0.0);
                            let target_y = (base_scroll - (pos.y - start)).clamp(0.0, max_y);
                            self.lyrics_scroll_y = target_y;
                            self.lyrics_prog_scroll_y = Some(target_y);
                            self.lyrics_prog_scroll_at = Some(Instant::now());
                            return scrollable::scroll_to(
                                self.lyrics_scroll_id.clone(),
                                scrollable::AbsoluteOffset { x: 0.0, y: target_y },
                            );
                        } else {
                            let view_h = if self.side_lyrics_view_h > 20.0 {
                                self.side_lyrics_view_h
                            } else {
                                (self.window_size.height - 220.0).max(260.0)
                            };
                            let max_y = (self.side_lyrics_content_h - view_h).max(1200.0);
                            let target_y = (base_scroll - (pos.y - start)).clamp(0.0, max_y);
                            self.side_lyrics_scroll_y = target_y;
                            return scrollable::scroll_to(
                                self.side_lyrics_scroll_id.clone(),
                                scrollable::AbsoluteOffset { x: 0.0, y: target_y },
                            );
                        }
                    }
                }
                Task::none()
            }
            Message::WindowMoved(pos) => {
                self.window_pos = Some(pos);
                if pos.x.is_finite()
                    && pos.y.is_finite()
                    && (-4000.0..=12000.0).contains(&pos.x)
                    && (-4000.0..=12000.0).contains(&pos.y)
                {
                    self.prefs.lw_window_x = Some(pos.x);
                    self.prefs.lw_window_y = Some(pos.y);
                    self.window_geom_dirty_at = Some(Instant::now());
                }
                Task::none()
            }
            Message::WindowResized(size) => {
                self.window_size = size;
                if size.width.is_finite()
                    && size.height.is_finite()
                    && size.width >= 320.0
                    && size.height >= 240.0
                {
                    self.prefs.lw_window_width = size.width;
                    self.prefs.lw_window_height = size.height;
                    self.window_geom_dirty_at = Some(Instant::now());
                }
                Task::none()
            }
            Message::CloseRequested => {
                self.save_session_and_window();
                iced::exit()
            }
            Message::StartResize(target) => {
                self.resizing = Some(target);
                ACTIVE_POINTER_DRAG.store(true, Ordering::Relaxed);
                Task::none()
            }
            Message::EndResize => {
                ACTIVE_POINTER_DRAG.store(false, Ordering::Relaxed);
                if self.resizing.take().is_some() {
                    let _ = self.prefs.save_default();
                }
                if let Some((from_up, to_up)) = self.queue_drag.take() {
                    self.queue_drag_pending = None;
                    if from_up != to_up
                        && !self.queue_locked
                        && self.audio.move_upcoming_pos(from_up, to_up)
                    {
                        self.queue_flash_until = Some(Instant::now() + Duration::from_millis(500));
                        self.sync_snap_queue();
                        self.refresh_snap();
                        self.persist_session_now();
                        self.sync_jam_queue_now();
                    }
                } else if let Some((_, abs_idx, _)) = self.queue_drag_pending.take() {
                    if let Some(track) = self.audio.jump_queue_index(abs_idx) {
                        self.pending_resume_ms = None;
                        self.jam_last_track_key.clear();
                        self.sync_snap_queue();
                        self.refresh_snap();
                        self.sync_jam_queue_now();
                        return self.start_playing_track(track);
                    }
                }
                if let Some((_, _, did_drag, _)) = self.lyrics_drag.take() {
                    if did_drag {
                        self.last_lyrics_drag_at = Some(Instant::now());
                    }
                }
                Task::none()
            }
            Message::QueueRowPressed(up_pos, abs_idx) => {
                let pos = load_cursor_pos();
                self.cursor_pos = pos;
                self.queue_drag = None;
                self.queue_drag_pending = Some((up_pos, abs_idx, pos));
                ACTIVE_POINTER_DRAG.store(true, Ordering::Relaxed);
                Task::none()
            }
            Message::LyricsPointerPressed => {
                let pos = load_cursor_pos();
                self.cursor_pos = pos;
                if let Some((is_side, cur_scroll_y)) = self.cursor_in_lyrics_scroll(pos)
                {
                    self.lyrics_drag = Some((pos.y, cur_scroll_y, false, is_side));
                    ACTIVE_POINTER_DRAG.store(true, Ordering::Relaxed);
                }
                Task::none()
            }
            Message::NowPlayingLyricsScrolled(viewport) => {
                let offset_y = viewport.absolute_offset().y;
                let prev_y = self.lyrics_scroll_y;
                self.lyrics_scroll_y = offset_y;
                self.lyrics_view_h = viewport.bounds().height;
                self.lyrics_content_h = viewport.content_bounds().height;

                let recent_prog = self
                    .lyrics_prog_scroll_at
                    .map(|t| t.elapsed() < Duration::from_millis(240))
                    .unwrap_or(false)
                    && self
                        .lyrics_prog_scroll_y
                        .map(|py| (py - offset_y).abs() < 10.0)
                        .unwrap_or(false);

                if !recent_prog && (offset_y - prev_y).abs() > 3.0 && self.lyrics_drag.is_none() {
                    self.lyrics_auto_follow = false;
                    self.lyrics_scroll_target_y = None;
                }
                Task::none()
            }
            Message::SideLyricsScrolled(viewport) => {
                self.side_lyrics_scroll_y = viewport.absolute_offset().y;
                self.side_lyrics_view_h = viewport.bounds().height;
                self.side_lyrics_content_h = viewport.content_bounds().height;
                Task::none()
            }
            Message::TrackListScrolled(viewport) => {
                self.track_scroll_y = viewport.absolute_offset().y;
                let bh = viewport.bounds().height;
                if bh > 40.0 {
                    self.track_view_h = bh;
                }
                let tasks = self.prefetch_scrolled_window_artwork();
                if tasks.is_empty() {
                    Task::none()
                } else {
                    Task::batch(tasks)
                }
            }
            Message::ResyncLyrics => {
                self.lyrics_auto_follow = true;
                self.lyrics_last_active_idx = None;
                self.scroll_now_playing_lyrics_to_active()
            }
            Message::SeekLyricLine(ms) => {
                if self
                    .last_lyrics_drag_at
                    .map(|t| t.elapsed() < Duration::from_millis(280))
                    .unwrap_or(false)
                    || self.lyrics_drag.as_ref().map(|d| d.2).unwrap_or(false)
                {
                    return Task::none();
                }
                self.seek_preview_ms = None;
                self.lyrics_auto_follow = true;
                self.lyrics_last_active_idx = None;
                self.seek_or_stage_resume(ms.max(0.0) as u64);
                self.scroll_now_playing_lyrics_to_active()
            }
            Message::DismissBanner => {
                self.status_banner = None;
                Task::none()
            }
            Message::Navigate(dest) => {
                let left_search = self.nav == NavDestination::Search && dest != NavDestination::Search;
                self.navigate_to(dest, DetailView::None);
                self.persist_session_now();
                if left_search {
                    self.trim_artwork_cache(64);
                    trim_glibc_heap();
                } else if dest != NavDestination::NowPlaying {
                    self.hero_artwork = None;
                }
                let scroll_reset = self.reset_track_list_scroll();
                self.command_palette_open = false;
                self.context_menu = None;
                let mut tasks = vec![scroll_reset];
                tasks.extend(self.prefetch_sidebar_playlist_covers(32));
                if dest == NavDestination::Home {
                    self.stats = self.db.get_local_stats_summary_for_range(self.stats_range);
                    self.rebuild_local_home_queues();
                    tasks.extend(self.prefetch_home_artwork(64));
                } else if dest == NavDestination::Stats {
                    self.stats = self.db.get_local_stats_summary_for_range(self.stats_range);
                    if let Some(ref day) = self.stats_selected_day {
                        self.stats_selected_day_plays = self.db.load_plays_for_date(day);
                    }
                    tasks.extend(self.prefetch_stats_artwork());
                    if self.prefs.is_listenbrainz_connected() && !self.lb_stats_loading {
                        tasks.push(self.load_lb_stats_task());
                    }
                    return Task::batch(tasks);
                } else if dest == NavDestination::LikedSongs {
                    self.liked_tracks = self.db.load_liked_tracks();
                    self.liked_queue = Arc::new(self.liked_tracks.clone());
                    self.liked_keys = self.db.load_liked_keys();
                } else if dest == NavDestination::Settings {
                    self.cache_stats = self.db.snapshot_cache_stats();
                    self.exclusion_rows = self.db.load_exclusions();
                    if self.output_devices.is_empty() {
                        tasks.push(Task::perform(
                            async move {
                                tokio::task::spawn_blocking(enumerate_output_devices)
                                    .await
                                    .unwrap_or_default()
                            },
                            Message::OutputDevicesLoaded,
                        ));
                    }
                } else if dest == NavDestination::Jam {
                    tasks.push(self.fetch_jam_counts_task());
                } else if dest == NavDestination::Playlists {
                    if self.prefs.is_spotify_connected()
                        && self.spotify_playlists.is_empty()
                        && !self.spotify_loading_playlists
                    {
                        tasks.push(self.load_spotify_playlists_task());
                    }
                    if self.prefs.is_listenbrainz_connected()
                        && self.lb_playlists.is_empty()
                        && !self.lb_loading_playlists
                    {
                        tasks.push(self.load_lb_playlists_task());
                    }
                } else if dest == NavDestination::NowPlaying {
                    self.lyrics_auto_follow = true;
                    self.lyrics_last_active_idx = None;
                    tasks.push(self.ensure_lyrics_for_current());
                    tasks.push(self.scroll_now_playing_lyrics_to_active());
                    if let Some(url) = self
                        .snap
                        .current
                        .as_ref()
                        .map(|t| self.resolved_track_artwork(t).to_string())
                    {
                        if let Some(h) = self.maybe_fetch_hero_artwork(&url) {
                            tasks.push(h);
                        }
                    }
                }
                tasks.extend(self.prefetch_active_route_artwork());
                Task::batch(tasks)
            }
            Message::NavBack => {
                if let Some((prev_nav, prev_target)) = self.nav_back.pop() {
                    self.nav_forward
                        .push((self.nav, DetailTarget::from_detail(&self.detail)));
                    self.context_menu = None;
                    let task = self.restore_history_entry(prev_nav, prev_target);
                    self.persist_session_now();
                    return task;
                }
                Task::none()
            }
            Message::NavForward => {
                if let Some((next_nav, next_target)) = self.nav_forward.pop() {
                    self.nav_back
                        .push((self.nav, DetailTarget::from_detail(&self.detail)));
                    self.context_menu = None;
                    let task = self.restore_history_entry(next_nav, next_target);
                    self.persist_session_now();
                    return task;
                }
                Task::none()
            }
            Message::ToggleRail => {
                self.rail_expanded = !self.rail_expanded;
                self.persist_session_now();
                Task::none()
            }
            Message::ToggleQueue => self.toggle_right_panel(RightPanelKind::Queue),
            Message::ToggleEqualizer => self.toggle_right_panel(RightPanelKind::Equalizer),
            Message::ToggleLyrics => self.toggle_right_panel(RightPanelKind::Lyrics),
            Message::ToggleFormatDetails => self.toggle_right_panel(RightPanelKind::FormatDetails),
            Message::ToggleCanvas => self.toggle_right_panel(RightPanelKind::Canvas),
            Message::ToggleCommandPalette => {
                self.command_palette_open = !self.command_palette_open;
                if self.command_palette_open {
                    self.command_query.clear();
                }
                Task::none()
            }
            Message::CommandQueryChanged(q) => {
                self.command_query = q;
                Task::none()
            }
            Message::HomeLoaded(res) => {
                self.home_loading = false;
                match res {
                    Ok(shelves) => {
                        self.home_error = None;
                        self.home_shelf_queues = shelves
                            .iter()
                            .map(|s| {
                                (
                                    Arc::new(s.tracks.clone()),
                                    Arc::new(s.track_cards.clone()),
                                )
                            })
                            .collect();
                        self.home_shelves = shelves;
                        let mut tasks = self.prefetch_home_artwork(64);
                        tasks.extend(self.prefetch_sidebar_playlist_covers(32));
                        self.db.checkpoint_wal();
                        trim_glibc_heap();
                        return if tasks.is_empty() {
                            Task::none()
                        } else {
                            Task::batch(tasks)
                        };
                    }
                    Err(err) => {
                        self.home_error = Some(err);
                    }
                }
                Task::none()
            }
            Message::SpotifyHomeLoaded(res) => {
                self.spotify_home_loading = false;
                match res {
                    Ok(sections) => {
                        self.spotify_home_error = None;
                        self.spotify_home_sections = sections;
                        let mut tasks = self.prefetch_home_artwork(28);
                        tasks.extend(self.prefetch_sidebar_playlist_covers(16));
                        trim_glibc_heap();
                        return if tasks.is_empty() {
                            Task::none()
                        } else {
                            Task::batch(tasks)
                        };
                    }
                    Err(err) => {
                        self.spotify_home_error = Some(err);
                    }
                }
                Task::none()
            }
            Message::OpenSpotifyHomeItem(item) => {
                let yt = self.innertube.clone();
                match item.kind.as_str() {
                    "playlist" => {
                        let web = self.spotify_web.clone();
                        let sp_dc = self.prefs.lw_spotify_sp_dc.clone();
                        let secret = self.prefs.lw_spotify_otp_secret.clone();
                        let did = self.prefs.lw_spotify_device_id.clone();
                        let fallback_title = item.name.clone();
                        let fallback_owner = item.subtitle.clone();
                        let fallback_art = item.artwork_url.clone();
                        let pid = item.id.clone();
                        Task::perform(
                            async move {
                                let content = web
                                    .fetch_playlist_content(&sp_dc, &secret, &did, &pid)
                                    .await
                                    .map_err(|e| e.to_string())?;
                                let tracks: Vec<PlayableTrack> = content
                                    .tracks
                                    .into_iter()
                                    .map(|r| PlayableTrack {
                                        title: r.title,
                                        artist: r.artist,
                                        album: r.album,
                                        artwork_url: r.artwork_url,
                                        duration_ms: r.duration_secs.saturating_mul(1000),
                                        ..PlayableTrack::new(String::new(), String::new())
                                    })
                                    .collect();
                                let track_count = tracks.len();
                                Ok(YouTubePlaylistResult {
                                    id: format!("spotify:{pid}"),
                                    title: if content.title.trim().is_empty() {
                                        fallback_title
                                    } else {
                                        content.title
                                    },
                                    author: if content.owner.trim().is_empty() {
                                        fallback_owner
                                    } else {
                                        content.owner
                                    },
                                    artwork_url: if content.artwork_url.trim().is_empty() {
                                        fallback_art
                                    } else {
                                        content.artwork_url
                                    },
                                    track_count,
                                    tracks,
                                })
                            },
                            Message::PlaylistLoaded,
                        )
                    }
                    "album" => {
                        let q = if item.subtitle.trim().is_empty() {
                            item.name.clone()
                        } else {
                            format!("{} {}", item.subtitle, item.name)
                        };
                        let fallback_q = q.clone();
                        Task::perform(
                            async move {
                                if let Ok(albums) = yt.search_albums(&q).await {
                                    if let Some(first) = albums
                                        .into_iter()
                                        .find(|e| e.browse_id.starts_with("MPRE"))
                                    {
                                        return yt
                                            .browse_album(&first.browse_id)
                                            .await
                                            .map_err(|_| fallback_q.clone());
                                    }
                                }
                                Err(fallback_q)
                            },
                            |res| match res {
                                Ok(album) => Message::AlbumLoaded(Ok(album)),
                                Err(q) => Message::AlbumDirectFallback(q),
                            },
                        )
                    }
                    "artist" => {
                        let q = item.name.clone();
                        let fallback_q = q.clone();
                        Task::perform(
                            async move {
                                if let Ok(artists) = yt.search_artists(&q).await {
                                    if let Some(first) =
                                        artists.into_iter().find(|e| e.browse_id.starts_with("UC"))
                                    {
                                        return yt
                                            .browse_artist(&first.browse_id)
                                            .await
                                            .map_err(|_| fallback_q.clone());
                                    }
                                }
                                Err(fallback_q)
                            },
                            |res| match res {
                                Ok(artist) => Message::ArtistLoaded(Ok(artist)),
                                Err(q) => Message::ArtistDirectFallback(q),
                            },
                        )
                    }
                    _ => Task::none(),
                }
            }
            Message::SelectHomeFeedMode(mode) => {
                self.prefs.lw_home_feed_mode = mode;
                let _ = self.prefs.save_default();
                self.rebuild_local_home_queues();
                let mut tasks = self.prefetch_home_artwork(64);
                if mode != HomeFeedMode::Local
                    && self.prefs.is_spotify_connected()
                    && self.spotify_home_sections.is_empty()
                    && !self.spotify_home_loading
                {
                    tasks.push(self.load_spotify_home_task());
                }
                if tasks.is_empty() {
                    Task::none()
                } else {
                    Task::batch(tasks)
                }
            }
            Message::ToggleHomeQuickPicks => {
                self.prefs.lw_home_show_quick_picks = !self.prefs.lw_home_show_quick_picks;
                let _ = self.prefs.save_default();
                Task::none()
            }
            Message::ToggleHomeIncludeYt => {
                self.prefs.lw_home_include_yt = !self.prefs.lw_home_include_yt;
                let _ = self.prefs.save_default();
                if self.prefs.lw_home_include_yt && self.home_shelves.is_empty() && !self.home_loading {
                    self.home_loading = true;
                    let yt = self.innertube.clone();
                    return Task::perform(
                        async move { yt.fetch_home().await.map_err(|e| e.to_string()) },
                        Message::HomeLoaded,
                    );
                } else if !self.prefs.lw_home_include_yt {
                    self.home_shelves.clear();
                    self.home_shelf_queues.clear();
                    self.trim_artwork_cache(72);
                    trim_glibc_heap();
                }
                Task::none()
            }
            Message::RefreshHome => self.refresh_home_task(),
            Message::OpenSpotifyIntegrations => {
                self.settings_section = SettingsSection::Integrations;
                self.navigate_to(NavDestination::Settings, DetailView::None);
                Task::none()
            }
            Message::SearchInputChanged(q) => {
                self.search_query = q;
                Task::none()
            }
            Message::TopSearchInputChanged(q) => {
                self.search_query = q;
                Task::none()
            }
            Message::TopSearchSubmitted => {
                if self.search_query.trim().is_empty() {
                    return Task::none();
                }
                if self.nav != NavDestination::Search || !matches!(self.detail, DetailView::None) {
                    self.navigate_to(NavDestination::Search, DetailView::None);
                }
                self.run_search()
            }
            Message::FocusTopSearch => text_input::focus(self.top_search_id.clone()),
            Message::SearchFilterChanged(f) => {
                self.search_filter = f;
                if !self.search_query.trim().is_empty() {
                    return self.run_search();
                }
                Task::none()
            }
            Message::SubmitSearch => self.run_search(),
            Message::ClearSearchQuery => {
                self.search_query.clear();
                self.search_results = SearchResults::default();
                self.search_queue = empty_track_queue();
                self.search_error = None;
                self.reset_track_list_scroll()
            }
            Message::ClearSearchHistory => {
                self.db.clear_search_history();
                self.search_history.clear();
                Task::none()
            }
            Message::SearchCompleted(seq, res) => {
                if seq != self.search_seq {
                    return Task::none();
                }
                self.search_loading = false;
                match res {
                    Ok(sr) => {
                        self.search_error = None;
                        let mut tasks = self.prefetch_collection_track_covers(&sr.songs, 36);
                        for e in sr.entities.iter().take(24) {
                            if let Some(task) = self.maybe_fetch_artwork(&e.artwork_url) {
                                tasks.push(task);
                            }
                        }
                        self.search_queue = Arc::new(sr.songs.clone());
                        self.search_results = sr;
                        trim_glibc_heap();
                        tasks.push(self.reset_track_list_scroll());
                        return Task::batch(tasks);
                    }
                    Err(e) => self.search_error = Some(e),
                }
                Task::none()
            }
            Message::OpenEntity(entity) => {
                let yt = self.innertube.clone();
                match entity.kind {
                    YouTubeEntityKind::Album => Task::perform(
                        async move { yt.browse_album(&entity.browse_id).await.map_err(|e| e.to_string()) },
                        Message::AlbumLoaded,
                    ),
                    YouTubeEntityKind::Artist => Task::perform(
                        async move { yt.browse_artist(&entity.browse_id).await.map_err(|e| e.to_string()) },
                        Message::ArtistLoaded,
                    ),
                    YouTubeEntityKind::Playlist | YouTubeEntityKind::Mix => {
                        let id = if !entity.playlist_id.is_empty() {
                            entity.playlist_id
                        } else {
                            entity.browse_id
                        };
                        Task::perform(
                            async move { yt.browse_playlist(&id).await.map_err(|e| e.to_string()) },
                            Message::PlaylistLoaded,
                        )
                    }
                }
            }
            Message::AlbumLoaded(res) => {
                if let Ok(album) = res {
                    let art = self.maybe_fetch_artwork(&album.artwork_url);
                    let hero = self.maybe_fetch_hero_artwork(&album.artwork_url);
                    let extra = self.prefetch_collection_track_covers(&album.tracks, 36);
                    let cur_nav = if self.nav == NavDestination::NowPlaying {
                        NavDestination::Home
                    } else {
                        self.nav
                    };
                    self.navigate_to(cur_nav, DetailView::Album(album));
                    let mut tasks = vec![self.reset_track_list_scroll()];
                    if let Some(task) = art {
                        tasks.push(task);
                    }
                    if let Some(task) = hero {
                        tasks.push(task);
                    }
                    tasks.extend(extra);
                    return Task::batch(tasks);
                }
                Task::none()
            }
            Message::HistoryDetailRestored(dest, res) => {
                if let Ok(detail) = res {
                    let cur = std::mem::replace(&mut self.detail, DetailView::None);
                    self.stash_recent_detail(cur);
                    let mut tasks = Vec::new();
                    match &detail {
                        DetailView::Album(album) => {
                            if let Some(t) = self.maybe_fetch_artwork(&album.artwork_url) {
                                tasks.push(t);
                            }
                            if let Some(h) = self.maybe_fetch_hero_artwork(&album.artwork_url) {
                                tasks.push(h);
                            }
                            tasks.extend(self.prefetch_collection_track_covers(&album.tracks, 36));
                        }
                        DetailView::Playlist(pl) => {
                            if let Some(t) = self.maybe_fetch_artwork(&pl.artwork_url) {
                                tasks.push(t);
                            }
                            if let Some(h) = self.maybe_fetch_hero_artwork(&pl.artwork_url) {
                                tasks.push(h);
                            }
                            tasks.extend(self.prefetch_collection_track_covers(&pl.tracks, 36));
                        }
                        DetailView::Artist(artist) => {
                            self.artist_discography_tab = ArtistDiscographyTab::PopularReleases;
                            self.artist_discography_expanded = false;
                            self.artist_popular_limit = 5;
                            tasks.extend(self.prefetch_artist_assets(artist));
                        }
                        DetailView::SavedPlaylist(_) | DetailView::None => {}
                    }
                    self.nav = dest;
                    self.detail = detail;
                    self.sync_detail_queue();
                    tasks.push(self.reset_track_list_scroll());
                    trim_glibc_heap();
                    return Task::batch(tasks);
                }
                Task::none()
            }
            Message::ArtistLoaded(res) => {
                match res {
                    Ok(artist) => {
                        self.artist_discography_tab = ArtistDiscographyTab::PopularReleases;
                        self.artist_discography_expanded = false;
                        self.artist_popular_limit = 5;
                        let mut tasks = self.prefetch_artist_assets(&artist);
                        let cur_nav = if self.nav == NavDestination::NowPlaying {
                            NavDestination::Home
                        } else {
                            self.nav
                        };
                        self.navigate_to(cur_nav, DetailView::Artist(artist));
                        tasks.push(self.reset_track_list_scroll());
                        trim_glibc_heap();
                        return Task::batch(tasks);
                    }
                    Err(err) => {
                        self.status_banner = Some(format!("Could not load artist: {err}"));
                    }
                }
                Task::none()
            }
            Message::ArtistDirectFallback(query) => {
                let back_from = self.nav;
                if back_from == NavDestination::NowPlaying {
                    self.navigate_to(NavDestination::Search, DetailView::None);
                } else {
                    self.nav = NavDestination::Search;
                    self.detail = DetailView::None;
                    self.sync_detail_queue();
                }
                self.search_filter = SearchFilter::Artists;
                self.search_query = query;
                self.run_search()
            }
            Message::AlbumDirectFallback(query) => {
                let back_from = self.nav;
                if back_from == NavDestination::NowPlaying {
                    self.navigate_to(NavDestination::Search, DetailView::None);
                } else {
                    self.nav = NavDestination::Search;
                    self.detail = DetailView::None;
                    self.sync_detail_queue();
                }
                self.search_filter = SearchFilter::Albums;
                self.search_query = query;
                self.run_search()
            }
            Message::ArtistBannerLoaded(url, handle_opt) => {
                if let DetailView::Artist(a) = &self.detail {
                    if a.banner_url == url {
                        if let Some(handle) = handle_opt {
                            self.artist_banner = Some((url, handle));
                        }
                    }
                }
                Task::none()
            }
            Message::SetArtistDiscographyTab(tab) => {
                self.artist_discography_tab = tab;
                if let DetailView::Artist(artist) = self.detail.clone() {
                    let tasks = self.prefetch_artist_discography(&artist, 18);
                    if !tasks.is_empty() {
                        return Task::batch(tasks);
                    }
                }
                Task::none()
            }
            Message::ToggleArtistDiscographyExpanded => {
                self.artist_discography_expanded = !self.artist_discography_expanded;
                if self.artist_discography_expanded {
                    if let DetailView::Artist(artist) = self.detail.clone() {
                        let tasks = self.prefetch_artist_discography(&artist, 40);
                        if !tasks.is_empty() {
                            return Task::batch(tasks);
                        }
                    }
                }
                Task::none()
            }
            Message::CycleArtistPopularLimit => {
                let total = if let DetailView::Artist(a) = &self.detail {
                    a.songs.len()
                } else {
                    0
                };
                self.artist_popular_limit = if self.artist_popular_limit <= 5 && total > 5 {
                    15.min(total)
                } else if self.artist_popular_limit <= 15 && total > 15 {
                    50.min(total)
                } else {
                    5
                };
                if let DetailView::Artist(artist) = self.detail.clone() {
                    let mut tasks = Vec::new();
                    for t in artist.songs.iter().take(self.artist_popular_limit) {
                        if let Some(task) = self.maybe_fetch_artwork(&t.artwork_url) {
                            tasks.push(task);
                        }
                    }
                    if !tasks.is_empty() {
                        return Task::batch(tasks);
                    }
                }
                Task::none()
            }
            Message::PlayArtistAll(shuffle) => {
                let DetailView::Artist(artist) = &self.detail else {
                    return Task::none();
                };
                if artist.songs.is_empty() {
                    return Task::none();
                }
                self.context_menu = None;
                self.pending_resume_ms = None;
                self.radio_seeds.clear();
                self.radio_inflight_seed = None;
                self.endless_radio_pending_advance = false;
                let queue = artist.songs.clone();
                self.audio.set_queue(queue, 0);
                if shuffle != self.snap.shuffle_enabled {
                    self.audio.toggle_shuffle();
                }
                self.sync_snap_queue();
                self.refresh_snap();
                let start_idx = if shuffle && self.snap.queue.len() > 1 {
                    let seed = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.subsec_nanos() as usize)
                        .unwrap_or(1);
                    seed % self.snap.queue.len()
                } else {
                    0
                };
                if start_idx > 0 {
                    if let Some(chosen) = self.audio.jump_queue_index(start_idx) {
                        self.sync_snap_queue();
                        self.refresh_snap();
                        return self.start_playing_track(chosen);
                    }
                }
                if let Some(first) = self.snap.queue.first().cloned() {
                    return self.start_playing_track(first);
                }
                Task::none()
            }
            Message::StartArtistRadio => {
                let DetailView::Artist(artist) = &self.detail else {
                    return Task::none();
                };
                if !artist.songs.is_empty() {
                    let seed_track = artist.songs[0].clone();
                    let artist_name = artist.name.clone();
                    self.context_menu = None;
                    self.pending_resume_ms = None;
                    self.radio_seeds.clear();
                    self.radio_inflight_seed = None;
                    self.endless_radio_pending_advance = false;
                    self.audio.set_queue(vec![seed_track.clone()], 0);
                    self.sync_snap_queue();
                    self.refresh_snap();
                    self.status_banner = Some(format!("Starting {artist_name} Radio..."));
                    let play_task = self.start_playing_track(seed_track);
                    let radio_task = self.maybe_refill_radio();
                    return Task::batch([play_task, radio_task]);
                }
                if !artist.radio_playlist_id.is_empty() {
                    let yt = self.innertube.clone();
                    let pid = artist.radio_playlist_id.clone();
                    return Task::perform(
                        async move { yt.browse_playlist(&pid).await.map_err(|e| e.to_string()) },
                        Message::PlaylistLoaded,
                    );
                }
                Task::none()
            }
            Message::PlayArtistLiked => {
                let DetailView::Artist(artist) = &self.detail else {
                    return Task::none();
                };
                let liked = self.artist_liked_tracks(&artist.name);
                if liked.is_empty() {
                    return Task::none();
                }
                let first = liked[0].clone();
                self.context_menu = None;
                self.pending_resume_ms = None;
                self.radio_seeds.clear();
                self.radio_inflight_seed = None;
                self.endless_radio_pending_advance = false;
                self.audio.set_queue(liked, 0);
                self.sync_snap_queue();
                self.refresh_snap();
                self.start_playing_track(first)
            }
            Message::ToggleFollowArtist => {
                let DetailView::Artist(artist) = &self.detail else {
                    return Task::none();
                };
                let bid = artist.browse_id.clone();
                if self.followed_artists.contains_key(&bid) {
                    self.followed_artists.remove(&bid);
                    self.status_banner = Some(format!("Unfollowed {}", artist.name));
                } else {
                    let sub = if !artist.monthly_listeners.is_empty() {
                        artist.monthly_listeners.clone()
                    } else if !artist.subscribers.is_empty() {
                        format!("{} subscribers", artist.subscribers)
                    } else {
                        "Artist".to_string()
                    };
                    self.followed_artists.insert(
                        bid.clone(),
                        YouTubeMusicEntity {
                            kind: lastwave_innertube::YouTubeEntityKind::Artist,
                            name: artist.name.clone(),
                            artist: artist.name.clone(),
                            subtitle: sub,
                            browse_id: bid,
                            playlist_id: String::new(),
                            artwork_url: artist.artwork_url.clone(),
                        },
                    );
                    self.status_banner = Some(format!("Following {}", artist.name));
                }
                if let Ok(json) = serde_json::to_string(&self.followed_artists) {
                    self.db.kv_set("followed_artists_v1", &json);
                }
                Task::none()
            }
            Message::PlaylistLoaded(res) => {
                if let Ok(pl) = res {
                    let art = self.maybe_fetch_artwork(&pl.artwork_url);
                    let hero = self.maybe_fetch_hero_artwork(&pl.artwork_url);
                    let extra = self.prefetch_collection_track_covers(&pl.tracks, 36);
                    let cur_nav = self.nav;
                    self.navigate_to(cur_nav, DetailView::Playlist(pl));
                    let mut tasks = vec![self.reset_track_list_scroll()];
                    if let Some(task) = art {
                        tasks.push(task);
                    }
                    if let Some(task) = hero {
                        tasks.push(task);
                    }
                    tasks.extend(extra);
                    return Task::batch(tasks);
                }
                Task::none()
            }
            Message::BackFromDetail => {
                if self.now_playing_menu_open {
                    self.now_playing_menu_open = false;
                } else if self.context_menu.is_some() {
                    self.context_menu = None;
                } else if self.command_palette_open {
                    self.command_palette_open = false;
                } else if let Some((_, prev_target)) = self.nav_back.last()
                    && *prev_target != DetailTarget::None
                {
                    let (prev_nav, prev_target) = self.nav_back.pop().unwrap();
                    self.nav_forward
                        .push((self.nav, DetailTarget::from_detail(&self.detail)));
                    return self.restore_history_entry(prev_nav, prev_target);
                } else {
                    let cur = std::mem::replace(&mut self.detail, DetailView::None);
                    self.stash_recent_detail(cur);
                    self.sync_detail_queue();
                    trim_glibc_heap();
                    let mut tasks = vec![self.reset_track_list_scroll()];
                    tasks.extend(self.prefetch_active_route_artwork());
                    return Task::batch(tasks);
                }
                Task::none()
            }
            Message::PlayTrack(queue, index) => {
                self.context_menu = None;
                self.pending_resume_ms = None;
                self.autoplay_pool.clear();
                let Some(track) = queue.get(index).cloned() else {
                    return Task::none();
                };
                self.radio_seeds.clear();
                self.radio_inflight_seed = None;
                self.endless_radio_pending_advance = false;
                if Arc::ptr_eq(&queue, &self.search_queue) {
                    self.audio.set_queue(vec![track.clone()], 0);
                } else {
                    self.audio.set_queue(queue.as_ref().clone(), index);
                }
                self.sync_snap_queue();
                self.refresh_snap();
                self.sync_jam_queue_now();
                self.start_playing_track(track)
            }
            Message::QueueRowAction(action, queue, index) => {
                let Some(track) = queue.get(index).cloned() else {
                    return Task::none();
                };
                match action {
                    RowTrackAction::Like => {
                        self.toggle_like_track(&track);
                        Task::none()
                    }
                    RowTrackAction::Download => self.download_track_item(track),
                }
            }
            Message::PlayNext(track) => {
                self.context_menu = None;
                self.queue_undo_cleared = None;
                self.queue_flash_until = Some(Instant::now() + Duration::from_millis(650));
                let (started_empty, to_play) = self.audio.insert_play_next(track.clone());
                if started_empty {
                    self.pending_resume_ms = None;
                    if let Some(t) = to_play {
                        self.sync_snap_queue();
                        self.refresh_snap();
                        return self.start_playing_track(t);
                    }
                    return Task::none();
                }
                self.sync_snap_queue();
                self.refresh_snap();
                self.persist_session_now();
                self.sync_jam_queue_now();
                self.status_banner = Some(format!("Playing \"{}\" next", track.title));
                Task::none()
            }
            Message::QueueTrack(track) => {
                self.context_menu = None;
                self.queue_undo_cleared = None;
                self.queue_flash_until = Some(Instant::now() + Duration::from_millis(650));
                let (started_empty, to_play) = self.audio.add_to_queue(track.clone());
                if started_empty {
                    self.pending_resume_ms = None;
                    if let Some(t) = to_play {
                        self.sync_snap_queue();
                        self.refresh_snap();
                        return self.start_playing_track(t);
                    }
                    return Task::none();
                }
                self.sync_snap_queue();
                self.refresh_snap();
                self.persist_session_now();
                self.sync_jam_queue_now();
                self.status_banner = Some(format!("Added \"{}\" to queue", track.title));
                Task::none()
            }
            Message::StartSongStation(track) => {
                self.context_menu = None;
                self.pending_resume_ms = None;
                self.queue_undo_cleared = None;
                self.queue_flash_until = Some(Instant::now() + Duration::from_millis(650));
                self.radio_seeds.clear();
                self.radio_inflight_seed = None;
                self.endless_radio_pending_advance = false;
                let seed_key = track.queue_key();
                self.station_inflight_key = Some(seed_key.clone());
                self.audio.set_queue(vec![track.clone()], 0);
                self.sync_snap_queue();
                self.refresh_snap();
                self.status_banner = Some(format!("Building 30-song station from \"{}\"...", track.title));

                let play_task = self.start_playing_track(track.clone());
                let yt = self.innertube.clone();
                let sp_web = self.spotify_web.clone();
                let use_sp = self.prefs.is_spotify_connected();
                let sp_dc = self.prefs.lw_spotify_sp_dc.clone();
                let sp_secret = self.prefs.lw_spotify_otp_secret.clone();
                let sp_did = self.prefs.lw_spotify_device_id.clone();
                let exclusions = self.exclusions.clone();

                let station_task = Task::perform(
                    async move {
                        const TARGET_UPCOMING: usize = 29; // 1 seed + 29 = 30 songs total
                        let mut station: Vec<PlayableTrack> = Vec::with_capacity(TARGET_UPCOMING);
                        let mut tried_vids: HashSet<String> = HashSet::new();
                        let is_valid = |cand: &PlayableTrack, existing: &[PlayableTrack]| {
                            !exclusions.contains(&cand.queue_key())
                                && !is_disallowed_music_title(&cand.title, "")
                                && cand.queue_key() != track.queue_key()
                                && !is_radio_duplicate(cand, std::slice::from_ref(&track))
                                && !is_radio_duplicate(cand, existing)
                        };

                        if use_sp {
                            let sp = sp_web
                                .song_radio(
                                    &sp_dc,
                                    &sp_secret,
                                    &sp_did,
                                    &track.title,
                                    &track.artist,
                                    track.duration_ms,
                                )
                                .await;
                            for cand in sp {
                                if station.len() >= TARGET_UPCOMING {
                                    break;
                                }
                                if is_valid(&cand, &station) {
                                    station.push(cand);
                                }
                            }
                        }

                        let root_vid = if !track.video_id.is_empty() {
                            track.video_id.clone()
                        } else {
                            yt.find_best_match(&track.title, &track.artist, track.duration_ms)
                                .await
                                .map(|m| m.video_id)
                                .unwrap_or_default()
                        };

                        let mut hop_queue: Vec<String> = Vec::new();
                        if !root_vid.is_empty() {
                            hop_queue.push(root_vid);
                        }

                        // Up to 3 hops to reach 29 upcoming tracks (= 30 total songs).
                        for hop in 0..3 {
                            if station.len() >= TARGET_UPCOMING {
                                break;
                            }
                            let Some(vid) = hop_queue.get(hop).cloned() else {
                                break;
                            };
                            if !tried_vids.insert(vid.clone()) {
                                continue;
                            }
                            if let Ok(related) = yt.next_up_radio(&vid).await {
                                for cand in related {
                                    if station.len() >= TARGET_UPCOMING {
                                        break;
                                    }
                                    if is_valid(&cand, &station) {
                                        if !cand.video_id.is_empty()
                                            && !tried_vids.contains(&cand.video_id)
                                            && hop_queue.len() < 4
                                        {
                                            hop_queue.push(cand.video_id.clone());
                                        }
                                        station.push(cand);
                                    }
                                }
                            }
                        }

                        // Final fallback search if YouTube radio returned < 29 tracks.
                        if station.len() < TARGET_UPCOMING {
                            let query = format!(
                                "{} top songs",
                                primary_artist_name(&track.artist)
                            );
                            if let Ok(extra) = yt.search_songs(&query).await {
                                for cand in extra {
                                    if station.len() >= TARGET_UPCOMING {
                                        break;
                                    }
                                    if is_valid(&cand, &station) {
                                        station.push(cand);
                                    }
                                }
                            }
                        }

                        if station.is_empty() {
                            (
                                seed_key,
                                Err("Could not build station tracks from this song".into()),
                            )
                        } else {
                            (seed_key, Ok(station))
                        }
                    },
                    |(k, r)| Message::StationLoaded(k, r),
                );
                Task::batch([play_task, station_task])
            }
            Message::StationLoaded(seed_key, res) => {
                if self.station_inflight_key.as_deref() == Some(seed_key.as_str()) {
                    self.station_inflight_key = None;
                }
                match res {
                    Ok(tracks) => {
                        let total_station = 1 + tracks.len();
                        let tasks = self.prefetch_collection_track_covers(&tracks, 24);
                        self.audio.replace_upcoming(tracks);
                        self.sync_snap_queue();
                        self.refresh_snap();
                        self.persist_session_now();
                        self.sync_jam_queue_now();
                        self.status_banner = Some(format!("Station ready · {total_station} tracks"));
                        if !tasks.is_empty() {
                            return Task::batch(tasks);
                        }
                    }
                    Err(err) => {
                        self.status_banner = Some(err);
                    }
                }
                Task::none()
            }
            Message::ToggleLike(track) => {
                self.toggle_like_track(&track);
                Task::none()
            }
            Message::OpenTrackMenu(queue, index) => {
                let Some(track) = queue.get(index).cloned() else {
                    return Task::none();
                };
                let pos = load_cursor_pos();
                self.cursor_pos = pos;
                self.context_menu = Some(TrackContextMenu {
                    track,
                    queue,
                    index,
                    position: pos,
                    playlist_sublist_open: false,
                });
                Task::none()
            }
            Message::CloseTrackMenu => {
                self.context_menu = None;
                Task::none()
            }
            Message::ToggleContextPlaylistSublist => {
                if let Some(menu) = &mut self.context_menu {
                    menu.playlist_sublist_open = !menu.playlist_sublist_open;
                }
                Task::none()
            }
            Message::AddTrackToPlaylist(pid, track) => {
                self.context_menu = None;
                if let Some((pl_title, mut tracks)) = self
                    .playlists
                    .iter()
                    .find(|p| p.id == pid)
                    .map(|p| (p.title.clone(), p.tracks.clone()))
                {
                    if !tracks.iter().any(|t| t.queue_key() == track.queue_key()) {
                        tracks.push(track.clone());
                        let _ = self.db.update_playlist_tracks(pid, &tracks);
                        self.playlists = self.db.load_saved_playlists();
                        self.saved_playlist_queues = build_saved_playlist_queues(&self.playlists);
                        self.sync_detail_queue();
                    }
                    self.status_banner = Some(format!("Added \"{}\" to {}", track.title, pl_title));
                }
                Task::none()
            }
            Message::GoToAlbumOfTrack(track) => {
                self.context_menu = None;
                if !track.album_browse_id.is_empty() {
                    let yt = self.innertube.clone();
                    let bid = track.album_browse_id.clone();
                    return Task::perform(
                        async move { yt.browse_album(&bid).await.map_err(|e| e.to_string()) },
                        Message::AlbumLoaded,
                    );
                }
                let yt = self.innertube.clone();
                let artist_name = primary_artist_name(&track.artist);
                let album_name = track.album.trim().to_string();
                let title = track.title.clone();
                let fallback_q = if !album_name.is_empty() {
                    format!("{artist_name} {album_name}")
                } else {
                    format!("{artist_name} {title}")
                };
                Task::perform(
                    async move {
                        let target_album = if !album_name.is_empty() {
                            album_name
                        } else if let Some(matched) =
                            yt.find_best_match(&title, &artist_name, 0).await
                        {
                            matched.album
                        } else {
                            String::new()
                        };
                        if !target_album.is_empty() {
                            let q = format!("{artist_name} {target_album}");
                            if let Ok(albums) = yt.search_albums(&q).await {
                                if let Some(first) = albums
                                    .into_iter()
                                    .find(|e| e.browse_id.starts_with("MPRE"))
                                {
                                    return yt
                                        .browse_album(&first.browse_id)
                                        .await
                                        .map_err(|_| fallback_q.clone());
                                }
                            }
                        }
                        Err(fallback_q)
                    },
                    |res| match res {
                        Ok(album) => Message::AlbumLoaded(Ok(album)),
                        Err(q) => Message::AlbumDirectFallback(q),
                    },
                )
            }
            Message::GoToArtistOfTrack(track) => {
                self.context_menu = None;
                let artist_name = primary_artist_name(&track.artist);
                if artist_name.trim().is_empty() {
                    return Task::none();
                }
                let yt = self.innertube.clone();
                let query = artist_name.clone();
                Task::perform(
                    async move {
                        if let Ok(artists) = yt.search_artists(&query).await {
                            if let Some(first) = artists.into_iter().find(|e| e.browse_id.starts_with("UC")) {
                                return yt.browse_artist(&first.browse_id).await.map_err(|_| query.clone());
                            }
                        }
                        Err(query)
                    },
                    |res| match res {
                        Ok(artist) => Message::ArtistLoaded(Ok(artist)),
                        Err(q) => Message::ArtistDirectFallback(q),
                    },
                )
            }
            Message::ExcludeTrack(track) => {
                self.context_menu = None;
                self.db.add_exclusion(&track.title, &track.artist);
                self.exclusions = self.db.load_exclusion_keys();
                self.exclusion_rows = self.db.load_exclusions();
                self.status_banner = Some(format!("Hidden \"{}\" from recommendations", track.title));
                Task::none()
            }
            Message::RemoveExclusion(key) => {
                self.db.remove_exclusion(&key);
                self.exclusions = self.db.load_exclusion_keys();
                self.exclusion_rows = self.db.load_exclusions();
                Task::none()
            }
            Message::StreamResolved(track, res) => {
                let still_current = self
                    .snap
                    .current
                    .as_ref()
                    .map(|c| c.queue_key() == track.queue_key())
                    .unwrap_or(false);
                if !still_current {
                    return Task::none();
                }
                match res {
                    Ok(stream) => {
                        if !track.video_id.is_empty() {
                            self.audio.update_track_video_id(&track, &track.video_id);
                        }
                        let badge = if stream.cache_key.starts_with("jiosaavn:") {
                            format!("SAAVN · {}k", stream.bitrate_kbps)
                        } else {
                            stream.quality_badge()
                        };
                        self.audio.set_stream_metadata(
                            stream.audio_codec.clone(),
                            stream.bitrate_kbps,
                            stream.is_lossless,
                        );
                        self.audio.load_and_play_source(
                            track.clone(),
                            stream.url,
                            stream.request_headers,
                            stream.mime_type,
                            badge,
                        );
                        self.refresh_snap();
                        self.sync_discord_presence();
                        if self.prefs.lw_dynamic_accent {
                            self.top_fade_cache.clear();
                            self.bottom_fade_cache.clear();
                            self.eq_curve_cache.clear();
                        }
                        trim_glibc_heap();
                        self.send_now_playing(&track);
                        let mut tasks = Vec::new();
                        let resolved_art = self.resolved_track_artwork(&track).to_string();
                        if let Some(t) = self.maybe_fetch_artwork(&resolved_art) {
                            tasks.push(t);
                        }
                        if self.nav == NavDestination::NowPlaying {
                            if let Some(h) = self.maybe_fetch_hero_artwork(&resolved_art) {
                                tasks.push(h);
                            }
                        }
                        if self.right_panel == RightPanelKind::Lyrics
                            || self.nav == NavDestination::NowPlaying
                        {
                            tasks.push(self.ensure_lyrics_for_current());
                        }
                        let radio_task = self.maybe_refill_radio();
                        tasks.push(radio_task);
                        return Task::batch(tasks);
                    }
                    Err(err) => {
                        if !track.video_id.is_empty() && !self.stream_retried_for_current {
                            self.stream_retried_for_current = true;
                            self.innertube
                                .invalidate_stream(&track.video_id, Some(&self.db));
                            self.status_banner =
                                Some("YouTube stream expired/blocked — retrying...".into());
                            return self.start_playing_track_inner(track, false);
                        }
                        self.audio.set_loading(track, false, Some(err.clone()));
                        self.status_banner = Some(format!("Playback error: {err}"));
                        self.snap = self.audio.snapshot();
                        self.sync_discord_presence();
                    }
                }
                Task::none()
            }
            Message::RadioLoaded(seed_key, res) => {
                if self.radio_inflight_seed.as_deref() == Some(seed_key.as_str()) {
                    self.radio_inflight_seed = None;
                }
                let pending = std::mem::take(&mut self.endless_radio_pending_advance);
                match res {
                    Ok(radio_tracks) => {
                        self.autoplay_pool.make_contiguous();
                        let pool_slice = self.autoplay_pool.as_slices().0;
                        let current_key = self
                            .snap
                            .current
                            .as_ref()
                            .map(Self::autoplay_cooldown_key);
                        let mut fresh: Vec<PlayableTrack> = Vec::new();
                        for rt in radio_tracks {
                            if fresh.len() >= 12 {
                                break;
                            }
                            let cd_key = Self::autoplay_cooldown_key(&rt);
                            if self.exclusions.contains(&rt.queue_key())
                                || is_disallowed_music_title(&rt.title, "")
                                || current_key.as_deref() == Some(cd_key.as_str())
                                || self.autoplay_recent_history.iter().any(|k| k == &cd_key)
                                || is_radio_duplicate(&rt, &self.snap.queue)
                                || is_radio_duplicate(&rt, pool_slice)
                                || is_radio_duplicate(&rt, &fresh)
                            {
                                continue;
                            }
                            fresh.push(rt);
                        }
                        if !fresh.is_empty() {
                            let mut tasks = self.prefetch_collection_track_covers(&fresh, 6);
                            for rt in fresh {
                                if self.autoplay_pool.len() >= 20 {
                                    break;
                                }
                                self.autoplay_pool.push_back(rt);
                            }
                            if pending {
                                tasks.push(self.advance_next_track());
                            }
                            return if tasks.is_empty() {
                                Task::none()
                            } else {
                                Task::batch(tasks)
                            };
                        }
                        if pending {
                            self.status_banner = Some("No more similar tracks found.".into());
                        }
                    }
                    Err(err) => {
                        if pending {
                            self.status_banner = Some(format!("Similar tracks unavailable: {err}"));
                        }
                    }
                }
                Task::none()
            }
            Message::TogglePlayPause => {
                if !self.audio.has_loaded_audio() {
                    if self.snap.is_loading {
                        return Task::none();
                    }
                    if let Some(track) = self.snap.current.clone() {
                        return self.start_playing_track(track);
                    }
                    return Task::none();
                }
                self.audio.toggle_play_pause();
                self.refresh_snap();
                self.sync_discord_presence();
                self.persist_session_now();
                Task::none()
            }
            Message::NextTrack => {
                self.pending_resume_ms = None;
                self.advance_next_track()
            }
            Message::PrevTrack => {
                self.advance_prev_track()
            }
            Message::SeekChanged(ms) => {
                self.seek_preview_ms = None;
                self.seek_or_stage_resume(ms.max(0.0) as u64);
                self.sync_discord_presence();
                Task::none()
            }
            Message::VolumeChanged(v) => {
                self.audio.set_volume(v);
                self.prefs.lw_volume = v;
                if v > 0.01 {
                    self.pre_mute_volume = v;
                }
                self.prefs_dirty_at = Some(Instant::now());
                self.snap = self.audio.snapshot();
                Task::none()
            }
            Message::ToggleMute => {
                let target = if self.prefs.lw_volume > 0.01 {
                    self.pre_mute_volume = self.prefs.lw_volume;
                    0.0
                } else {
                    self.pre_mute_volume.max(0.25)
                };
                self.audio.set_volume(target);
                self.prefs.lw_volume = target;
                let _ = self.prefs.save_default();
                self.snap = self.audio.snapshot();
                Task::none()
            }
            Message::ToggleShuffle => {
                self.audio.toggle_shuffle();
                self.snap = self.audio.snapshot();
                self.sync_jam_queue_now();
                Task::none()
            }
            Message::CycleRepeat => {
                self.audio.cycle_repeat();
                self.snap = self.audio.snapshot();
                Task::none()
            }
            Message::SeekDeltaSecs(delta_secs) => {
                if let Some(cur) = self.snap.current.as_ref() {
                    let max_ms = self.snap.duration_ms.max(cur.duration_ms) as i64;
                    let cur_ms = self.snap.position_ms as i64;
                    let next_ms = (cur_ms + delta_secs * 1000).clamp(0, max_ms.max(0)) as u64;
                    self.seek_preview_ms = None;
                    self.seek_or_stage_resume(next_ms);
                    self.sync_discord_presence();
                }
                Task::none()
            }
            Message::VolumeDelta(delta) => {
                let next = (self.prefs.lw_volume + delta).clamp(0.0, 1.0);
                self.audio.set_volume(next);
                self.prefs.lw_volume = next;
                if next > 0.01 {
                    self.pre_mute_volume = next;
                }
                self.prefs_dirty_at = Some(Instant::now());
                self.snap = self.audio.snapshot();
                Task::none()
            }
            Message::LikeCurrentTrack => {
                if let Some(track) = self.snap.current.clone() {
                    self.toggle_like_track(&track);
                }
                Task::none()
            }
            Message::ToggleNowPlaying => {
                if self.nav == NavDestination::NowPlaying {
                    if let Some((prev_nav, prev_target)) = self.nav_back.pop() {
                        self.nav_forward
                            .push((self.nav, DetailTarget::from_detail(&self.detail)));
                        let task = self.restore_history_entry(prev_nav, prev_target);
                        self.persist_session_now();
                        return task;
                    }
                    self.navigate_to(NavDestination::Home, DetailView::None);
                    return self.reset_track_list_scroll();
                }
                if self.snap.current.is_some() {
                    self.navigate_to(NavDestination::NowPlaying, DetailView::None);
                    self.lyrics_auto_follow = true;
                    self.lyrics_last_active_idx = None;
                    let mut tasks = vec![
                        self.reset_track_list_scroll(),
                        self.ensure_lyrics_for_current(),
                        self.scroll_now_playing_lyrics_to_active(),
                    ];
                    if let Some(url) = self
                        .snap
                        .current
                        .as_ref()
                        .map(|t| self.resolved_track_artwork(t).to_string())
                    {
                        if let Some(h) = self.maybe_fetch_hero_artwork(&url) {
                            tasks.push(h);
                        }
                    }
                    return Task::batch(tasks);
                }
                Task::none()
            }
            Message::JumpQueue(idx) => {
                if let Some(track) = self.audio.jump_queue_index(idx) {
                    self.pending_resume_ms = None;
                    self.jam_last_track_key.clear();
                    self.sync_snap_queue();
                    self.refresh_snap();
                    self.sync_jam_queue_now();
                    return self.start_playing_track(track);
                }
                Task::none()
            }
            Message::RemoveQueue(idx) => {
                if !self.queue_locked && idx < self.snap.queue.len() {
                    let (removed_current, replacement) = self.audio.remove_queue_at(idx);
                    self.sync_snap_queue();
                    self.refresh_snap();
                    self.persist_session_now();
                    self.sync_jam_queue_now();
                    if removed_current {
                        self.pending_resume_ms = None;
                        if let Some(next_track) = replacement {
                            return self.start_playing_track(next_track);
                        } else {
                            self.audio.stop_and_clear();
                            self.sync_snap_queue();
                            self.refresh_snap();
                            self.persist_session_now();
                        }
                    }
                }
                Task::none()
            }
            Message::ToggleQueueLock => {
                self.queue_locked = !self.queue_locked;
                Task::none()
            }
            Message::ClearQueue => {
                if !self.queue_locked {
                    let removed = self.audio.clear_upcoming_returning();
                    self.sync_snap_queue();
                    self.refresh_snap();
                    self.persist_session_now();
                    self.sync_jam_queue_now();
                    trim_glibc_heap();
                    if !removed.is_empty() {
                        let count = removed.len();
                        self.queue_undo_cleared = Some((removed, Instant::now()));
                        self.status_banner = Some(format!("Cleared {count} upcoming tracks"));
                    }
                }
                Task::none()
            }
            Message::UndoClearQueue => {
                if let Some((tracks, _)) = self.queue_undo_cleared.take() {
                    if !tracks.is_empty() {
                        let count = tracks.len();
                        self.audio.replace_upcoming(tracks);
                        self.queue_flash_until = Some(Instant::now() + Duration::from_millis(650));
                        self.sync_snap_queue();
                        self.refresh_snap();
                        self.persist_session_now();
                        self.sync_jam_queue_now();
                        self.status_banner = Some(format!("Restored {count} tracks to queue"));
                    }
                }
                Task::none()
            }
            Message::QueueFilterChanged(q) => {
                self.queue_filter = q;
                Task::none()
            }
            Message::SaveQueueAsPlaylist => {
                if !self.snap.queue.is_empty() {
                    let base = self
                        .snap
                        .current
                        .as_ref()
                        .map(|t| format!("{} Mix", t.title))
                        .unwrap_or_else(|| "Saved Queue".to_string());
                    let sub = format!("{} queued tracks", self.snap.queue.len());
                    if let Ok(id) = self.db.create_playlist(&base, &sub, "queue", &self.snap.queue) {
                        self.playlists = self.db.load_saved_playlists();
                        self.saved_playlist_queues = build_saved_playlist_queues(&self.playlists);
                        self.status_banner = Some(format!("Saved queue as \"{base}\""));
                        let tasks = self.prefetch_sidebar_playlist_covers(32);
                        self.navigate_to(NavDestination::Playlists, DetailView::SavedPlaylist(id));
                        return Task::batch(tasks);
                    }
                }
                Task::none()
            }
            Message::ShufflePlayQueue(queue) => {
                if !queue.is_empty() {
                    self.context_menu = None;
                    self.pending_resume_ms = None;
                    self.autoplay_pool.clear();
                    self.radio_seeds.clear();
                    self.radio_inflight_seed = None;
                    self.endless_radio_pending_advance = false;
                    self.audio.set_queue(queue.as_ref().clone(), 0);
                    if !self.snap.shuffle_enabled {
                        self.audio.toggle_shuffle();
                    }
                    self.sync_snap_queue();
                    self.refresh_snap();
                    self.sync_jam_queue_now();
                    let start_idx = if self.snap.queue.len() > 1 {
                        let seed = SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .map(|d| d.subsec_nanos() as usize)
                            .unwrap_or(1);
                        seed % self.snap.queue.len()
                    } else {
                        0
                    };
                    if start_idx > 0 {
                        if let Some(chosen) = self.audio.jump_queue_index(start_idx) {
                            self.sync_snap_queue();
                            self.refresh_snap();
                            self.sync_jam_queue_now();
                            return self.start_playing_track(chosen);
                        }
                    }
                    if let Some(first) = self.snap.queue.first().cloned() {
                        return self.start_playing_track(first);
                    }
                }
                Task::none()
            }
            Message::QueueAllTracks(queue) => {
                if !queue.is_empty() {
                    self.queue_undo_cleared = None;
                    self.queue_flash_until = Some(Instant::now() + Duration::from_millis(650));
                    let was_empty = self.snap.queue.is_empty();
                    if was_empty {
                        self.audio.set_queue(queue.as_ref().clone(), 0);
                        self.sync_snap_queue();
                        self.refresh_snap();
                        self.sync_jam_queue_now();
                        if let Some(first) = self.snap.queue.first().cloned() {
                            return self.start_playing_track(first);
                        }
                    } else {
                        for t in queue.iter() {
                            let _ = self.audio.add_to_queue(t.clone());
                        }
                        self.sync_snap_queue();
                        self.refresh_snap();
                        self.persist_session_now();
                        self.sync_jam_queue_now();
                        self.status_banner = Some(format!("Added {} tracks to queue", queue.len()));
                    }
                }
                Task::none()
            }
            Message::SelectLibraryFilter(filter) => {
                self.library_filter = filter;
                Task::none()
            }
            Message::LyricsLoaded(key, res) => {
                if key == self.lyrics_for_key {
                    self.lyrics_loading = false;
                    if let Ok(r) = res {
                        self.lyrics_stanzas = assemble_stanzas(&r.lines);
                        self.lyrics = Some(r);
                        self.lyrics_auto_follow = true;
                        self.lyrics_last_active_idx = None;
                        if self.nav == NavDestination::NowPlaying {
                            return self.scroll_now_playing_lyrics_to_active();
                        }
                    }
                }
                Task::none()
            }
            Message::SelectLyricsProvider(pid) => {
                if pid == LyricsProviderId::Auto {
                    self.lyrics_preferred = LyricsProviderId::Auto;
                    self.lyrics_excludes.clear();
                } else {
                    if let Some(cur_src) = self.lyrics.as_ref().and_then(|l| LyricsProviderId::from_source_label(&l.source)) {
                        if cur_src != pid {
                            self.lyrics_excludes.insert(cur_src);
                        }
                    }
                    self.lyrics_preferred = pid;
                }
                self.lyrics_for_key.clear();
                self.ensure_lyrics_for_current()
            }
            Message::RetryLyricsAnotherSource => {
                if let Some(cur_src) = self.lyrics.as_ref().and_then(|l| LyricsProviderId::from_source_label(&l.source)) {
                    self.lyrics_excludes.insert(cur_src);
                }
                self.lyrics_for_key.clear();
                self.ensure_lyrics_for_current()
            }
            Message::AdjustLyricsOffsetMs(delta) => {
                self.prefs.lw_lyrics_offset_ms =
                    (self.prefs.lw_lyrics_offset_ms + delta).clamp(-10_000, 10_000);
                self.prefs_dirty_at = Some(Instant::now());
                self.scroll_now_playing_lyrics_to_active()
            }
            Message::ToggleNowPlayingLyricsVisible => {
                self.prefs.lw_now_playing_lyrics_visible = !self.prefs.lw_now_playing_lyrics_visible;
                let _ = self.prefs.save_default();
                Task::none()
            }
            Message::ToggleLyricsGlow => {
                self.prefs.lw_lyrics_glow = !self.prefs.lw_lyrics_glow;
                let _ = self.prefs.save_default();
                Task::none()
            }
            Message::ToggleAnimationsEnabled => {
                self.prefs.lw_animations_enabled = !self.prefs.lw_animations_enabled;
                if !self.prefs.lw_animations_enabled {
                    self.right_panel_anim_at = None;
                    self.right_panel_closing = None;
                }
                let _ = self.prefs.save_default();
                Task::none()
            }
            Message::CycleLyricsTextSize => {
                let s = self.prefs.lw_lyrics_font_scale;
                self.prefs.lw_lyrics_font_scale = if s < 0.92 {
                    1.0
                } else if s < 1.10 {
                    1.20
                } else {
                    0.85
                };
                let _ = self.prefs.save_default();
                Task::none()
            }
            Message::ToggleNowPlayingMenu => {
                self.now_playing_menu_open = !self.now_playing_menu_open;
                Task::none()
            }
            Message::CloseNowPlayingMenu => {
                self.now_playing_menu_open = false;
                Task::none()
            }
            Message::ToggleWindowFullscreen => {
                self.window_fullscreen = !self.window_fullscreen;
                let mode = if self.window_fullscreen {
                    iced::window::Mode::Fullscreen
                } else {
                    iced::window::Mode::Windowed
                };
                iced::window::get_latest().and_then(move |id| iced::window::change_mode(id, mode))
            }
            Message::ArtworkLoaded(url, payload_opt) => {
                self.artwork_inflight.remove(&url);
                if let Some(payload) = payload_opt {
                    let handle = match payload {
                        ArtworkPayload::Rgba(w, h, rgba) => {
                            if !self.artwork_tints.contains_key(&url) {
                                if let Some(tint) = extract_cover_tint_rgba(&rgba) {
                                    self.store_artwork_tint(&url, tint);
                                }
                            }
                            iced_image::Handle::from_rgba(w, h, rgba)
                        }
                        ArtworkPayload::Bytes(bytes) => iced_image::Handle::from_bytes(bytes),
                    };
                    if !self.artwork_cache.contains_key(&url) {
                        self.artwork_order.push_back(url.clone());
                    }
                    self.artwork_cache.insert(url, handle);
                    self.trim_artwork_cache(72);
                    trim_glibc_heap();
                }
                Task::none()
            }
            Message::HeroArtworkLoaded(url, payload_opt) => {
                if self.hero_artwork_inflight.as_deref() == Some(url.as_str()) {
                    self.hero_artwork_inflight = None;
                }
                if let Some(payload) = payload_opt {
                    let handle = match payload {
                        ArtworkPayload::Rgba(w, h, rgba) => {
                            if let Some(tint) = extract_cover_tint_rgba(&rgba) {
                                self.store_artwork_tint(&url, tint);
                            }
                            iced_image::Handle::from_rgba(w, h, rgba)
                        }
                        ArtworkPayload::Bytes(bytes) => iced_image::Handle::from_bytes(bytes),
                    };
                    self.hero_artwork = Some((url, handle));
                    trim_glibc_heap();
                }
                Task::none()
            }
            Message::ToggleEqEnabled => {
                self.prefs.lw_eq_enabled = !self.prefs.lw_eq_enabled;
                self.apply_eq();
                Task::none()
            }
            Message::SelectEqPreset(name) => {
                if let Some(preset) = EqualizerPresets::by_name(&name) {
                    self.prefs.lw_eq_preset = preset.name.to_string();
                    self.prefs.lw_eq_bands_db = preset.gains_db;
                    self.prefs.lw_eq_enabled = preset.name != "Default";
                    self.apply_eq();
                }
                Task::none()
            }
            Message::EqBandChanged(idx, val) => {
                if idx < 10 {
                    self.prefs.lw_eq_bands_db[idx] = val.clamp(-EQ_MAX_GAIN_DB, EQ_MAX_GAIN_DB);
                    self.prefs.lw_eq_preset = EqualizerPresets::CUSTOM_NAME.to_string();
                    self.prefs.lw_eq_enabled = true;
                    self.apply_eq();
                }
                Task::none()
            }
            Message::SelectHeadphoneProfile(id) => {
                self.prefs.lw_headphone_profile_id = id;
                self.apply_eq();
                Task::none()
            }
            Message::SelectQualityTier(tier) => {
                self.prefs.lw_lossless_quality = tier.code();
                let _ = self.prefs.save_default();
                Task::none()
            }
            Message::SelectDownloadQuality(tier) => {
                self.prefs.lw_download_quality = tier.code();
                let _ = self.prefs.save_default();
                Task::none()
            }
            Message::DownloadDirChanged(dir) => {
                self.prefs.lw_download_dir = dir;
                self.prefs_dirty_at = Some(Instant::now());
                Task::none()
            }
            Message::ToggleDownloadEmbedLyrics => {
                self.prefs.lw_download_embed_lyrics = !self.prefs.lw_download_embed_lyrics;
                let _ = self.prefs.save_default();
                Task::none()
            }
            Message::TogglePreferLossless => {
                self.prefs.lw_prefer_lossless_streaming = !self.prefs.lw_prefer_lossless_streaming;
                let _ = self.prefs.save_default();
                Task::none()
            }
            Message::ToggleJioSaavn => {
                self.prefs.lw_jiosaavn_enabled = !self.prefs.lw_jiosaavn_enabled;
                let _ = self.prefs.save_default();
                Task::none()
            }
            Message::ToggleBitPerfect => {
                self.prefs.lw_bit_perfect = !self.prefs.lw_bit_perfect;
                self.audio.set_bit_perfect(self.prefs.lw_bit_perfect);
                self.snap = self.audio.snapshot();
                let _ = self.prefs.save_default();
                Task::none()
            }
            Message::ToggleExclusiveOutput => {
                self.prefs.lw_exclusive_output = !self.prefs.lw_exclusive_output;
                let _ = self.prefs.save_default();
                Task::none()
            }
            Message::SelectOutputDevice(dev_id) => {
                self.prefs.lw_audio_device_id = dev_id.clone();
                self.audio.set_preferred_output_device(if dev_id.is_empty() {
                    None
                } else {
                    Some(&dev_id)
                });
                self.snap = self.audio.snapshot();
                let _ = self.prefs.save_default();
                Task::none()
            }
            Message::RefreshDevices => Task::perform(
                async move {
                    tokio::task::spawn_blocking(enumerate_output_devices)
                        .await
                        .unwrap_or_default()
                },
                Message::OutputDevicesLoaded,
            ),
            Message::OutputDevicesLoaded(devs) => {
                self.output_devices = devs;
                Task::none()
            }
            Message::LocalTracksLoaded(tracks) => {
                self.local_queue = Arc::new(tracks.clone());
                self.local_tracks = tracks;
                Task::none()
            }
            Message::SelectSettingsSection(sec) => {
                self.settings_section = sec;
                self.cache_stats = self.db.snapshot_cache_stats();
                self.exclusion_rows = self.db.load_exclusions();
                self.persist_session_now();
                Task::none()
            }
            Message::SettingsSearchChanged(q) => {
                self.settings_search = q;
                Task::none()
            }
            Message::ToggleCloseToTray => {
                self.prefs.lw_close_to_tray = !self.prefs.lw_close_to_tray;
                let _ = self.prefs.save_default();
                Task::none()
            }
            Message::ToggleVerboseLogging => {
                self.prefs.lw_verbose_logs = !self.prefs.lw_verbose_logs;
                let _ = self.prefs.save_default();
                Task::none()
            }
            Message::ExportBackup => {
                let path = AppDatabase::default_data_dir().join("rustwave-backup.json");
                let mut clean_prefs = self.prefs.clone();
                clean_prefs.lw_lastfm_api_key.clear();
                clean_prefs.lw_lastfm_api_secret.clear();
                clean_prefs.lw_sessionkey.clear();
                clean_prefs.lw_spotify_sp_dc.clear();
                clean_prefs.lw_spotify_otp_secret.clear();
                clean_prefs.lw_lb_token.clear();
                let bundle = serde_json::json!({
                    "prefs": clean_prefs,
                    "playlists": self.playlists,
                    "liked_tracks": self.liked_tracks,
                });
                match serde_json::to_string_pretty(&bundle)
                    .map_err(|e| e.to_string())
                    .and_then(|s| std::fs::write(&path, s).map_err(|e| e.to_string()))
                {
                    Ok(()) => {
                        self.status_banner = Some(format!("Exported backup to {}", path.display()));
                    }
                    Err(e) => {
                        self.status_banner = Some(format!("Backup export failed: {e}"));
                    }
                }
                Task::none()
            }
            Message::ImportBackup => {
                let primary = AppDatabase::default_data_dir().join("rustwave-backup.json");
                let path = if primary.is_file() {
                    primary
                } else {
                    AppDatabase::default_data_dir().join("lastwave-backup.json")
                };
                match std::fs::read_to_string(&path)
                    .map_err(|e| e.to_string())
                    .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).map_err(|e| e.to_string()))
                {
                    Ok(v) => {
                        if let Some(p) = v.get("prefs").and_then(|x| serde_json::from_value::<Prefs>(x.clone()).ok()) {
                            self.prefs = p;
                            let _ = self.prefs.save_default();
                        }
                        if let Some(pls) = v.get("playlists").and_then(|x| serde_json::from_value::<Vec<SavedPlaylist>>(x.clone()).ok()) {
                            for pl in pls {
                                let _ = self.db.create_playlist(&pl.title, &pl.subtitle, &pl.mode, &pl.tracks);
                            }
                            self.playlists = self.db.load_saved_playlists();
                            self.saved_playlist_queues = build_saved_playlist_queues(&self.playlists);
                            self.sync_detail_queue();
                        }
                        if let Some(likes) = v.get("liked_tracks").and_then(|x| serde_json::from_value::<Vec<PlayableTrack>>(x.clone()).ok()) {
                            for t in likes {
                                if !self.liked_keys.contains(&t.queue_key()) {
                                    let _ = self.db.toggle_liked(&t);
                                }
                            }
                            self.liked_tracks = self.db.load_liked_tracks();
                            self.liked_queue = Arc::new(self.liked_tracks.clone());
                            self.liked_keys = self.db.load_liked_keys();
                        }
                        self.status_banner = Some(format!("Imported backup from {}", path.display()));
                    }
                    Err(e) => {
                        self.status_banner = Some(format!("Backup import error ({}): {e}", path.display()));
                    }
                }
                Task::none()
            }
            Message::ClearCachedData => {
                self.db.clear_snapshot_cache();
                self.cache_stats = self.db.snapshot_cache_stats();
                self.status_banner = Some("Cleared snapshot cache".into());
                Task::none()
            }
            Message::ToggleCrossfade => {
                self.prefs.lw_crossfade_enabled = !self.prefs.lw_crossfade_enabled;
                self.audio.set_crossfade_ms(if self.prefs.lw_crossfade_enabled {
                    self.prefs.lw_crossfade_seconds * 1000
                } else {
                    0
                });
                let _ = self.prefs.save_default();
                Task::none()
            }
            Message::CrossfadeSecondsChanged(sec) => {
                self.prefs.lw_crossfade_seconds = sec.clamp(0, 12);
                self.audio.set_crossfade_ms(if self.prefs.lw_crossfade_enabled {
                    self.prefs.lw_crossfade_seconds * 1000
                } else {
                    0
                });
                let _ = self.prefs.save_default();
                Task::none()
            }
            Message::ToggleAutomix => {
                self.prefs.lw_automix_enabled = !self.prefs.lw_automix_enabled;
                let _ = self.prefs.save_default();
                Task::none()
            }
            Message::ToggleSkipSilence => {
                self.prefs.lw_skip_silence = !self.prefs.lw_skip_silence;
                let _ = self.prefs.save_default();
                Task::none()
            }
            Message::ToggleReplayGain => {
                self.prefs.lw_replay_gain_enabled = !self.prefs.lw_replay_gain_enabled;
                self.audio.set_replay_gain(self.prefs.lw_replay_gain_enabled);
                let _ = self.prefs.save_default();
                Task::none()
            }
            Message::PlaybackSpeedChanged(spd) => {
                let s = (spd * 20.0).round() / 20.0;
                self.prefs.lw_playback_speed = s.clamp(0.5, 2.0);
                self.audio.set_speed(self.prefs.lw_playback_speed);
                self.snap = self.audio.snapshot();
                self.prefs_dirty_at = Some(Instant::now());
                Task::none()
            }
            Message::ToggleWordByWordLyrics => {
                self.prefs.lw_word_by_word_lyrics = !self.prefs.lw_word_by_word_lyrics;
                let _ = self.prefs.save_default();
                self.lyrics_for_key.clear();
                self.ensure_lyrics_for_current()
            }
            Message::ToggleCharByCharLyrics => {
                self.prefs.lw_char_by_char_lyrics = !self.prefs.lw_char_by_char_lyrics;
                let _ = self.prefs.save_default();
                Task::none()
            }
            Message::SelectDefaultLyricsProvider(pid) => {
                self.prefs.lw_preferred_lyrics_provider = pid.id().to_string();
                self.lyrics_preferred = pid;
                let _ = self.prefs.save_default();
                self.lyrics_for_key.clear();
                self.ensure_lyrics_for_current()
            }
            Message::ToggleRomanizeLyrics => {
                self.prefs.lw_romanize_lyrics = !self.prefs.lw_romanize_lyrics;
                let _ = self.prefs.save_default();
                Task::none()
            }
            Message::ToggleTranslateLyrics => {
                self.prefs.lw_translate_lyrics = !self.prefs.lw_translate_lyrics;
                let _ = self.prefs.save_default();
                Task::none()
            }
            Message::TranslationLangChanged(lang) => {
                self.prefs.lw_translation_target_lang = lang;
                let _ = self.prefs.save_default();
                Task::none()
            }
            Message::SelectTheme(variant) => {
                self.prefs.lw_theme_variant = variant;
                if variant == ThemeVariant::Noctalia {
                    self.noctalia_load = load_noctalia_palette();
                }
                self.top_fade_cache.clear();
                self.bottom_fade_cache.clear();
                self.eq_curve_cache.clear();
                let _ = self.prefs.save_default();
                Task::none()
            }
            Message::SelectUiVibe(vibe) => {
                self.prefs.lw_ui_vibe = vibe;
                self.top_fade_cache.clear();
                self.bottom_fade_cache.clear();
                self.eq_curve_cache.clear();
                let _ = self.prefs.save_default();
                Task::none()
            }
            Message::NoctaliaAutoReload => {
                self.noctalia_load = load_noctalia_palette();
                self.noctalia_last_check = Instant::now();
                self.top_fade_cache.clear();
                self.bottom_fade_cache.clear();
                self.eq_curve_cache.clear();
                Task::none()
            }
            Message::ReloadNoctaliaTheme => {
                self.noctalia_load = load_noctalia_palette();
                self.top_fade_cache.clear();
                self.bottom_fade_cache.clear();
                self.eq_curve_cache.clear();
                self.status_banner = Some(match &self.noctalia_load {
                    Some(n) => format!(
                        "Reloaded Noctalia theme ({})",
                        n.source_path
                            .as_ref()
                            .map(|p| p.display().to_string())
                            .unwrap_or_else(|| "default".into())
                    ),
                    None => "Noctalia color file not found; using built-in fallback".into(),
                });
                Task::none()
            }
            Message::OpenSettingsSection(sec) => {
                self.navigate_to(NavDestination::Settings, DetailView::None);
                self.settings_section = sec;
                self.cache_stats = self.db.snapshot_cache_stats();
                self.exclusion_rows = self.db.load_exclusions();
                Task::none()
            }
            Message::SpotifySpDcInputChanged(v) => {
                self.spotify_sp_dc_input = v;
                Task::none()
            }
            Message::ConnectSpotifySpDc => {
                let raw = if self.spotify_sp_dc_input.trim().is_empty() {
                    self.prefs.lw_spotify_sp_dc.clone()
                } else {
                    self.spotify_sp_dc_input.clone()
                };
                let cleaned = clean_sp_dc(&raw);
                if cleaned.is_empty() || self.spotify_connecting {
                    if cleaned.is_empty() {
                        self.spotify_status =
                            Some("Paste your open.spotify.com sp_dc cookie first.".into());
                    }
                    return Task::none();
                }
                self.spotify_connecting = true;
                self.spotify_status = Some("Exchanging sp_dc cookie for Web Player token...".into());
                let auth = self.spotify_auth.clone();
                let remembered = self.prefs.lw_spotify_otp_secret.clone();
                Task::perform(
                    async move {
                        let (check, updated_secret) =
                            auth.verify_and_connect(&cleaned, &remembered).await;
                        (cleaned, check, updated_secret)
                    },
                    |(cookie, check, sec)| Message::SpotifyConnected(cookie, check, sec),
                )
            }
            Message::SpotifyConnected(cookie, check, updated_secret) => {
                self.spotify_connecting = false;
                match check {
                    SpotifySessionCheck::Ok => {
                        self.prefs.lw_spotify_sp_dc = cookie;
                        if let Some(sec) = updated_secret {
                            self.prefs.lw_spotify_otp_secret = sec;
                        }
                        if self.prefs.lw_spotify_device_id.trim().is_empty() {
                            self.prefs.lw_spotify_device_id = new_spotify_device_id();
                        }
                        let _ = self.prefs.save_default();
                        self.spotify_sp_dc_input.clear();
                        self.spotify_status =
                            Some("Spotify Web session verified — private playlists and Liked Songs unlocked.".into());
                        self.status_banner = Some("Connected to Spotify Web via sp_dc".into());
                        let mut tasks = vec![self.load_spotify_playlists_task()];
                        if self.prefs.lw_home_feed_mode != HomeFeedMode::Local {
                            tasks.push(self.load_spotify_home_task());
                        }
                        return Task::batch(tasks);
                    }
                    SpotifySessionCheck::Refused => {
                        self.spotify_status = Some(
                            "Spotify refused the cookie (expired or guest session). Copy a fresh sp_dc from open.spotify.com.".into(),
                        );
                    }
                    SpotifySessionCheck::Unreachable => {
                        self.spotify_status =
                            Some("Could not reach open.spotify.com to verify sp_dc.".into());
                    }
                    SpotifySessionCheck::Missing => {
                        self.spotify_status = Some("sp_dc cookie is empty.".into());
                    }
                }
                Task::none()
            }
            Message::DisconnectSpotify => {
                self.prefs.lw_spotify_sp_dc.clear();
                self.prefs.lw_spotify_otp_secret.clear();
                let _ = self.prefs.save_default();
                self.spotify_auth.invalidate();
                self.spotify_playlists.clear();
                self.spotify_home_sections.clear();
                self.spotify_home_error = None;
                self.spotify_sp_dc_input.clear();
                self.spotify_status = Some("Disconnected Spotify Web session.".into());
                self.status_banner = Some("Disconnected Spotify Web session".into());
                Task::none()
            }
            Message::LoadSpotifyPlaylists => self.load_spotify_playlists_task(),
            Message::SpotifyPlaylistsLoaded(res) => {
                self.spotify_loading_playlists = false;
                match res {
                    Ok(list) => {
                        let count = list.len();
                        self.spotify_playlists = list;
                        self.spotify_status = Some(format!(
                            "Loaded {count} Spotify playlists / library collections."
                        ));
                    }
                    Err(e) => {
                        self.spotify_status = Some(format!("Spotify library load error: {e}"));
                        self.status_banner = Some(format!("Spotify error: {e}"));
                    }
                }
                Task::none()
            }
            Message::ImportSpotifyPlaylist(playlist_id, name) => {
                if self.playlist_importing || !self.prefs.is_spotify_connected() {
                    return Task::none();
                }
                self.playlist_importing = true;
                self.status_banner =
                    Some(format!("Importing \"{name}\" from Spotify & matching tracks..."));
                let web = self.spotify_web.clone();
                let sp_dc = self.prefs.lw_spotify_sp_dc.clone();
                let secret = self.prefs.lw_spotify_otp_secret.clone();
                let did = self.prefs.lw_spotify_device_id.clone();
                let yt = self.innertube.clone();
                let db = self.db.clone();
                Task::perform(
                    async move {
                        web.import_playlist_to_db(&sp_dc, &secret, &did, &playlist_id, &yt, &db)
                            .await
                            .map_err(|e| e.to_string())
                    },
                    Message::PlaylistImported,
                )
            }
            Message::ListenBrainzTokenInputChanged(v) => {
                self.lb_token_input = v;
                Task::none()
            }
            Message::ListenBrainzServerInputChanged(v) => {
                self.lb_server_input = v;
                Task::none()
            }
            Message::ToggleListenBrainzScrobbling => {
                self.prefs.lw_lb_scrobbling_enabled = !self.prefs.lw_lb_scrobbling_enabled;
                let _ = self.prefs.save_default();
                Task::none()
            }
            Message::ConnectListenBrainz => {
                if self.lb_connecting {
                    return Task::none();
                }
                let raw_token = if self.lb_token_input.trim().is_empty() {
                    self.prefs.lw_lb_token.clone()
                } else {
                    self.lb_token_input.clone()
                };
                let token = clean_lb_token(&raw_token);
                if token.is_empty() {
                    self.lb_status = Some("Paste your user token from listenbrainz.org/settings.".into());
                    return Task::none();
                }
                let server_raw = self.lb_server_input.trim().to_string();
                let normalized = if server_raw.is_empty() {
                    String::new()
                } else {
                    normalize_lb_server(&server_raw)
                };
                self.lb_connecting = true;
                self.lb_status = Some("Validating token with ListenBrainz...".into());
                let lb = self.lb_client.clone();
                Task::perform(
                    async move {
                        let res = lb
                            .validate_token(&token, &normalized)
                            .await
                            .map_err(|e| e.to_string());
                        (token, normalized, res)
                    },
                    |(token, server, res)| Message::ListenBrainzConnected(token, server, res),
                )
            }
            Message::ListenBrainzConnected(token, server, res) => {
                self.lb_connecting = false;
                match res {
                    Ok(user) => {
                        self.prefs.lw_lb_token = token;
                        self.prefs.lw_lb_user = user.clone();
                        self.prefs.lw_lb_server = server.clone();
                        let _ = self.prefs.save_default();
                        self.lb_token_input.clear();
                        self.lb_server_input = server.clone();
                        self.lb_stats = None;
                        self.lb_playlists.clear();
                        let label = if user.is_empty() {
                            "ListenBrainz".to_string()
                        } else {
                            format!("@{user}")
                        };
                        self.lb_status = Some(format!(
                            "Connected to {} as {label}.",
                            normalize_lb_server(&self.prefs.lw_lb_server)
                        ));
                        self.status_banner = Some(format!("Connected ListenBrainz ({label})"));
                        let mut tasks = vec![self.load_lb_stats_task(), self.load_lb_playlists_task()];
                        if self.lb_pending_count > 0 {
                            tasks.push(self.flush_lb_queue_task());
                        }
                        return Task::batch(tasks);
                    }
                    Err(err) => {
                        self.lb_status = Some(format!("ListenBrainz auth failed: {err}"));
                        self.status_banner = Some(format!("ListenBrainz error: {err}"));
                    }
                }
                Task::none()
            }
            Message::DisconnectListenBrainz => {
                self.prefs.lw_lb_token.clear();
                self.prefs.lw_lb_user.clear();
                self.prefs.lw_lb_server.clear();
                let _ = self.prefs.save_default();
                self.lb_token_input.clear();
                self.lb_server_input.clear();
                self.lb_stats = None;
                self.lb_stats_error = None;
                self.lb_playlists.clear();
                self.lb_status = Some("Disconnected ListenBrainz account.".into());
                self.status_banner = Some("Disconnected ListenBrainz".into());
                Task::none()
            }
            Message::FlushListenBrainzQueue => self.flush_lb_queue_task(),
            Message::ListenBrainzQueueFlushed(flushed, remaining) => {
                self.lb_pending_count = remaining;
                if flushed > 0 {
                    self.status_banner = Some(format!(
                        "Synced {flushed} queued ListenBrainz scrobble(s)"
                    ));
                }
                Task::none()
            }
            Message::ListenBrainzScrobbleResult(title, artist, album, duration_ms, ts, outcome) => {
                match outcome {
                    SubmitOutcome::Accepted => {
                        if self.lb_pending_count > 0 {
                            return self.flush_lb_queue_task();
                        }
                    }
                    SubmitOutcome::RetryableError => {
                        self.db
                            .enqueue_lb_listen(&title, &artist, &album, duration_ms, ts);
                        self.lb_pending_count = self.db.count_pending_lb_listens();
                    }
                    SubmitOutcome::RejectedPermanent => {}
                }
                Task::none()
            }
            Message::LoadListenBrainzStats => self.load_lb_stats_task(),
            Message::SelectListenBrainzRange(range) => {
                self.lb_range = range;
                self.load_lb_stats_task()
            }
            Message::ListenBrainzStatsLoaded(res) => {
                self.lb_stats_loading = false;
                match res {
                    Ok(stats) => {
                        self.lb_stats_error = None;
                        let mut tasks = Vec::new();
                        for url in stats
                            .recent
                            .iter()
                            .map(|r| &r.artwork_url)
                            .chain(stats.top_tracks.iter().map(|t| &t.artwork_url))
                            .chain(stats.top_releases.iter().map(|r| &r.artwork_url))
                            .take(14)
                        {
                            if let Some(t) = self.maybe_fetch_artwork(url) {
                                tasks.push(t);
                            }
                        }
                        self.lb_stats = Some(stats);
                        if !tasks.is_empty() {
                            return Task::batch(tasks);
                        }
                    }
                    Err(e) => {
                        self.lb_stats_error = Some(e);
                    }
                }
                Task::none()
            }
            Message::LoadListenBrainzPlaylists => self.load_lb_playlists_task(),
            Message::ListenBrainzPlaylistsLoaded(res) => {
                self.lb_loading_playlists = false;
                if let Ok(list) = res {
                    self.lb_playlists = list;
                }
                Task::none()
            }
            Message::ImportListenBrainzPlaylist(mbid, title) => {
                if self.playlist_importing || !self.prefs.is_listenbrainz_connected() {
                    return Task::none();
                }
                self.playlist_importing = true;
                self.status_banner = Some(format!("Importing \"{title}\" from ListenBrainz..."));
                let lb = self.lb_client.clone();
                let token = self.prefs.lw_lb_token.clone();
                let server = self.prefs.lw_lb_server.clone();
                let db = self.db.clone();
                Task::perform(
                    async move {
                        lb.import_playlist_to_db(&token, &server, &mbid, &db)
                            .await
                            .map_err(|e| e.to_string())
                    },
                    Message::ListenBrainzPlaylistImported,
                )
            }
            Message::ListenBrainzPlaylistImported(res) => {
                self.playlist_importing = false;
                match res {
                    Ok((title, count)) => {
                        self.playlists = self.db.load_saved_playlists();
                        self.saved_playlist_queues = build_saved_playlist_queues(&self.playlists);
                        self.status_banner = Some(format!(
                            "Imported \"{title}\" ({count} tracks) from ListenBrainz"
                        ));
                        let tasks = self.prefetch_sidebar_playlist_covers(12);
                        if !tasks.is_empty() {
                            return Task::batch(tasks);
                        }
                    }
                    Err(e) => {
                        self.status_banner = Some(format!("ListenBrainz import failed: {e}"));
                    }
                }
                Task::none()
            }
            Message::PlayTrackDirect(track) => {
                self.context_menu = None;
                self.pending_resume_ms = None;
                self.autoplay_pool.clear();
                self.radio_seeds.clear();
                self.radio_inflight_seed = None;
                self.endless_radio_pending_advance = false;
                self.audio.set_queue(vec![track.clone()], 0);
                self.sync_snap_queue();
                self.refresh_snap();
                self.sync_jam_queue_now();
                self.start_playing_track(track)
            }
            Message::SelectStatsRange(range) => {
                self.stats_range = range;
                self.stats_selected_day = None;
                self.stats_selected_day_plays.clear();
                self.stats = self.db.get_local_stats_summary_for_range(range);
                let tasks = self.prefetch_stats_artwork();
                if tasks.is_empty() {
                    Task::none()
                } else {
                    Task::batch(tasks)
                }
            }
            Message::RefreshStats => {
                self.stats = self.db.get_local_stats_summary_for_range(self.stats_range);
                if let Some(ref day) = self.stats_selected_day {
                    self.stats_selected_day_plays = self.db.load_plays_for_date(day);
                }
                let mut tasks = self.prefetch_stats_artwork();
                if self.prefs.is_listenbrainz_connected() && !self.lb_stats_loading {
                    tasks.push(self.load_lb_stats_task());
                }
                if tasks.is_empty() {
                    Task::none()
                } else {
                    Task::batch(tasks)
                }
            }
            Message::SelectStatsTab(tab) => {
                self.stats_tab = tab;
                let tasks = self.prefetch_stats_artwork();
                if tasks.is_empty() {
                    Task::none()
                } else {
                    Task::batch(tasks)
                }
            }
            Message::SetStatsSort(sort) => {
                self.stats_sort = sort;
                Task::none()
            }
            Message::StatsSearchChanged(q) => {
                self.stats_search = q;
                Task::none()
            }
            Message::ToggleStatsActivityMetric => {
                self.stats_activity_by_time = !self.stats_activity_by_time;
                Task::none()
            }
            Message::SelectStatsDay(day_opt) => {
                let next = if self.stats_selected_day == day_opt {
                    None
                } else {
                    day_opt
                };
                self.stats_selected_day_plays = next
                    .as_deref()
                    .map(|d| self.db.load_plays_for_date(d))
                    .unwrap_or_default();
                self.stats_selected_day = next;
                Task::none()
            }
            Message::PlayStatsTrack {
                title,
                artist,
                album,
                artwork_url,
                video_id,
            } => {
                let t = PlayableTrack {
                    title,
                    artist,
                    album,
                    artwork_url,
                    video_id,
                    playback_url: String::new(),
                    playback_mime_type: String::new(),
                    duration_ms: 0,
                    album_browse_id: String::new(),
                };
                self.context_menu = None;
                self.pending_resume_ms = None;
                self.radio_seeds.clear();
                self.radio_inflight_seed = None;
                self.endless_radio_pending_advance = false;
                self.audio.set_queue(vec![t.clone()], 0);
                self.sync_snap_queue();
                self.refresh_snap();
                self.start_playing_track(t)
            }
            Message::OpenStatsArtist(artist_name) => {
                let dummy = PlayableTrack::new("", &artist_name);
                self.update(Message::GoToArtistOfTrack(dummy))
            }
            Message::OpenStatsAlbum { album, artist } => {
                let mut dummy = PlayableTrack::new("", &artist);
                dummy.album = album;
                self.update(Message::GoToAlbumOfTrack(dummy))
            }
            Message::PlayStatsGenre(genre_name) => {
                let g_low = genre_name.to_lowercase();
                let queue: Vec<PlayableTrack> = self
                    .stats
                    .rich_tracks
                    .iter()
                    .filter(|t| {
                        let blob = format!("{} {} {}", t.title, t.artist, t.album).to_lowercase();
                        blob.contains(&g_low)
                            || self
                                .stats
                                .rich_genres
                                .iter()
                                .find(|g| g.name.eq_ignore_ascii_case(&genre_name))
                                .is_some_and(|g| {
                                    g.artists
                                        .iter()
                                        .any(|a| t.artist.to_lowercase().contains(&a.to_lowercase()))
                                })
                    })
                    .take(30)
                    .map(|t| PlayableTrack {
                        title: t.title.clone(),
                        artist: t.artist.clone(),
                        album: t.album.clone(),
                        artwork_url: t.artwork_url.clone(),
                        video_id: t.video_id.clone(),
                        playback_url: String::new(),
                        playback_mime_type: String::new(),
                        duration_ms: (t.duration_ms / t.plays.max(1) as i64).max(0) as u64,
                        album_browse_id: String::new(),
                    })
                    .collect();
                if let Some(first) = queue.first().cloned() {
                    self.pending_resume_ms = None;
                    self.radio_seeds.clear();
                    self.radio_inflight_seed = None;
                    self.endless_radio_pending_advance = false;
                    self.audio.set_queue(queue, 0);
                    self.sync_snap_queue();
                    self.refresh_snap();
                    return self.start_playing_track(first);
                }
                self.nav = NavDestination::Search;
                self.detail = DetailView::None;
                self.sync_detail_queue();
                self.search_filter = SearchFilter::Songs;
                self.search_query = genre_name;
                self.run_search()
            }
            Message::ToggleDynamicAccent => {
                self.prefs.lw_dynamic_accent = !self.prefs.lw_dynamic_accent;
                self.top_fade_cache.clear();
                self.bottom_fade_cache.clear();
                self.eq_curve_cache.clear();
                let _ = self.prefs.save_default();
                Task::none()
            }
            Message::ToggleWavyProgressBar => {
                self.prefs.lw_wavy_progress_bar = !self.prefs.lw_wavy_progress_bar;
                let _ = self.prefs.save_default();
                Task::none()
            }
            Message::SelectNowPlayingStyle(style) => {
                self.prefs.lw_now_playing_style = style;
                let _ = self.prefs.save_default();
                Task::none()
            }
            Message::SelectMiniPlayerStyle(style) => {
                self.prefs.lw_mini_style = style;
                let _ = self.prefs.save_default();
                Task::none()
            }
            Message::UiScaleChanged(scale) => {
                let snapped = (scale * 20.0).round() / 20.0;
                self.prefs.lw_ui_scale = snapped.clamp(0.8, 1.4);
                let _ = self.prefs.save_default();
                Task::none()
            }
            Message::ToggleDiscordRpc => {
                self.prefs.lw_discord_rpc_enabled = !self.prefs.lw_discord_rpc_enabled;
                let _ = self.prefs.save_default();
                self.sync_discord_presence();
                Task::none()
            }
            Message::ToggleMpris => {
                self.prefs.lw_mpris_enabled = !self.prefs.lw_mpris_enabled;
                if self.prefs.lw_mpris_enabled && self.mpris_sub_gen == 0 {
                    let rx = spawn_mpris_service(self.audio.clone());
                    *MPRIS_SHARED_RX.lock() = Some(rx);
                    self.mpris_sub_gen = 1;
                }
                let _ = self.prefs.save_default();
                Task::none()
            }
            Message::ToggleAutoplay => {
                self.prefs.lw_autoplay_similar = !self.prefs.lw_autoplay_similar;
                let _ = self.prefs.save_default();
                if !self.prefs.lw_autoplay_similar {
                    self.autoplay_pool.clear();
                    self.endless_radio_pending_advance = false;
                    return Task::none();
                }
                self.maybe_refill_radio()
            }
            Message::ToggleScrobbling => {
                self.prefs.lw_scrobbling_enabled = !self.prefs.lw_scrobbling_enabled;
                let _ = self.prefs.save_default();
                Task::none()
            }
            Message::DisconnectLastFm => {
                self.prefs.lw_sessionkey.clear();
                self.prefs.lw_username.clear();
                let _ = self.prefs.save_default();
                self.status_banner = Some("Disconnected Last.fm session".into());
                Task::none()
            }
            Message::ToggleExperimentalCanvas => {
                self.prefs.lw_experimental_canvas_visualizer =
                    !self.prefs.lw_experimental_canvas_visualizer;
                let _ = self.prefs.save_default();
                Task::none()
            }
            Message::NewPlaylistTitleChanged(t) => {
                self.new_playlist_title = t;
                Task::none()
            }
            Message::CreatePlaylist => {
                let title = self.new_playlist_title.trim();
                if !title.is_empty() {
                    let _ = self.db.create_playlist(title, "Custom playlist", "custom", &[]);
                    self.new_playlist_title.clear();
                    self.playlists = self.db.load_saved_playlists();
                    self.saved_playlist_queues = build_saved_playlist_queues(&self.playlists);
                }
                Task::none()
            }
            Message::DeletePlaylist(id) => {
                self.db.delete_playlist(id);
                self.playlists = self.db.load_saved_playlists();
                self.saved_playlist_queues = build_saved_playlist_queues(&self.playlists);
                if matches!(self.detail, DetailView::SavedPlaylist(pid) if pid == id) {
                    self.detail = DetailView::None;
                    self.sync_detail_queue();
                }
                Task::none()
            }
            Message::OpenSavedPlaylist(id) => {
                let cur_nav = self.nav;
                self.navigate_to(cur_nav, DetailView::SavedPlaylist(id));
                let mut tasks = vec![self.reset_track_list_scroll()];
                if let Some(pl) = self.playlists.iter().find(|p| p.id == id).cloned() {
                    let custom_or_first = {
                        let c = self.resolved_playlist_cover(&pl);
                        if !c.is_empty() {
                            Some(c.to_string())
                        } else {
                            pl.tracks
                                .iter()
                                .map(|t| self.resolved_track_artwork(t).trim().to_string())
                                .find(|u| !u.is_empty())
                        }
                    };
                    if let Some(hero_src) = custom_or_first {
                        if let Some(t) = self.maybe_fetch_artwork(&hero_src) {
                            tasks.push(t);
                        }
                        if let Some(hero) = self.maybe_fetch_hero_artwork(&hero_src) {
                            tasks.push(hero);
                        }
                    }
                    tasks.extend(self.prefetch_collection_track_covers(&pl.tracks, 36));
                }
                Task::batch(tasks)
            }
            Message::AddTrackToFirstPlaylist(track) => {
                self.add_track_to_first_playlist(&track);
                Task::none()
            }
            Message::PlaylistImportUrlChanged(u) => {
                self.playlist_import_url = u;
                Task::none()
            }
            Message::ImportPlaylistFromLink => {
                let raw = self.playlist_import_url.trim().to_string();
                if raw.is_empty() || self.playlist_importing {
                    return Task::none();
                }
                self.playlist_importing = true;
                self.status_banner = Some("Importing playlist & matching tracks...".into());
                let yt = self.innertube.clone();
                let db = self.db.clone();
                Task::perform(
                    async move {
                        import_playlist_from_link(&yt, &db, &raw)
                            .await
                            .map_err(|e| e.to_string())
                    },
                    Message::PlaylistImported,
                )
            }
            Message::PlaylistImported(res) => {
                self.playlist_importing = false;
                match res {
                    Ok(report) => {
                        self.playlist_import_url.clear();
                        self.playlists = self.db.load_saved_playlists();
                        self.saved_playlist_queues = build_saved_playlist_queues(&self.playlists);
                        self.navigate_to(
                            NavDestination::Playlists,
                            DetailView::SavedPlaylist(report.playlist_id),
                        );
                        self.status_banner = Some(format!(
                            "Imported \"{}\" from {} ({}/{} tracks matched)",
                            report.title,
                            report.source.label(),
                            report.matched_count,
                            report.total_rows
                        ));
                        let mut tasks = vec![self.reset_track_list_scroll()];
                        if let Some(pl) = self.playlists.iter().find(|p| p.id == report.playlist_id).cloned() {
                            tasks.extend(self.prefetch_collection_track_covers(&pl.tracks, 36));
                        }
                        tasks.extend(self.prefetch_sidebar_playlist_covers(32));
                        return Task::batch(tasks);
                    }
                    Err(e) => {
                        self.status_banner = Some(format!("Playlist import error: {e}"));
                    }
                }
                Task::none()
            }
            Message::LocalFolderInputChanged(p) => {
                self.local_folder_input = p;
                Task::none()
            }
            Message::AddLocalFolder => {
                let p = self.local_folder_input.trim();
                if !p.is_empty() {
                    self.db.add_local_folder(p);
                    self.local_folder_input.clear();
                    self.local_folders = self.db.local_folders();
                    let folders = self.local_folders.clone();
                    return Task::perform(
                        async move {
                            tokio::task::spawn_blocking(move || scan_local_folders(&folders))
                                .await
                                .unwrap_or_default()
                        },
                        Message::LocalTracksLoaded,
                    );
                }
                Task::none()
            }
            Message::ScanLocalLibrary => {
                let folders = self.local_folders.clone();
                self.status_banner = Some("Scanning local music folders...".into());
                Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || scan_local_folders(&folders))
                            .await
                            .unwrap_or_default()
                    },
                    Message::LocalTracksLoaded,
                )
            }
            Message::DownloadTrack(track) => self.download_track_item(track),
            Message::DownloadCompleted(res) => {
                match res {
                    Ok(dt) => {
                        self.downloaded_tracks = self.db.load_downloaded_tracks();
                        self.downloaded_queue = build_downloaded_queue(&self.downloaded_tracks);
                        self.status_banner = Some(format!("Downloaded {}", dt.title));
                    }
                    Err(e) => {
                        self.status_banner = Some(format!("Download failed: {e}"));
                    }
                }
                Task::none()
            }
            Message::PodcastUrlChanged(u) => {
                self.podcast_url_input = u;
                Task::none()
            }
            Message::FetchPodcast => {
                let url = self.podcast_url_input.trim().to_string();
                if url.is_empty() {
                    return Task::none();
                }
                self.podcast_loading = true;
                Task::perform(
                    async move { fetch_podcast_feed(&url).await.map_err(|e| e.to_string()) },
                    Message::PodcastFetched,
                )
            }
            Message::PodcastFetched(res) => {
                self.podcast_loading = false;
                match res {
                    Ok(feed) => {
                        self.podcast_url_input.clear();
                        self.podcast_feeds.push(feed);
                        self.podcast_queues = build_podcast_queues(&self.podcast_feeds);
                    }
                    Err(e) => {
                        self.status_banner = Some(format!("Podcast RSS error: {e}"));
                    }
                }
                Task::none()
            }
            Message::LastFmKeyChanged(k) => {
                self.prefs.lw_lastfm_api_key = k;
                self.sync_lastfm_client();
                self.prefs_dirty_at = Some(Instant::now());
                Task::none()
            }
            Message::LastFmSecretChanged(s) => {
                self.prefs.lw_lastfm_api_secret = s;
                self.sync_lastfm_client();
                self.prefs_dirty_at = Some(Instant::now());
                Task::none()
            }
            Message::SaveLastFmKeys => {
                self.sync_lastfm_client();
                self.prefs_dirty_at = None;
                let _ = self.prefs.save_default();
                self.status_banner = Some("Saved Last.fm API credentials".into());
                Task::none()
            }
            Message::AddonUrlInputChanged(u) => {
                self.addon_url_input = u;
                Task::none()
            }
            Message::AddAddonUrl => {
                let u = self.addon_url_input.trim().to_string();
                if !u.is_empty() && !self.prefs.lw_addon_urls.contains(&u) {
                    self.prefs.lw_addon_urls.push(u);
                    self.addon_url_input.clear();
                    let _ = self.prefs.save_default();
                }
                Task::none()
            }
            Message::RemoveAddonUrl(url) => {
                self.prefs.lw_addon_urls.retain(|u| u != &url);
                let _ = self.prefs.save_default();
                Task::none()
            }
            Message::JamRoomInputChanged(c) => {
                self.jam_room_code = c;
                Task::none()
            }
            Message::JamNameChanged(name) => {
                self.jam_name_input = name.clone();
                self.prefs.lw_jam_display_name = name;
                let _ = self.prefs.save_default();
                Task::none()
            }
            Message::JamServerChanged(srv) => {
                self.jam_server_input = srv.clone();
                self.prefs.lw_jam_server_url = srv;
                let _ = self.prefs.save_default();
                Task::none()
            }
            Message::JamToggleCollaborative => {
                self.jam_collaborative = !self.jam_collaborative;
                Task::none()
            }
            Message::JamToggleAllowBrowser => {
                self.jam_allow_browser = !self.jam_allow_browser;
                Task::none()
            }
            Message::JamCreateRoom => {
                self.jam.create_room(
                    &self.jam_server_input,
                    &self.jam_name_input,
                    self.jam_collaborative,
                    self.jam_allow_browser,
                );
                self.jam_snap = self.jam.snapshot();
                self.jam_last_queue_key.clear();
                Task::none()
            }
            Message::JamJoinRoom(code_override) => {
                let target = if code_override.trim().is_empty() {
                    self.jam_room_code.clone()
                } else {
                    code_override
                };
                self.jam.join_room(&self.jam_server_input, &target, &self.jam_name_input);
                self.jam_snap = self.jam.snapshot();
                self.jam_last_queue_key.clear();
                Task::none()
            }
            Message::JamLeaveRoom => {
                self.jam.leave();
                self.jam_snap = self.jam.snapshot();
                self.jam_reply_to = None;
                self.jam_chat_input.clear();
                self.pending_jam_seek_ms = None;
                self.sync_discord_presence();
                self.fetch_jam_counts_task()
            }
            Message::JamChatInputChanged(txt) => {
                self.jam_chat_input = txt;
                Task::none()
            }
            Message::JamSendChat => {
                let text = self.jam_chat_input.trim().to_string();
                if !text.is_empty() {
                    let reply_id = self.jam_reply_to.as_ref().map(|r| r.0.as_str());
                    self.jam.send_chat(&text, reply_id);
                    self.jam_chat_input.clear();
                    self.jam_reply_to = None;
                    self.jam_snap = self.jam.snapshot();
                }
                Task::none()
            }
            Message::JamSetReply(rep) => {
                self.jam_reply_to = rep;
                Task::none()
            }
            Message::JamGrantHost(uid) => {
                self.jam.grant_host(&uid);
                Task::none()
            }
            Message::JamRevokeHost(uid) => {
                self.jam.revoke_host(&uid);
                Task::none()
            }
            Message::JamTransferAdmin(uid) => {
                self.jam.transfer_admin(&uid);
                Task::none()
            }
            Message::JamToggleWebGuests => {
                let next = !self.jam_snap.web_guests;
                self.jam.set_web_guests(next);
                Task::none()
            }
            Message::JamCopyInvite => {
                let code = self.jam_snap.room_code.clone();
                if code.is_empty() {
                    return Task::none();
                }
                let link = JamClient::invite_link(&self.jam_server_input, &code);
                self.status_banner = Some(format!("Copied Jam invite link: {link}"));
                iced::clipboard::write(link)
            }
            Message::JamClearNotice => {
                self.jam.clear_notice();
                self.jam_snap = self.jam.snapshot();
                Task::none()
            }
            Message::JamRefreshCounts => self.fetch_jam_counts_task(),
            Message::JamCountsLoaded(counts) => {
                self.jam_room_counts = counts;
                Task::none()
            }
            Message::JamTrackMatched(track, pos_ms, is_playing) => {
                let now = Self::jam_now_ms();
                let tkey = if !track.video_id.is_empty() {
                    track.video_id.clone()
                } else {
                    track.title.clone()
                };
                self.jam_quiet_until_ms = now + 2600;
                self.jam_last_track_key = tkey;
                self.jam_last_playing = Some(is_playing);
                self.jam_last_pos_ms = pos_ms;
                self.jam_last_wall_ms = now;
                self.pending_jam_seek_ms = Some((track.queue_key(), pos_ms, !is_playing));
                let mut tasks = self.sync_local_queue_with_jam(track.clone());
                tasks.push(self.start_playing_track(track));
                Task::batch(tasks)
            }
            Message::PickPlaylistCover(playlist_id) => {
                Task::perform(
                    async move {
                        let res = pick_and_copy_custom_cover(&format!("pl_{playlist_id}")).await;
                        (playlist_id, res)
                    },
                    |(id, res)| Message::CustomPlaylistCoverSaved(id, res),
                )
            }
            Message::ClearPlaylistCover(playlist_id) => {
                if let Some(old) = self.custom_playlist_covers.remove(&playlist_id) {
                    let _ = std::fs::remove_file(&old);
                    self.artwork_cache.remove(&old);
                    if self.hero_artwork.as_ref().is_some_and(|(u, _)| u == &old) {
                        self.hero_artwork = None;
                    }
                    if let Ok(json) = serde_json::to_string(&self.custom_playlist_covers) {
                        self.db.kv_set("custom_playlist_covers_v1", &json);
                    }
                    self.status_banner = Some("Reset playlist cover to default mosaic".into());
                }
                Task::none()
            }
            Message::CustomPlaylistCoverSaved(playlist_id, res) => {
                match res {
                    Ok(Some(path)) => {
                        if let Some(old) = self.custom_playlist_covers.insert(playlist_id, path.clone()) {
                            if old != path {
                                let _ = std::fs::remove_file(&old);
                            }
                        }
                        if let Ok(json) = serde_json::to_string(&self.custom_playlist_covers) {
                            self.db.kv_set("custom_playlist_covers_v1", &json);
                        }
                        self.status_banner = Some("Updated playlist thumbnail".into());
                        let mut tasks = Vec::new();
                        if let Some(t) = self.maybe_fetch_artwork(&path) {
                            tasks.push(t);
                        }
                        if let Some(h) = self.maybe_fetch_hero_artwork(&path) {
                            tasks.push(h);
                        }
                        return if tasks.is_empty() {
                            Task::none()
                        } else {
                            Task::batch(tasks)
                        };
                    }
                    Ok(None) => {}
                    Err(e) => {
                        self.status_banner = Some(format!("Could not update cover: {e}"));
                    }
                }
                Task::none()
            }
            Message::PickTrackCover(track) => {
                self.context_menu = None;
                let track_key = track.queue_key();
                Task::perform(
                    async move {
                        let slug = format!("trk_{}", short_key_hash(&track_key));
                        let res = pick_and_copy_custom_cover(&slug).await;
                        (track_key, res)
                    },
                    |(k, res)| Message::CustomTrackCoverSaved(k, res),
                )
            }
            Message::ClearTrackCover(track) => {
                self.context_menu = None;
                let key = track.queue_key();
                if let Some(old) = self.custom_track_covers.remove(&key) {
                    let _ = std::fs::remove_file(&old);
                    self.artwork_cache.remove(&old);
                    if self.hero_artwork.as_ref().is_some_and(|(u, _)| u == &old) {
                        self.hero_artwork = None;
                    }
                    if let Ok(json) = serde_json::to_string(&self.custom_track_covers) {
                        self.db.kv_set("custom_track_covers_v1", &json);
                    }
                    self.status_banner = Some(format!("Reset cover for \"{}\"", track.title));
                }
                Task::none()
            }
            Message::CustomTrackCoverSaved(track_key, res) => {
                match res {
                    Ok(Some(path)) => {
                        if let Some(old) = self.custom_track_covers.insert(track_key, path.clone()) {
                            if old != path {
                                let _ = std::fs::remove_file(&old);
                            }
                        }
                        if let Ok(json) = serde_json::to_string(&self.custom_track_covers) {
                            self.db.kv_set("custom_track_covers_v1", &json);
                        }
                        self.status_banner = Some("Updated custom track thumbnail".into());
                        let mut tasks = Vec::new();
                        if let Some(t) = self.maybe_fetch_artwork(&path) {
                            tasks.push(t);
                        }
                        if let Some(h) = self.maybe_fetch_hero_artwork(&path) {
                            tasks.push(h);
                        }
                        return if tasks.is_empty() {
                            Task::none()
                        } else {
                            Task::batch(tasks)
                        };
                    }
                    Ok(None) => {}
                    Err(e) => {
                        self.status_banner = Some(format!("Could not update track cover: {e}"));
                    }
                }
                Task::none()
            }
        }
    }

    pub(crate) fn is_liked(&self, track: &PlayableTrack) -> bool {
        self.liked_keys.contains(&track.queue_key())
    }

    fn stash_recent_detail(&mut self, detail: DetailView) {
        if matches!(detail, DetailView::None | DetailView::SavedPlaylist(_)) {
            return;
        }
        let target = DetailTarget::from_detail(&detail);
        self.recent_detail_cache.retain(|d| !target.matches(d));
        self.recent_detail_cache.push_back(detail);
        while self.recent_detail_cache.len() > 2 {
            self.recent_detail_cache.pop_front();
        }
    }

    fn take_recent_detail(&mut self, target: &DetailTarget) -> Option<DetailView> {
        let idx = self
            .recent_detail_cache
            .iter()
            .position(|d| target.matches(d))?;
        self.recent_detail_cache.remove(idx)
    }

    fn run_periodic_eviction(&mut self) {
        self.last_active_eviction = Instant::now();
        self.trim_artwork_cache(48);
        self.recent_detail_cache.clear();
        if self.nav != NavDestination::NowPlaying {
            self.top_fade_cache.clear();
            self.bottom_fade_cache.clear();
            if matches!(self.detail, DetailView::None) {
                self.hero_artwork = None;
            }
        }
        if !matches!(self.detail, DetailView::Artist(_)) {
            self.artist_banner = None;
        }
        if self.right_panel != RightPanelKind::Equalizer {
            self.eq_curve_cache.clear();
        }
        if self.prefs.lw_home_feed_mode == HomeFeedMode::Spotify
            && !self.prefs.lw_home_include_yt
            && !self.home_shelves.is_empty()
        {
            self.home_shelves.clear();
            self.home_shelves.shrink_to_fit();
            self.home_shelf_queues.clear();
            self.home_shelf_queues.shrink_to_fit();
        } else if self.prefs.lw_home_feed_mode == HomeFeedMode::YouTube
            && !self.spotify_home_sections.is_empty()
        {
            self.spotify_home_sections.clear();
            self.spotify_home_sections.shrink_to_fit();
        }
        if self.radio_seeds.len() > 64 {
            self.radio_seeds.clear();
        }
        self.db.checkpoint_wal();
        trim_glibc_heap();
    }

    fn restore_history_entry(&mut self, dest: NavDestination, target: DetailTarget) -> Task<Message> {
        let cur = std::mem::replace(&mut self.detail, DetailView::None);
        self.stash_recent_detail(cur);
        self.now_playing_menu_open = false;
        if let Some(cached) = self.take_recent_detail(&target) {
            self.nav = dest;
            self.detail = cached;
            self.sync_detail_queue();
            let mut tasks = vec![self.reset_track_list_scroll()];
            let detail_clone = self.detail.clone();
            match &detail_clone {
                DetailView::Album(a) => {
                    if let Some(h) = self.maybe_fetch_hero_artwork(&a.artwork_url) {
                        tasks.push(h);
                    }
                }
                DetailView::Playlist(p) => {
                    if let Some(h) = self.maybe_fetch_hero_artwork(&p.artwork_url) {
                        tasks.push(h);
                    }
                }
                DetailView::Artist(artist) => {
                    tasks.extend(self.prefetch_artist_assets(artist));
                }
                DetailView::SavedPlaylist(_) | DetailView::None => {}
            }
            trim_glibc_heap();
            return Task::batch(tasks);
        }
        self.nav = dest;
        match target {
            DetailTarget::None => {
                self.detail = DetailView::None;
                self.sync_detail_queue();
                trim_glibc_heap();
                let mut tasks = vec![self.reset_track_list_scroll()];
                if self.nav == NavDestination::NowPlaying {
                    self.lyrics_auto_follow = true;
                    self.lyrics_last_active_idx = None;
                    tasks.push(self.ensure_lyrics_for_current());
                    tasks.push(self.scroll_now_playing_lyrics_to_active());
                }
                tasks.extend(self.prefetch_active_route_artwork());
                Task::batch(tasks)
            }
            DetailTarget::SavedPlaylist(id) => {
                self.detail = DetailView::SavedPlaylist(id);
                self.sync_detail_queue();
                trim_glibc_heap();
                self.reset_track_list_scroll()
            }
            DetailTarget::Album(browse_id) => {
                self.detail = DetailView::None;
                self.sync_detail_queue();
                trim_glibc_heap();
                let yt = self.innertube.clone();
                Task::batch([
                    self.reset_track_list_scroll(),
                    Task::perform(
                        async move {
                            yt.browse_album(&browse_id)
                                .await
                                .map(DetailView::Album)
                                .map_err(|e| e.to_string())
                        },
                        move |r| Message::HistoryDetailRestored(dest, r),
                    ),
                ])
            }
            DetailTarget::Artist(browse_id) => {
                self.detail = DetailView::None;
                self.sync_detail_queue();
                trim_glibc_heap();
                let yt = self.innertube.clone();
                Task::batch([
                    self.reset_track_list_scroll(),
                    Task::perform(
                        async move {
                            yt.browse_artist(&browse_id)
                                .await
                                .map(DetailView::Artist)
                                .map_err(|e| e.to_string())
                        },
                        move |r| Message::HistoryDetailRestored(dest, r),
                    ),
                ])
            }
            DetailTarget::Playlist(id) => {
                self.detail = DetailView::None;
                self.sync_detail_queue();
                trim_glibc_heap();
                let yt = self.innertube.clone();
                Task::batch([
                    self.reset_track_list_scroll(),
                    Task::perform(
                        async move {
                            yt.browse_playlist(&id)
                                .await
                                .map(DetailView::Playlist)
                                .map_err(|e| e.to_string())
                        },
                        move |r| Message::HistoryDetailRestored(dest, r),
                    ),
                ])
            }
        }
    }

    fn navigate_to(&mut self, dest: NavDestination, detail: DetailView) {
        let changed = self.nav != dest || !same_detail_target(&self.detail, &detail);
        if changed {
            self.nav_back
                .push((self.nav, DetailTarget::from_detail(&self.detail)));
            if self.nav_back.len() > 32 {
                self.nav_back.remove(0);
            }
            self.nav_forward.clear();
        }
        let prev = std::mem::replace(&mut self.detail, detail);
        if !same_detail_target(&prev, &self.detail) {
            self.stash_recent_detail(prev);
        }
        self.nav = dest;
        self.now_playing_menu_open = false;
        if self.nav != NavDestination::NowPlaying && matches!(self.detail, DetailView::None) {
            self.hero_artwork = None;
        }
        self.sync_detail_queue();
        trim_glibc_heap();
    }

    fn sync_snap_queue(&mut self) {
        self.snap_queue_version = self.audio_meta_version;
        self.snap_queue = build_snap_queue(&self.snap);
    }

    fn refresh_snap(&mut self) {
        self.snap = self.audio.snapshot();
        let cur_ver = self.audio.meta_version();
        if self.snap_queue_version != cur_ver {
            self.audio_meta_version = cur_ver;
            self.sync_snap_queue();
        }
    }

    fn sync_detail_queue(&mut self) {
        self.detail_queue = match &self.detail {
            DetailView::Album(a) => Arc::new(a.tracks.clone()),
            DetailView::Artist(a) => Arc::new(a.songs.clone()),
            DetailView::Playlist(p) => Arc::new(p.tracks.clone()),
            DetailView::SavedPlaylist(id) => self
                .saved_playlist_queues
                .get(id)
                .cloned()
                .unwrap_or_else(empty_track_queue),
            DetailView::None => empty_track_queue(),
        };
        self.artist_video_queue = match &self.detail {
            DetailView::Artist(a) if !a.videos.is_empty() => Arc::new(a.videos.clone()),
            _ => empty_track_queue(),
        };
        if !matches!(self.detail, DetailView::Artist(_)) {
            self.artist_banner = None;
        }
    }

    pub(crate) fn artist_discography_items<'a>(
        &self,
        artist: &'a YtArtistPage,
    ) -> Vec<&'a YouTubeMusicEntity> {
        match self.artist_discography_tab {
            ArtistDiscographyTab::Albums => artist.albums.iter().collect(),
            ArtistDiscographyTab::SinglesAndEps => artist.singles.iter().collect(),
            ArtistDiscographyTab::PopularReleases => {
                let mut seen = HashSet::new();
                let mut out = Vec::with_capacity(artist.albums.len() + artist.singles.len());
                for item in artist.albums.iter().chain(artist.singles.iter()) {
                    let key = if !item.browse_id.is_empty() {
                        item.browse_id.as_str()
                    } else {
                        item.name.as_str()
                    };
                    if seen.insert(key) {
                        out.push(item);
                    }
                }
                out
            }
        }
    }

    pub(crate) fn artist_liked_tracks(&self, artist_name: &str) -> Vec<PlayableTrack> {
        let target = lastwave_core::primary_artist_name(artist_name)
            .trim()
            .to_lowercase();
        if target.is_empty() {
            return Vec::new();
        }
        self.liked_tracks
            .iter()
            .filter(|t| {
                let ta = t.artist.to_lowercase();
                let tp = lastwave_core::primary_artist_name(&t.artist)
                    .trim()
                    .to_lowercase();
                tp == target || ta.split([',', '&', '×']).any(|part| part.trim() == target)
            })
            .cloned()
            .collect()
    }

    fn prefetch_artist_discography(
        &mut self,
        artist: &YtArtistPage,
        limit: usize,
    ) -> Vec<Task<Message>> {
        let mut tasks = Vec::new();
        for ent in self.artist_discography_items(artist).into_iter().take(limit) {
            if let Some(t) = self.maybe_fetch_artwork(&ent.artwork_url) {
                tasks.push(t);
            }
        }
        tasks
    }

    fn prefetch_artist_assets(&mut self, artist: &YtArtistPage) -> Vec<Task<Message>> {
        let mut tasks = Vec::new();
        if let Some(t) = self.maybe_fetch_artwork(&artist.artwork_url) {
            tasks.push(t);
        }
        if let Some(h) = self.maybe_fetch_hero_artwork(&artist.artwork_url) {
            tasks.push(h);
        }
        if !artist.banner_url.is_empty()
            && self
                .artist_banner
                .as_ref()
                .map(|(u, _)| u != &artist.banner_url)
                .unwrap_or(true)
        {
            let banner_key = artist.banner_url.clone();
            let fetch_url = artist_banner_fetch_url(&banner_key);
            let http = shared_http_client().clone();
            tasks.push(Task::perform(
                async move {
                    let raw = match http
                        .get(&fetch_url)
                        .timeout(Duration::from_secs(10))
                        .send()
                        .await
                    {
                        Ok(r) if r.status().is_success() => r.bytes().await.ok().map(|b| b.to_vec()),
                        _ => None,
                    };
                    let handle = match raw {
                        Some(bytes) => tokio::task::spawn_blocking(move || downscale_banner(bytes))
                            .await
                            .ok()
                            .flatten(),
                        None => None,
                    };
                    (banner_key, handle)
                },
                |(u, h)| Message::ArtistBannerLoaded(u, h),
            ));
        }
        for t in artist.songs.iter().take(24) {
            if let Some(task) = self.maybe_fetch_artwork(&t.artwork_url) {
                tasks.push(task);
            }
        }
        tasks.extend(self.prefetch_artist_discography(artist, 24));
        for e in artist
            .featured_on
            .iter()
            .take(12)
            .chain(artist.artist_playlists.iter().take(12))
            .chain(artist.related_artists.iter().take(14))
        {
            if let Some(task) = self.maybe_fetch_artwork(&e.artwork_url) {
                tasks.push(task);
            }
        }
        for v in artist.videos.iter().take(12) {
            if let Some(task) = self.maybe_fetch_artwork(&v.artwork_url) {
                tasks.push(task);
            }
        }
        tasks
    }

    fn reset_track_list_scroll(&mut self) -> Task<Message> {
        self.track_scroll_y = 0.0;
        scrollable::scroll_to(
            self.track_scroll_id.clone(),
            scrollable::AbsoluteOffset { x: 0.0, y: 0.0 },
        )
    }

    fn toggle_right_panel(&mut self, kind: RightPanelKind) -> Task<Message> {
        if self.right_panel == kind {
            if self.prefs.lw_animations_enabled {
                self.right_panel_closing = Some(kind);
                self.right_panel_anim_at = Some(Instant::now());
            } else {
                self.right_panel_closing = None;
                self.right_panel_anim_at = None;
            }
            self.right_panel = RightPanelKind::None;
            self.persist_session_now();
            Task::none()
        } else {
            self.right_panel_closing = None;
            self.right_panel = kind;
            if self.prefs.lw_animations_enabled {
                self.right_panel_anim_at = Some(Instant::now());
            } else {
                self.right_panel_anim_at = None;
            }
            self.persist_session_now();
            match kind {
                RightPanelKind::Lyrics => self.ensure_lyrics_for_current(),
                RightPanelKind::Queue => {
                    let tasks = self.prefetch_upcoming_queue_artwork(24);
                    if tasks.is_empty() {
                        Task::none()
                    } else {
                        Task::batch(tasks)
                    }
                }
                _ => Task::none(),
            }
        }
    }

    /// Returns `(visible_kind, width_factor in 0.0..=1.0)` during panel open/close animations.
    pub(crate) fn visible_right_panel_state(&self) -> Option<(RightPanelKind, f32)> {
        if let Some(closing) = self.right_panel_closing {
            if let Some(started) = self.right_panel_anim_at {
                let raw = (started.elapsed().as_secs_f32() / 0.19).clamp(0.0, 1.0);
                let factor = (1.0 - raw).powi(3);
                if factor > 0.02 {
                    return Some((closing, factor));
                }
            }
            return None;
        }
        if self.right_panel == RightPanelKind::None {
            return None;
        }
        if !self.prefs.lw_animations_enabled {
            return Some((self.right_panel, 1.0));
        }
        let factor = if let Some(started) = self.right_panel_anim_at {
            let raw = (started.elapsed().as_secs_f32() / 0.19).clamp(0.0, 1.0);
            1.0 - (1.0 - raw).powi(3)
        } else {
            1.0
        };
        Some((self.right_panel, factor.clamp(0.05, 1.0)))
    }

    pub(crate) fn queue_flash_alpha(&self) -> f32 {
        let Some(until) = self.queue_flash_until else {
            return 0.0;
        };
        let now = Instant::now();
        if now >= until {
            return 0.0;
        }
        let rem = until.saturating_duration_since(now).as_secs_f32() / 0.65;
        rem.clamp(0.0, 1.0)
    }

    fn store_artwork_tint(&mut self, url: &str, color: iced::Color) {
        if self.artwork_tints.len() >= 64 && !self.artwork_tints.contains_key(url) {
            self.artwork_tints.clear();
        }
        self.artwork_tints.insert(url.to_string(), color);
    }

    pub(crate) fn tint_for_url(&self, c: crate::theme::UiColors, url: &str) -> iced::Color {
        let key = url.trim();
        if !key.is_empty() {
            if let Some(&col) = self.artwork_tints.get(key) {
                return col;
            }
        }
        c.accent
    }

    pub(crate) fn resolved_track_artwork<'a>(&'a self, track: &'a PlayableTrack) -> &'a str {
        if let Some(custom) = self.custom_track_covers.get(&track.queue_key()) {
            let trimmed = custom.trim();
            if !trimmed.is_empty() {
                return trimmed;
            }
        }
        track.artwork_url.trim()
    }

    pub(crate) fn resolved_playlist_cover<'a>(&'a self, pl: &'a SavedPlaylist) -> &'a str {
        if let Some(custom) = self.custom_playlist_covers.get(&pl.id) {
            let trimmed = custom.trim();
            if !trimmed.is_empty() {
                return trimmed;
            }
        }
        pl.tracks
            .iter()
            .map(|t| self.resolved_track_artwork(t))
            .find(|u| !u.is_empty())
            .unwrap_or("")
    }

    fn prefetch_sidebar_playlist_covers(&mut self, max_playlists: usize) -> Vec<Task<Message>> {
        let urls: Vec<String> = self
            .playlists
            .iter()
            .take(max_playlists)
            .filter_map(|pl| {
                let u = self.resolved_playlist_cover(pl).to_string();
                (!u.is_empty()).then_some(u)
            })
            .collect();
        let mut tasks = Vec::new();
        for u in urls {
            if let Some(t) = self.maybe_fetch_artwork(&u) {
                tasks.push(t);
            }
        }
        tasks
    }

    fn prefetch_collection_track_covers(
        &mut self,
        tracks: &[PlayableTrack],
        limit: usize,
    ) -> Vec<Task<Message>> {
        let mut seen = HashSet::new();
        let urls: Vec<String> = tracks
            .iter()
            .filter_map(|t| {
                let u = self.resolved_track_artwork(t).to_string();
                if u.is_empty() || !seen.insert(u.clone()) {
                    None
                } else {
                    Some(u)
                }
            })
            .take(limit)
            .collect();
        let mut tasks = Vec::new();
        for u in urls {
            if let Some(t) = self.maybe_fetch_artwork(&u) {
                tasks.push(t);
            }
        }
        tasks
    }

    fn prefetch_track_window(
        &mut self,
        tracks: &[PlayableTrack],
        start: usize,
        count: usize,
    ) -> Vec<Task<Message>> {
        if tracks.is_empty() {
            return Vec::new();
        }
        let s = start.min(tracks.len());
        self.prefetch_collection_track_covers(&tracks[s..], count)
    }

    fn prefetch_home_artwork(&mut self, max_urls: usize) -> Vec<Task<Message>> {
        let mut seen = HashSet::new();
        let mut urls: Vec<String> = Vec::new();
        for sec in &self.spotify_home_sections {
            for item in sec.items.iter().take(12) {
                let u = item.artwork_url.trim().to_string();
                if !u.is_empty() && seen.insert(u.clone()) {
                    urls.push(u);
                    if urls.len() >= max_urls {
                        break;
                    }
                }
            }
            if urls.len() >= max_urls {
                break;
            }
        }
        for t in self
            .home_local_recent
            .iter()
            .take(16)
            .chain(self.home_local_favorites.iter().take(16))
        {
            let u = self.resolved_track_artwork(t).trim().to_string();
            if !u.is_empty() && seen.insert(u.clone()) {
                urls.push(u);
                if urls.len() >= max_urls {
                    break;
                }
            }
        }
        for shelf in &self.home_shelves {
            for t in shelf.tracks.iter().take(8).chain(shelf.track_cards.iter().take(12)) {
                let u = t.artwork_url.trim().to_string();
                if !u.is_empty() && seen.insert(u.clone()) {
                    urls.push(u);
                    if urls.len() >= max_urls {
                        break;
                    }
                }
            }
            if urls.len() >= max_urls {
                break;
            }
            for e in shelf.entities.iter().take(12) {
                let u = e.artwork_url.trim().to_string();
                if !u.is_empty() && seen.insert(u.clone()) {
                    urls.push(u);
                    if urls.len() >= max_urls {
                        break;
                    }
                }
            }
            if urls.len() >= max_urls {
                break;
            }
        }
        let mut tasks = Vec::new();
        for u in urls {
            if let Some(t) = self.maybe_fetch_artwork(&u) {
                tasks.push(t);
            }
        }
        tasks
    }

    fn prefetch_upcoming_queue_artwork(&mut self, max_count: usize) -> Vec<Task<Message>> {
        let upcoming = self.audio.upcoming_indices();
        let urls: Vec<String> = upcoming
            .into_iter()
            .filter_map(|idx| {
                let t = self.snap.queue.get(idx)?;
                let u = t.artwork_url.trim().to_string();
                (!u.is_empty()).then_some(u)
            })
            .take(max_count)
            .collect();
        let mut tasks = Vec::new();
        for u in urls {
            if let Some(t) = self.maybe_fetch_artwork(&u) {
                tasks.push(t);
            }
        }
        tasks
    }

    fn prefetch_scrolled_window_artwork(&mut self) -> Vec<Task<Message>> {
        let view_h = if self.track_view_h > 80.0 {
            self.track_view_h
        } else {
            (self.window_size.height - 240.0).max(320.0)
        };
        let scroll_y = self.track_scroll_y.max(0.0);
        let pitch = match &self.detail {
            DetailView::Album(_) | DetailView::Playlist(_) | DetailView::SavedPlaylist(_) => 56.0,
            _ => 64.0,
        };
        let first = ((scroll_y / pitch).floor() as isize - 2).max(0) as usize;
        let visible_count = (view_h / pitch).ceil() as usize + 12;

        match &self.detail {
            DetailView::Album(_) | DetailView::Playlist(_) => {
                let q = Arc::clone(&self.detail_queue);
                self.prefetch_track_window(&q, first, visible_count)
            }
            DetailView::SavedPlaylist(id) => {
                if let Some(q) = self.saved_playlist_queues.get(id).cloned() {
                    self.prefetch_track_window(&q, first, visible_count)
                } else {
                    Vec::new()
                }
            }
            DetailView::Artist(artist) => {
                let artist_clone = artist.clone();
                let mut tasks = self.prefetch_track_window(&artist_clone.songs, first, visible_count);
                tasks.extend(self.prefetch_artist_discography(&artist_clone, 40));
                tasks
            }
            DetailView::None => match self.nav {
                NavDestination::Home => self.prefetch_home_artwork(64),
                NavDestination::Search => {
                    let q = Arc::clone(&self.search_queue);
                    self.prefetch_track_window(&q, first, visible_count)
                }
                NavDestination::LikedSongs => {
                    let q = Arc::clone(&self.liked_queue);
                    self.prefetch_track_window(&q, first, visible_count)
                }
                NavDestination::Library => {
                    let dq = Arc::clone(&self.downloaded_queue);
                    let lq = Arc::clone(&self.local_queue);
                    let mut tasks = self.prefetch_track_window(&dq, first, visible_count);
                    tasks.extend(self.prefetch_track_window(&lq, first, visible_count));
                    tasks
                }
                NavDestination::Playlists => self.prefetch_sidebar_playlist_covers(40),
                NavDestination::Stats => self.prefetch_stats_artwork(),
                _ => Vec::new(),
            },
        }
    }

    fn prefetch_active_route_artwork(&mut self) -> Vec<Task<Message>> {
        let mut tasks = Vec::new();
        match &self.detail {
            DetailView::Album(a) => {
                let u = a.artwork_url.clone();
                let tracks = a.tracks.clone();
                if let Some(t) = self.maybe_fetch_artwork(&u) {
                    tasks.push(t);
                }
                tasks.extend(self.prefetch_collection_track_covers(&tracks, 36));
            }
            DetailView::Playlist(p) => {
                let u = p.artwork_url.clone();
                let tracks = p.tracks.clone();
                if let Some(t) = self.maybe_fetch_artwork(&u) {
                    tasks.push(t);
                }
                tasks.extend(self.prefetch_collection_track_covers(&tracks, 36));
            }
            DetailView::SavedPlaylist(id) => {
                if let Some(q) = self.saved_playlist_queues.get(id).cloned() {
                    tasks.extend(self.prefetch_collection_track_covers(&q, 36));
                }
            }
            DetailView::Artist(a) => {
                let artist = a.clone();
                tasks.extend(self.prefetch_artist_assets(&artist));
            }
            DetailView::None => match self.nav {
                NavDestination::NowPlaying => {
                    if let Some(cur) = self.snap.current.clone() {
                        let u = self.resolved_track_artwork(&cur).to_string();
                        if let Some(t) = self.maybe_fetch_artwork(&u) {
                            tasks.push(t);
                        }
                        if let Some(h) = self.maybe_fetch_hero_artwork(&u) {
                            tasks.push(h);
                        }
                    }
                }
                NavDestination::Home => tasks.extend(self.prefetch_home_artwork(28)),
                NavDestination::Search => {
                    let q = Arc::clone(&self.search_queue);
                    tasks.extend(self.prefetch_collection_track_covers(&q, 36));
                    let ents: Vec<String> = self
                        .search_results
                        .entities
                        .iter()
                        .take(24)
                        .map(|e| e.artwork_url.clone())
                        .collect();
                    for u in ents {
                        if let Some(t) = self.maybe_fetch_artwork(&u) {
                            tasks.push(t);
                        }
                    }
                }
                NavDestination::LikedSongs => {
                    let q = Arc::clone(&self.liked_queue);
                    tasks.extend(self.prefetch_collection_track_covers(&q, 36));
                }
                NavDestination::Library => {
                    let dq = Arc::clone(&self.downloaded_queue);
                    let lq = Arc::clone(&self.local_queue);
                    tasks.extend(self.prefetch_collection_track_covers(&dq, 24));
                    tasks.extend(self.prefetch_collection_track_covers(&lq, 24));
                    tasks.extend(self.prefetch_sidebar_playlist_covers(32));
                }
                NavDestination::Playlists => {
                    tasks.extend(self.prefetch_sidebar_playlist_covers(40));
                }
                NavDestination::Stats => tasks.extend(self.prefetch_stats_artwork()),
                _ => {}
            },
        }
        tasks
    }

    fn toggle_like_track(&mut self, track: &PlayableTrack) {
        self.context_menu = None;
        let liked = self.db.toggle_liked(track);
        self.liked_tracks = self.db.load_liked_tracks();
        self.liked_queue = Arc::new(self.liked_tracks.clone());
        self.liked_keys = self.db.load_liked_keys();
        if self.prefs.lw_lb_scrobbling_enabled && self.prefs.is_listenbrainz_connected() {
            let lb = self.lb_client.clone();
            let token = self.prefs.lw_lb_token.clone();
            let server = self.prefs.lw_lb_server.clone();
            let artist = track.artist.clone();
            let title = track.title.clone();
            tokio::spawn(async move {
                let _ = lb.love_track(&token, &server, &artist, &title, liked).await;
            });
        }
        self.status_banner = Some(if liked {
            format!("Added \"{}\" to Liked Songs", track.title)
        } else {
            format!("Removed \"{}\" from Liked Songs", track.title)
        });
    }

    fn prefetch_stats_artwork(&mut self) -> Vec<Task<Message>> {
        let mut urls: Vec<String> = Vec::new();
        for t in self.stats.rich_tracks.iter().take(16) {
            urls.push(t.artwork_url.clone());
        }
        for a in self.stats.rich_artists.iter().take(16) {
            urls.push(a.artwork_url.clone());
        }
        for al in self.stats.rich_albums.iter().take(12) {
            urls.push(al.artwork_url.clone());
        }
        for na in self.stats.new_artists.iter().take(10) {
            urls.push(na.artwork_url.clone());
        }
        for rp in self.stats.recent_plays.iter().take(12) {
            urls.push(rp.artwork_url.clone());
        }
        let mut tasks = Vec::new();
        for u in urls {
            if let Some(task) = self.maybe_fetch_artwork(&u) {
                tasks.push(task);
            }
        }
        tasks
    }

    fn add_track_to_first_playlist(&mut self, track: &PlayableTrack) {
        self.context_menu = None;
        if self.playlists.is_empty() {
            let _ = self
                .db
                .create_playlist("Liked & Saved", "Quick collection", "custom", &[track.clone()]);
        } else if let Some(first) = self.playlists.first() {
            let mut tracks = first.tracks.clone();
            if !tracks.iter().any(|t| t.queue_key() == track.queue_key()) {
                tracks.push(track.clone());
                let _ = self.db.update_playlist_tracks(first.id, &tracks);
            }
        }
        self.playlists = self.db.load_saved_playlists();
        self.saved_playlist_queues = build_saved_playlist_queues(&self.playlists);
        self.sync_detail_queue();
        self.status_banner = Some(format!("Saved \"{}\" to playlist", track.title));
    }

    fn download_track_item(&mut self, mut track: PlayableTrack) -> Task<Message> {
        let yt = self.innertube.clone();
        let db = self.db.clone();
        let tier = AudioQualityTier::from_code(self.prefs.lw_download_quality);
        let dl_dir = if self.prefs.lw_download_dir.trim().is_empty() {
            AppDatabase::default_data_dir().join("downloads")
        } else {
            std::path::PathBuf::from(&self.prefs.lw_download_dir)
        };
        self.status_banner = Some(format!("Downloading \"{}\"...", track.title));
        Task::perform(
            async move {
                if track.video_id.is_empty() {
                    let matched = yt
                        .find_best_match(&track.title, &track.artist, track.duration_ms)
                        .await
                        .ok_or_else(|| {
                            format!(
                                "No downloadable match found for \"{}\"",
                                track.title
                            )
                        })?;
                    track.video_id = matched.video_id;
                }
                let stream = yt
                    .resolve_stream(&track.video_id, tier, Some(&db))
                    .await
                    .map_err(|e| e.to_string())?;
                let ext = if stream.mime_type.contains("mp4") {
                    "m4a"
                } else if stream.is_lossless {
                    "flac"
                } else {
                    "webm"
                };
                download_track_to_disk(
                    &track,
                    &stream.url,
                    &stream.request_headers,
                    &dl_dir,
                    ext,
                    Some(&db),
                )
                .await
                .map_err(|e| e.to_string())
            },
            Message::DownloadCompleted,
        )
    }

    fn sync_lastfm_client(&mut self) {
        self.lastfm_client = LastFmClient::new(
            &self.prefs.lw_lastfm_api_key,
            &self.prefs.lw_lastfm_api_secret,
        );
    }

    fn apply_eq(&mut self) {
        self.audio.set_eq(
            self.prefs.lw_eq_enabled,
            self.prefs.lw_eq_preset.clone(),
            self.prefs.lw_eq_bands_db,
            self.prefs.lw_headphone_profile_id.clone(),
        );
        self.eq_curve_cache.clear();
        self.snap = self.audio.snapshot();
        self.prefs_dirty_at = Some(Instant::now());
    }

    fn run_search(&mut self) -> Task<Message> {
        let q = self.search_query.trim().to_string();
        if q.is_empty() {
            return Task::none();
        }
        self.db.push_search_history(&q);
        self.search_history = self.db.load_search_history(12);
        self.search_seq = self.search_seq.wrapping_add(1);
        let seq = self.search_seq;
        self.search_loading = true;
        self.search_error = None;
        let yt = self.innertube.clone();
        let web = self.spotify_web.clone();
        let sp_dc = self.prefs.lw_spotify_sp_dc.clone();
        let secret = self.prefs.lw_spotify_otp_secret.clone();
        let did = self.prefs.lw_spotify_device_id.clone();
        let filter = self.search_filter;
        Task::perform(
            async move {
                let res: Result<SearchResults, InnerTubeError> = match filter {
                    SearchFilter::All => {
                        let (sp_res, artists_res, albums_res, playlists_res) = tokio::join!(
                            web.search_tracks_catalog(&sp_dc, &secret, &did, &q, 25),
                            yt.search_artists(&q),
                            yt.search_albums(&q),
                            yt.search_playlists(&q),
                        );
                        let sp_songs: Vec<PlayableTrack> = sp_res
                            .map(|pairs| {
                                pairs
                                    .into_iter()
                                    .map(|(_, t)| t)
                                    .filter(|t| !is_disallowed_music_title(&t.title, &q))
                                    .collect()
                            })
                            .unwrap_or_default();
                        if !sp_songs.is_empty() {
                            let mut entities = Vec::new();
                            if let Ok(a) = artists_res {
                                entities.extend(a.into_iter().take(4));
                            }
                            if let Ok(a) = albums_res {
                                entities.extend(a.into_iter().take(6));
                            }
                            if let Ok(p) = playlists_res {
                                entities.extend(p.into_iter().take(4));
                            }
                            Ok(SearchResults {
                                songs: sp_songs,
                                entities,
                            })
                        } else {
                            yt.search_all_filtered(&q).await
                        }
                    }
                    SearchFilter::Songs => {
                        let sp_songs: Vec<PlayableTrack> = web
                            .search_tracks_catalog(&sp_dc, &secret, &did, &q, 25)
                            .await
                            .map(|pairs| {
                                pairs
                                    .into_iter()
                                    .map(|(_, t)| t)
                                    .filter(|t| !is_disallowed_music_title(&t.title, &q))
                                    .collect()
                            })
                            .unwrap_or_default();
                        if !sp_songs.is_empty() {
                            Ok(SearchResults {
                                songs: sp_songs,
                                entities: Vec::new(),
                            })
                        } else {
                            yt.search_songs(&q).await.map(|songs| SearchResults {
                                songs,
                                entities: Vec::new(),
                            })
                        }
                    }
                    SearchFilter::Albums => yt.search_albums(&q).await.map(|entities| SearchResults {
                        songs: Vec::new(),
                        entities,
                    }),
                    SearchFilter::Artists => yt.search_artists(&q).await.map(|entities| SearchResults {
                        songs: Vec::new(),
                        entities,
                    }),
                    SearchFilter::Playlists => yt.search_playlists(&q).await.map(|entities| SearchResults {
                        songs: Vec::new(),
                        entities,
                    }),
                };
                (seq, res.map_err(|e| e.to_string()))
            },
            |(seq, r)| Message::SearchCompleted(seq, r),
        )
    }

    fn start_playing_track(&mut self, track: PlayableTrack) -> Task<Message> {
        self.start_playing_track_inner(track, true)
    }

    fn start_playing_track_inner(&mut self, track: PlayableTrack, reset_retry: bool) -> Task<Message> {
        if reset_retry {
            self.stream_retried_for_current = false;
        }
        if self
            .pending_resume_ms
            .as_ref()
            .map(|(k, _)| k != &track.queue_key())
            .unwrap_or(false)
        {
            self.pending_resume_ms = None;
        }
        self.lyrics = None;
        self.lyrics_stanzas.clear();
        self.lyrics_for_key.clear();
        self.lyrics_excludes.clear();
        self.lyrics_auto_follow = true;
        self.lyrics_last_active_idx = None;
        self.lyrics_scroll_target_y = None;
        self.lyrics_scroll_y = 0.0;
        if track.playback_url.is_empty() && track.title.trim().is_empty() && track.video_id.is_empty()
        {
            return Task::none();
        }
        self.record_autoplay_history(&track);

        if !track.playback_url.is_empty() {
            let url = track.playback_url.clone();
            let lower = url.to_lowercase();
            let (badge, codec, lossless) = if lower.ends_with(".flac") {
                ("FLAC", "FLAC", true)
            } else if lower.ends_with(".wav") {
                ("WAV", "PCM", true)
            } else if lower.ends_with(".mp3") {
                ("MP3", "MP3", false)
            } else if lower.ends_with(".m4a") || lower.ends_with(".aac") {
                ("AAC", "AAC", false)
            } else {
                ("LOCAL", "LOCAL", false)
            };
            let mime = track.playback_mime_type.clone();
            self.audio.set_stream_metadata(codec.to_string(), 0, lossless);
            self.audio
                .load_and_play_source(track.clone(), url, HashMap::new(), mime, badge.into());
            self.refresh_snap();
            self.sync_discord_presence();
            self.send_now_playing(&track);
            self.persist_session_now();
            return self.ensure_lyrics_for_current();
        }

        if track.title.trim().is_empty() && track.video_id.is_empty() {
            return Task::none();
        }

        self.audio.set_loading(track.clone(), true, None);
        self.refresh_snap();
        self.persist_session_now();
        let yt = self.innertube.clone();
        let db = self.db.clone();
        let tier = self.prefs.lossless_tier();
        let addon_roots = self.prefs.lw_addon_urls.clone();
        let prefer_lossless = self.prefs.lw_prefer_lossless_streaming;
        let jiosaavn_enabled = self.prefs.lw_jiosaavn_enabled;

        Task::perform(
            async move {
                let mut resolved_track = track;
                let allow_jiosaavn = jiosaavn_enabled
                    && tier != AudioQualityTier::YoutubeOnly
                    && !resolved_track.artist.trim().is_empty()
                    && !resolved_track.artist.eq_ignore_ascii_case("unknown artist");
                let saavn_first = allow_jiosaavn
                    && matches!(tier, AudioQualityTier::DataSaver | AudioQualityTier::Mp3320);
                let saavn_max_kbps = match tier {
                    AudioQualityTier::DataSaver => Some(jiosaavn::DATA_SAVER_MAX_KBPS),
                    AudioQualityTier::Mp3320 => Some(320),
                    _ => None,
                };
                let expected_secs = (resolved_track.duration_ms > 0)
                    .then_some((resolved_track.duration_ms / 1000) as i64);

                if saavn_first {
                    if let Some(stream) = jiosaavn::resolve_stream(
                        &resolved_track.title,
                        &resolved_track.artist,
                        &resolved_track.album,
                        expected_secs,
                        saavn_max_kbps,
                    )
                    .await
                    {
                        return (resolved_track, Ok(stream));
                    }
                }
                if prefer_lossless && !addon_roots.is_empty() && tier.code() >= 5 {
                    let addons = AddonClient::new(addon_roots, "");
                    if let Ok(Some(stream)) = addons
                        .resolve_lossless(&resolved_track.title, &resolved_track.artist, tier.code())
                        .await
                    {
                        return (resolved_track, Ok(stream));
                    }
                }
                if allow_jiosaavn && !saavn_first {
                    if let Some(stream) = jiosaavn::resolve_stream(
                        &resolved_track.title,
                        &resolved_track.artist,
                        &resolved_track.album,
                        expected_secs,
                        saavn_max_kbps,
                    )
                    .await
                    {
                        return (resolved_track, Ok(stream));
                    }
                }
                if resolved_track.video_id.is_empty() {
                    let Some(matched) = yt
                        .find_best_match(
                            &resolved_track.title,
                            &resolved_track.artist,
                            resolved_track.duration_ms,
                        )
                        .await
                    else {
                        let msg = format!(
                            "No playable match found on YouTube Music for \"{}\"",
                            resolved_track.title
                        );
                        return (resolved_track, Err(msg));
                    };
                    resolved_track.video_id = matched.video_id;
                }
                let res = yt
                    .resolve_stream(&resolved_track.video_id, tier, Some(&db))
                    .await
                    .map_err(|e| e.to_string());
                (resolved_track, res)
            },
            |(t, r)| Message::StreamResolved(t, r),
        )
    }

    fn advance_next_track(&mut self) -> Task<Message> {
        self.pending_resume_ms = None;
        let in_jam_non_host =
            self.jam_snap.phase == JamPhase::Active && !self.jam_snap.is_main_host();
        let next_track = if let Some(track) = self.audio.advance_queue_next() {
            Some(track)
        } else if self.prefs.lw_autoplay_similar && !in_jam_non_host {
            if let Some(next_auto) = self.pop_next_autoplay_track() {
                self.audio.append_tracks(vec![next_auto], Some(40));
                self.audio.advance_queue_next()
            } else {
                if let Some(seed) = self
                    .snap
                    .current
                    .clone()
                    .or_else(|| self.snap.queue.last().cloned())
                {
                    self.endless_radio_pending_advance = true;
                    if self.radio_inflight_seed.is_some() {
                        self.status_banner = Some("Loading similar tracks...".into());
                        return Task::none();
                    }
                    let seed_key = seed.queue_key();
                    if self.snap.queue_index + 1 >= self.snap.queue.len() {
                        self.radio_seeds.remove(&seed_key);
                    }
                    self.status_banner = Some("Loading similar tracks...".into());
                    return self.trigger_radio_load(&seed);
                }
                None
            }
        } else {
            None
        };
        let Some(track) = next_track else {
            return Task::none();
        };
        // Clear so even sequential duplicates broadcast cleanly to the Jam room.
        self.jam_last_track_key.clear();
        self.sync_snap_queue();
        self.refresh_snap();
        self.sync_jam_queue_now();
        let play_task = self.start_playing_track(track);
        let radio_task = self.maybe_refill_radio();
        Task::batch([play_task, radio_task])
    }

    fn autoplay_cooldown_key(track: &PlayableTrack) -> String {
        let title = track.title.trim().to_lowercase();
        let artist = primary_artist_name(&track.artist).trim().to_lowercase();
        format!("{title}|{artist}")
    }

    fn is_in_autoplay_cooldown(&self, key: &str) -> bool {
        self.autoplay_recent_history.iter().any(|k| k == key)
    }

    /// Records a track in the 15-song Autoplay cooldown window so it won't repeat immediately.
    fn record_autoplay_history(&mut self, track: &PlayableTrack) {
        if track.title.trim().is_empty() {
            return;
        }
        let key = Self::autoplay_cooldown_key(track);
        self.autoplay_recent_history.retain(|k| k != &key);
        self.autoplay_recent_history.push_back(key);
        while self.autoplay_recent_history.len() > 15 {
            self.autoplay_recent_history.pop_front();
        }
    }

    fn pop_next_autoplay_track(&mut self) -> Option<PlayableTrack> {
        let current_key = self
            .snap
            .current
            .as_ref()
            .map(Self::autoplay_cooldown_key);
        while let Some(candidate) = self.autoplay_pool.pop_front() {
            let cd_key = Self::autoplay_cooldown_key(&candidate);
            if self.exclusions.contains(&candidate.queue_key())
                || is_disallowed_music_title(&candidate.title, "")
                || current_key.as_deref() == Some(cd_key.as_str())
                || self.is_in_autoplay_cooldown(&cd_key)
                || is_radio_duplicate(&candidate, &self.snap.queue)
            {
                continue;
            }
            return Some(candidate);
        }
        None
    }

    /// Prefetches similar recommendations into the hidden pool once no manual queued tracks remain.
    fn maybe_refill_radio(&mut self) -> Task<Message> {
        if (self.jam_snap.phase == JamPhase::Active && !self.jam_snap.is_main_host())
            || !self.prefs.lw_autoplay_similar
            || self.radio_inflight_seed.is_some()
        {
            return Task::none();
        }
        if self.snap.queue.is_empty() && self.snap.current.is_none() {
            return Task::none();
        }
        if !self.audio.upcoming_indices().is_empty() || self.autoplay_pool.len() >= 3 {
            return Task::none();
        }
        let Some(seed) = self
            .snap
            .current
            .as_ref()
            .or_else(|| self.snap.queue.last())
            .cloned()
        else {
            return Task::none();
        };
        if self.radio_seeds.contains(&seed.queue_key()) {
            return Task::none();
        }
        self.trigger_radio_load(&seed)
    }

    fn trigger_radio_load(&mut self, seed: &PlayableTrack) -> Task<Message> {
        if self.radio_inflight_seed.is_some() || seed.title.trim().is_empty() {
            return Task::none();
        }
        let seed_key = seed.queue_key();
        if self.radio_seeds.contains(&seed_key) {
            return Task::none();
        }
        self.radio_seeds.insert(seed_key.clone());
        self.radio_inflight_seed = Some(seed_key.clone());

        let yt = self.innertube.clone();
        let web = self.spotify_web.clone();
        let spotify_connected = self.prefs.is_spotify_connected();
        let sp_dc = self.prefs.lw_spotify_sp_dc.clone();
        let secret = self.prefs.lw_spotify_otp_secret.clone();
        let did = self.prefs.lw_spotify_device_id.clone();
        let seed_track = seed.clone();

        Task::perform(
            async move {
                if spotify_connected {
                    let sp = web
                        .song_radio(
                            &sp_dc,
                            &secret,
                            &did,
                            &seed_track.title,
                            &seed_track.artist,
                            seed_track.duration_ms,
                        )
                        .await;
                    let sp_clean: Vec<PlayableTrack> = sp
                        .into_iter()
                        .filter(|cand| {
                            !is_disallowed_music_title(&cand.title, "")
                                && !is_radio_duplicate(cand, std::slice::from_ref(&seed_track))
                        })
                        .collect();
                    if !sp_clean.is_empty() {
                        return (seed_key, Ok(sp_clean));
                    }
                }

                let vid = if !seed_track.video_id.is_empty() {
                    seed_track.video_id.clone()
                } else {
                    yt.find_best_match(&seed_track.title, &seed_track.artist, seed_track.duration_ms)
                        .await
                        .map(|m| m.video_id)
                        .unwrap_or_default()
                };
                if vid.is_empty() {
                    return (seed_key, Err("No radio seed found on YouTube Music".into()));
                }
                let res = yt.next_up_radio(&vid).await.map_err(|e| e.to_string());
                (seed_key, res)
            },
            |(seed_key, res)| Message::RadioLoaded(seed_key, res),
        )
    }

    fn advance_prev_track(&mut self) -> Task<Message> {
        if self.snap.position_ms > 3000 {
            self.seek_or_stage_resume(0);
            return Task::none();
        }
        let Some(track) = self.audio.advance_queue_prev() else {
            return Task::none();
        };
        self.pending_resume_ms = None;
        self.sync_snap_queue();
        self.refresh_snap();
        self.start_playing_track(track)
    }

    /// Seek active PCM audio immediately, or update staged resume offset when restored paused.
    fn seek_or_stage_resume(&mut self, pos_ms: u64) {
        if self.audio.has_loaded_audio() {
            self.audio.seek_ms(pos_ms);
            self.refresh_snap();
        } else if let Some(track) = self.snap.current.clone() {
            let max_ms = self.snap.duration_ms.max(track.duration_ms).max(pos_ms);
            let capped = pos_ms.min(max_ms);
            self.audio.restore_paused_state(
                self.snap.queue.clone(),
                self.snap.queue_index,
                capped,
                self.snap.duration_ms,
            );
            self.refresh_snap();
            self.pending_resume_ms = if capped > 800 {
                Some((track.queue_key(), capped))
            } else {
                None
            };
        }
        self.persist_session_now();
    }

    fn build_persisted_session_state(&self) -> PersistedSessionState {
        let mut queue = self.snap.queue.clone();
        let mut queue_index = self.snap.queue_index;
        if queue.len() > 200 {
            let start = queue_index.saturating_sub(50);
            let end = (start + 200).min(queue.len());
            queue = queue[start..end].to_vec();
            queue_index = queue_index.saturating_sub(start);
        }
        PersistedSessionState {
            nav: self.nav,
            right_panel: self.right_panel,
            settings_section: self.settings_section,
            rail_expanded: self.rail_expanded,
            queue,
            queue_index,
            position_ms: self.snap.position_ms,
            duration_ms: self.snap.duration_ms,
        }
    }

    fn persist_session_now(&mut self) {
        let state = self.build_persisted_session_state();
        if let Ok(json) = serde_json::to_string(&state) {
            self.db.save_playback_session(&json);
        }
        self.last_session_saved_at = Instant::now();
    }

    /// Offloads JSON serialization and SQLite write off the UI thread during periodic ticks.
    fn persist_session_async(&mut self) {
        let state = self.build_persisted_session_state();
        let db = self.db.clone();
        self.last_session_saved_at = Instant::now();
        tokio::task::spawn_blocking(move || {
            if let Ok(json) = serde_json::to_string(&state) {
                db.save_playback_session(&json);
            }
        });
    }

    fn save_session_and_window(&mut self) {
        self.audio
            .poll_snapshot(&mut self.snap, &mut self.audio_meta_version);
        if self.window_size.width.is_finite()
            && self.window_size.height.is_finite()
            && self.window_size.width >= 320.0
            && self.window_size.height >= 240.0
        {
            self.prefs.lw_window_width = self.window_size.width;
            self.prefs.lw_window_height = self.window_size.height;
        }
        if let Some(pos) = self.window_pos {
            if pos.x.is_finite()
                && pos.y.is_finite()
                && (-4000.0..=12000.0).contains(&pos.x)
                && (-4000.0..=12000.0).contains(&pos.y)
            {
                self.prefs.lw_window_x = Some(pos.x);
                self.prefs.lw_window_y = Some(pos.y);
            }
        }
        self.window_geom_dirty_at = None;
        self.prefs_dirty_at = None;
        let _ = self.prefs.save_default();
        self.persist_session_now();
    }

    fn ensure_lyrics_for_current(&mut self) -> Task<Message> {
        let Some(track) = self.snap.current.clone() else {
            return Task::none();
        };
        let key = track.queue_key();
        if self.lyrics_for_key == key && (self.lyrics.is_some() || self.lyrics_loading) {
            return Task::none();
        }
        self.lyrics_for_key = key.clone();
        self.lyrics_loading = true;
        self.lyrics = None;
        self.lyrics_stanzas.clear();
        let repo = self.lyrics_repo.clone();
        let preferred = self.lyrics_preferred;
        let excludes = self.lyrics_excludes.clone();
        let word_by_word = self.prefs.lw_word_by_word_lyrics;
        let force_refresh = !excludes.is_empty() || preferred != LyricsProviderId::Auto;
        let dur_s = if track.duration_ms > 0 {
            Some(track.duration_ms / 1000)
        } else if self.snap.duration_ms > 0 {
            Some(self.snap.duration_ms / 1000)
        } else {
            None
        };
        Task::perform(
            async move {
                let res = repo
                    .fetch_lyrics_with_options(
                        &track.title,
                        &track.artist,
                        &track.album,
                        dur_s,
                        preferred,
                        &excludes,
                        word_by_word,
                        force_refresh,
                    )
                    .await
                    .map_err(|e| e.to_string());
                (key, res)
            },
            |(k, r)| Message::LyricsLoaded(k, r),
        )
    }

    fn sync_discord_presence(&self) {
        if !self.prefs.lw_discord_rpc_enabled {
            self.discord.clear();
            return;
        }
        let jam_url = if self.jam_snap.phase == JamPhase::Active && !self.jam_snap.room_code.is_empty()
        {
            JamClient::invite_link(&self.jam_server_input, &self.jam_snap.room_code)
        } else {
            String::new()
        };
        if let Some(ref track) = self.snap.current {
            self.discord.update_state(
                true,
                self.snap.is_playing,
                &track.title,
                &track.artist,
                &track.album,
                &track.artwork_url,
                &jam_url,
                self.snap.position_ms,
                self.snap.duration_ms,
            );
        } else {
            self.discord.clear();
        }
    }

    fn load_spotify_playlists_task(&mut self) -> Task<Message> {
        let cookie = self.prefs.lw_spotify_sp_dc.trim().to_string();
        if cookie.is_empty() || self.spotify_loading_playlists {
            return Task::none();
        }
        self.spotify_loading_playlists = true;
        let web = self.spotify_web.clone();
        let secret = self.prefs.lw_spotify_otp_secret.clone();
        let did = self.prefs.lw_spotify_device_id.clone();
        Task::perform(
            async move {
                web.user_playlists(&cookie, &secret, &did)
                    .await
                    .map_err(|e| e.to_string())
            },
            Message::SpotifyPlaylistsLoaded,
        )
    }

    fn load_spotify_home_task(&mut self) -> Task<Message> {
        let cookie = self.prefs.lw_spotify_sp_dc.trim().to_string();
        if cookie.is_empty() || self.spotify_home_loading {
            return Task::none();
        }
        self.spotify_home_loading = true;
        let web = self.spotify_web.clone();
        let secret = self.prefs.lw_spotify_otp_secret.clone();
        let did = self.prefs.lw_spotify_device_id.clone();
        Task::perform(
            async move {
                web.home(&cookie, &secret, &did)
                    .await
                    .map_err(|e| e.to_string())
            },
            Message::SpotifyHomeLoaded,
        )
    }

    fn rebuild_local_home_queues(&mut self) {
        let mut seen_recent = HashSet::new();
        let mut recent_tracks = Vec::new();
        for r in &self.stats.recent_plays {
            let mut pt = PlayableTrack::new(r.title.clone(), r.artist.clone());
            pt.album = r.album.clone();
            pt.artwork_url = r.artwork_url.clone();
            pt.duration_ms = r.duration_ms.max(0) as u64;
            let k = pt.queue_key();
            if seen_recent.insert(k) {
                recent_tracks.push(pt);
                if recent_tracks.len() >= 16 {
                    break;
                }
            }
        }
        self.home_local_recent = Arc::new(recent_tracks);

        let mut seen_fav = HashSet::new();
        let mut fav_tracks = Vec::new();
        for t in &self.stats.rich_tracks {
            let mut pt = PlayableTrack::new(t.title.clone(), t.artist.clone());
            pt.album = t.album.clone();
            pt.artwork_url = t.artwork_url.clone();
            pt.video_id = t.video_id.clone();
            pt.duration_ms = t.duration_ms.max(0) as u64;
            let k = pt.queue_key();
            if seen_fav.insert(k) {
                fav_tracks.push(pt);
                if fav_tracks.len() >= 16 {
                    break;
                }
            }
        }
        for t in &self.liked_tracks {
            if fav_tracks.len() >= 16 {
                break;
            }
            let k = t.queue_key();
            if seen_fav.insert(k) {
                fav_tracks.push(t.clone());
            }
        }
        self.home_local_favorites = Arc::new(fav_tracks);
    }

    fn refresh_home_task(&mut self) -> Task<Message> {
        self.stats = self.db.get_local_stats_summary_for_range(self.stats_range);
        self.rebuild_local_home_queues();
        let mut tasks = self.prefetch_home_artwork(64);
        if self.prefs.is_spotify_connected() && self.prefs.lw_home_feed_mode != HomeFeedMode::Local
        {
            tasks.push(self.load_spotify_home_task());
        }
        if self.prefs.lw_home_include_yt && !self.home_loading {
            self.home_loading = true;
            let yt = self.innertube.clone();
            tasks.push(Task::perform(
                async move { yt.fetch_home().await.map_err(|e| e.to_string()) },
                Message::HomeLoaded,
            ));
        }
        if tasks.is_empty() {
            Task::none()
        } else {
            Task::batch(tasks)
        }
    }

    fn send_now_playing(&self, track: &PlayableTrack) {
        if self.prefs.lw_scrobbling_enabled && self.prefs.is_authenticated() {
            let client = self.lastfm_client.clone();
            let sk = self.prefs.lw_sessionkey.clone();
            let t = track.clone();
            tokio::spawn(async move {
                let _ = client
                    .update_now_playing(
                        &sk,
                        &t.artist,
                        &t.title,
                        &t.album,
                        t.duration_ms / 1000,
                    )
                    .await;
            });
        }
        if self.prefs.lw_lb_scrobbling_enabled && self.prefs.is_listenbrainz_connected() {
            let lb = self.lb_client.clone();
            let token = self.prefs.lw_lb_token.clone();
            let server = self.prefs.lw_lb_server.clone();
            let t = track.clone();
            tokio::spawn(async move {
                let _ = lb
                    .update_now_playing(
                        &token,
                        &server,
                        &t.artist,
                        &t.title,
                        &t.album,
                        t.duration_ms,
                    )
                    .await;
            });
        }
    }

    fn submit_lb_scrobble_task(&self, track: &PlayableTrack, ts: i64) -> Task<Message> {
        let lb = self.lb_client.clone();
        let token = self.prefs.lw_lb_token.clone();
        let server = self.prefs.lw_lb_server.clone();
        let title = track.title.clone();
        let artist = track.artist.clone();
        let album = track.album.clone();
        let duration_ms = track.duration_ms;
        Task::perform(
            async move {
                let outcome = lb
                    .scrobble(&token, &server, &artist, &title, &album, ts, duration_ms)
                    .await;
                (title, artist, album, duration_ms, ts, outcome)
            },
            |(t, a, al, d, ts, o)| Message::ListenBrainzScrobbleResult(t, a, al, d, ts, o),
        )
    }

    fn flush_lb_queue_task(&self) -> Task<Message> {
        if !self.prefs.is_listenbrainz_connected() {
            return Task::none();
        }
        let db = self.db.clone();
        let lb = self.lb_client.clone();
        let token = self.prefs.lw_lb_token.clone();
        let server = self.prefs.lw_lb_server.clone();
        Task::perform(
            async move {
                let batch = db.load_pending_lb_listens(50);
                if batch.is_empty() {
                    return (0, 0);
                }
                let ids: Vec<i64> = batch.iter().map(|i| i.id).collect();
                let outcome = lb.submit_import_batch(&token, &server, &batch).await;
                let flushed = match outcome {
                    SubmitOutcome::Accepted | SubmitOutcome::RejectedPermanent => {
                        db.delete_lb_listens(&ids);
                        if outcome == SubmitOutcome::Accepted {
                            ids.len()
                        } else {
                            0
                        }
                    }
                    SubmitOutcome::RetryableError => 0,
                };
                (flushed, db.count_pending_lb_listens())
            },
            |(flushed, remaining)| Message::ListenBrainzQueueFlushed(flushed, remaining),
        )
    }

    fn load_lb_stats_task(&mut self) -> Task<Message> {
        if !self.prefs.is_listenbrainz_connected()
            || self.prefs.lw_lb_user.trim().is_empty()
            || self.lb_stats_loading
        {
            return Task::none();
        }
        self.lb_stats_loading = true;
        self.lb_stats_error = None;
        let lb = self.lb_client.clone();
        let token = self.prefs.lw_lb_token.clone();
        let server = self.prefs.lw_lb_server.clone();
        let user = self.prefs.lw_lb_user.clone();
        let range = self.lb_range;
        Task::perform(
            async move {
                lb.fetch_profile_stats(&token, &server, &user, range)
                    .await
                    .map_err(|e| e.to_string())
            },
            Message::ListenBrainzStatsLoaded,
        )
    }

    fn load_lb_playlists_task(&mut self) -> Task<Message> {
        if !self.prefs.is_listenbrainz_connected()
            || self.prefs.lw_lb_user.trim().is_empty()
            || self.lb_loading_playlists
        {
            return Task::none();
        }
        self.lb_loading_playlists = true;
        let lb = self.lb_client.clone();
        let token = self.prefs.lw_lb_token.clone();
        let server = self.prefs.lw_lb_server.clone();
        let user = self.prefs.lw_lb_user.clone();
        Task::perform(
            async move {
                lb.fetch_playlists(&token, &server, &user)
                    .await
                    .map_err(|e| e.to_string())
            },
            Message::ListenBrainzPlaylistsLoaded,
        )
    }

    fn maybe_fetch_artwork(&mut self, url: &str) -> Option<Task<Message>> {
        let u = url.trim().to_string();
        if u.is_empty()
            || self.artwork_cache.contains_key(&u)
            || self.artwork_inflight.contains(&u)
        {
            return None;
        }
        self.artwork_inflight.insert(u.clone());
        let fetch_url = compact_artwork_url(&u);
        Some(Task::perform(
            fetch_artwork_payload(u, fetch_url, 88),
            |(k, p)| Message::ArtworkLoaded(k, p),
        ))
    }

    /// Fetches a high-resolution cover (`512px` max) for the single active hero/NowPlaying slot,
    /// backed by the same atomic SHA-1 disk cache so list thumbnails stay lightweight (`88px`).
    fn maybe_fetch_hero_artwork(&mut self, url: &str) -> Option<Task<Message>> {
        let u = url.trim().to_string();
        if u.is_empty()
            || self.hero_artwork.as_ref().is_some_and(|(cur, _)| cur == &u)
            || self.hero_artwork_inflight.as_deref() == Some(u.as_str())
        {
            return None;
        }
        self.hero_artwork_inflight = Some(u.clone());
        let fetch_url = compact_hero_artwork_url(&u);
        Some(Task::perform(
            fetch_artwork_payload(u, fetch_url, 512),
            |(k, p)| Message::HeroArtworkLoaded(k, p),
        ))
    }

    fn collect_protected_artwork_urls(&self) -> HashSet<String> {
        let mut keep = HashSet::new();
        if let Some(cur) = &self.snap.current {
            let u = self.resolved_track_artwork(cur);
            if !u.is_empty() {
                keep.insert(u.to_string());
            }
        }
        for idx in self.audio.upcoming_indices().into_iter().take(16) {
            if let Some(t) = self.snap.queue.get(idx) {
                let u = self.resolved_track_artwork(t);
                if !u.is_empty() {
                    keep.insert(u.to_string());
                }
            }
        }
        for pl in self.playlists.iter().take(16) {
            let u = self.resolved_playlist_cover(pl);
            if !u.is_empty() {
                keep.insert(u.to_string());
            }
        }
        match &self.detail {
            DetailView::Album(a) => {
                if !a.artwork_url.trim().is_empty() {
                    keep.insert(a.artwork_url.trim().to_string());
                }
                for t in a.tracks.iter().take(24) {
                    let u = self.resolved_track_artwork(t);
                    if !u.is_empty() {
                        keep.insert(u.to_string());
                    }
                }
            }
            DetailView::Playlist(p) => {
                if !p.artwork_url.trim().is_empty() {
                    keep.insert(p.artwork_url.trim().to_string());
                }
                for t in p.tracks.iter().take(24) {
                    let u = self.resolved_track_artwork(t);
                    if !u.is_empty() {
                        keep.insert(u.to_string());
                    }
                }
            }
            DetailView::SavedPlaylist(id) => {
                if let Some(pl) = self.playlists.iter().find(|p| p.id == *id) {
                    for t in pl.tracks.iter().take(24) {
                        let u = self.resolved_track_artwork(t);
                        if !u.is_empty() {
                            keep.insert(u.to_string());
                        }
                    }
                }
            }
            DetailView::Artist(a) => {
                if !a.artwork_url.trim().is_empty() {
                    keep.insert(a.artwork_url.trim().to_string());
                }
                for t in a.songs.iter().take(16) {
                    let u = self.resolved_track_artwork(t);
                    if !u.is_empty() {
                        keep.insert(u.to_string());
                    }
                }
                for e in a
                    .albums
                    .iter()
                    .chain(a.singles.iter())
                    .chain(a.related_artists.iter())
                    .take(16)
                {
                    if !e.artwork_url.trim().is_empty() {
                        keep.insert(e.artwork_url.trim().to_string());
                    }
                }
            }
            DetailView::None => match self.nav {
                NavDestination::Home => {
                    let mut budget = 32usize;
                    for sec in self.spotify_home_sections.iter().take(4) {
                        for item in sec.items.iter().take(6) {
                            if budget == 0 {
                                break;
                            }
                            if !item.artwork_url.trim().is_empty()
                                && keep.insert(item.artwork_url.trim().to_string())
                            {
                                budget -= 1;
                            }
                        }
                    }
                    for t in self
                        .home_local_recent
                        .iter()
                        .take(12)
                        .chain(self.home_local_favorites.iter().take(8))
                    {
                        if budget == 0 {
                            break;
                        }
                        let u = self.resolved_track_artwork(t);
                        if !u.is_empty() && keep.insert(u.to_string()) {
                            budget -= 1;
                        }
                    }
                    if self.prefs.lw_home_include_yt {
                        for s in self.home_shelves.iter().take(3) {
                            for t in s.tracks.iter().take(6).chain(s.track_cards.iter().take(6)) {
                                if budget == 0 {
                                    break;
                                }
                                let u = self.resolved_track_artwork(t);
                                if !u.is_empty() && keep.insert(u.to_string()) {
                                    budget -= 1;
                                }
                            }
                        }
                    }
                }
                NavDestination::Search => {
                    for t in self.search_results.songs.iter().take(24) {
                        let u = self.resolved_track_artwork(t);
                        if !u.is_empty() {
                            keep.insert(u.to_string());
                        }
                    }
                    for e in self.search_results.entities.iter().take(16) {
                        if !e.artwork_url.trim().is_empty() {
                            keep.insert(e.artwork_url.trim().to_string());
                        }
                    }
                }
                NavDestination::LikedSongs => {
                    for t in self.liked_tracks.iter().take(24) {
                        let u = self.resolved_track_artwork(t);
                        if !u.is_empty() {
                            keep.insert(u.to_string());
                        }
                    }
                }
                NavDestination::Library => {
                    for t in self.downloaded_queue.iter().take(16).chain(self.local_queue.iter().take(16)) {
                        let u = self.resolved_track_artwork(t);
                        if !u.is_empty() {
                            keep.insert(u.to_string());
                        }
                    }
                    for pl in self.playlists.iter().take(12) {
                        let mut c = 0usize;
                        for t in &pl.tracks {
                            let u = self.resolved_track_artwork(t);
                            if !u.is_empty() && keep.insert(u.to_string()) {
                                c += 1;
                                if c >= 4 {
                                    break;
                                }
                            }
                        }
                    }
                }
                NavDestination::Stats => {
                    for u in self
                        .stats
                        .rich_tracks
                        .iter()
                        .take(12)
                        .map(|t| t.artwork_url.as_str())
                        .chain(self.stats.rich_artists.iter().take(10).map(|a| a.artwork_url.as_str()))
                        .chain(self.stats.recent_plays.iter().take(8).map(|rp| rp.artwork_url.as_str()))
                    {
                        if !u.trim().is_empty() {
                            keep.insert(u.trim().to_string());
                        }
                    }
                }
                _ => {}
            },
        }
        keep
    }

    fn trim_artwork_cache(&mut self, max_keep: usize) {
        if self.artwork_cache.len() <= max_keep {
            return;
        }
        let protected = self.collect_protected_artwork_urls();
        let mut guard = 0;
        let max_iters = self.artwork_order.len().saturating_add(4);
        while self.artwork_cache.len() > max_keep && guard < max_iters {
            guard += 1;
            let Some(oldest) = self.artwork_order.pop_front() else {
                break;
            };
            if protected.contains(&oldest) {
                self.artwork_order.push_back(oldest);
                continue;
            }
            self.artwork_cache.remove(&oldest);
        }
        if self.artwork_cache.capacity() > self.artwork_cache.len() * 2 + 32 {
            self.artwork_cache.shrink_to_fit();
        }
    }

    pub(crate) fn lyrics_top_pad(&self) -> f32 {
        let vh = if self.lyrics_view_h > 20.0 {
            self.lyrics_view_h
        } else {
            (self.window_size.height - 235.0).max(280.0)
        };
        (vh * 0.36).clamp(110.0, 260.0)
    }

    pub(crate) fn lyrics_bottom_pad(&self) -> f32 {
        let vh = if self.lyrics_view_h > 20.0 {
            self.lyrics_view_h
        } else {
            (self.window_size.height - 235.0).max(280.0)
        };
        (vh * 0.42).clamp(140.0, 300.0)
    }

    fn cursor_in_lyrics_scroll(&self, pos: Point) -> Option<(bool, f32)> {
        if self.context_menu.is_some() || self.command_palette_open {
            return None;
        }
        if self.nav == NavDestination::NowPlaying
            && matches!(self.detail, DetailView::None)
            && self.snap.current.is_some()
        {
            let rail_w = if self.rail_expanded && !self.window_fullscreen {
                self.prefs.lw_rail_width + 5.0
            } else {
                0.0
            };
            let right_w = if self.right_panel != RightPanelKind::None {
                self.prefs.lw_right_panel_width + 5.0
            } else {
                0.0
            };
            let avail_w = (self.window_size.width - rail_w - right_w - 40.0).max(400.0);
            let split_ratio = match self.prefs.lw_now_playing_style {
                NowPlayingStyle::FullBleed => 0.44,
                NowPlayingStyle::Minimal => 0.44,
                NowPlayingStyle::Immersive => self.prefs.lw_now_playing_split.clamp(0.28, 0.72),
            };
            let split_x = rail_w + avail_w * split_ratio;
            let left = split_x;
            let right = self.window_size.width - right_w - 16.0;
            let top = if self.window_fullscreen { 48.0 } else { 110.0 };
            let bottom = (self.window_size.height - 96.0).max(top + 80.0);
            if pos.x >= left && pos.x <= right && pos.y >= top && pos.y <= bottom {
                return Some((false, self.lyrics_scroll_y));
            }
        }
        if self.right_panel == RightPanelKind::Lyrics {
            let left = self.window_size.width - self.prefs.lw_right_panel_width.clamp(280.0, 620.0);
            let top = 140.0;
            let bottom = (self.window_size.height - 90.0).max(top + 80.0);
            if pos.x >= left && pos.x <= self.window_size.width && pos.y >= top && pos.y <= bottom {
                return Some((true, self.side_lyrics_scroll_y));
            }
        }
        None
    }

    fn estimate_fullscreen_lyrics_body_metrics(&self, target_line_idx: usize) -> (f32, f32, f32) {
        let Some(lyr) = &self.lyrics else {
            return (0.0, 48.0, 48.0);
        };
        if !lyr.is_synced || lyr.lines.is_empty() {
            return (0.0, 48.0, 48.0);
        }
        let target_time = lyr
            .lines
            .get(target_line_idx)
            .map(|l| l.time_ms)
            .unwrap_or(0);
        let rail_w = if self.rail_expanded && !self.window_fullscreen {
            self.prefs.lw_rail_width + 5.0
        } else {
            0.0
        };
        let right_w = if self.right_panel != RightPanelKind::None {
            self.prefs.lw_right_panel_width + 5.0
        } else {
            0.0
        };
        let stage_w = (self.window_size.width - rail_w - right_w - 40.0).max(400.0);
        let split_ratio = match self.prefs.lw_now_playing_style {
            NowPlayingStyle::FullBleed => 0.44,
            NowPlayingStyle::Minimal => 0.44,
            NowPlayingStyle::Immersive => self.prefs.lw_now_playing_split.clamp(0.28, 0.72),
        };
        let lyrics_w = (stage_w * (1.0 - split_ratio) - 64.0).clamp(240.0, 660.0);

        let scale = self.prefs.lw_lyrics_font_scale.clamp(0.8, 1.35);
        let stanzas = &self.lyrics_stanzas;
        let mut cur_y = 0.0_f32;
        let mut target_y = 0.0_f32;
        let mut target_h = 56.0_f32;
        let mut prev_end_ms = 0_i64;
        let mut flat_idx = 0usize;

        for stanza in stanzas {
            for group in &stanza.groups {
                let line = &group.lead_line;
                let has_break = flat_idx > 0 && (line.time_ms - prev_end_ms) > 4500;
                if has_break {
                    cur_y += 30.0;
                }
                let font_px = if line.time_ms <= target_time {
                    26.0 * scale
                } else {
                    22.0 * scale
                };
                let chars_per_line = (lyrics_w / (font_px * 0.52)).max(12.0);
                let text_lines =
                    ((line.text.chars().count().max(1) as f32) / chars_per_line).ceil().max(1.0);
                let mut item_h = text_lines * (font_px * 1.24) + 16.0;
                if self.prefs.lw_romanize_lyrics && !line.transliteration.is_empty() {
                    item_h += 18.0;
                }
                item_h += (group.background_sublines.len() as f32) * 18.0;

                if line.time_ms <= target_time {
                    target_y = cur_y;
                    target_h = item_h;
                }
                cur_y += item_h + 10.0;
                prev_end_ms = line.time_ms + line.duration_ms.max(800);
                flat_idx += 1;
            }
            cur_y += 10.0;
        }
        (target_y, target_h, cur_y.max(target_h))
    }

    fn estimate_fullscreen_lyrics_total_height(&self) -> f32 {
        let (_, _, body_h) = self.estimate_fullscreen_lyrics_body_metrics(0);
        self.lyrics_top_pad() + body_h + self.lyrics_bottom_pad()
    }

    fn compute_now_playing_center_offset(&self, line_idx: usize) -> f32 {
        let top_pad = self.lyrics_top_pad();
        let bottom_pad = self.lyrics_bottom_pad();
        let view_h = if self.lyrics_view_h > 20.0 {
            self.lyrics_view_h
        } else {
            (self.window_size.height - 235.0).max(280.0)
        };
        let (rel_y, item_h, est_body_h) = self.estimate_fullscreen_lyrics_body_metrics(line_idx);
        let real_body_h = if self.lyrics_content_h > top_pad + bottom_pad + 40.0 {
            self.lyrics_content_h - top_pad - bottom_pad
        } else {
            est_body_h
        };
        let scaled_y = if est_body_h > 1.0 {
            (rel_y + item_h * 0.5) / est_body_h * real_body_h
        } else {
            rel_y + item_h * 0.5
        };
        let center_y = top_pad + scaled_y;
        let max_y = (top_pad + real_body_h + bottom_pad - view_h).max(0.0);
        (center_y - view_h * 0.46).clamp(0.0, max_y)
    }

    pub(crate) fn effective_lyrics_pos_ms(&self) -> i64 {
        (self.snap.position_ms as i64 + self.prefs.lw_lyrics_offset_ms).max(0)
    }

    fn scroll_now_playing_lyrics_to_active(&mut self) -> Task<Message> {
        if self.nav != NavDestination::NowPlaying || !matches!(self.detail, DetailView::None) {
            return Task::none();
        }
        let Some(lyr) = &self.lyrics else {
            return Task::none();
        };
        if !lyr.is_synced {
            return Task::none();
        }
        let active_idx = lyr.active_line_index(self.effective_lyrics_pos_ms()).unwrap_or(0);
        self.lyrics_last_active_idx = Some(active_idx);
        let target_y = self.compute_now_playing_center_offset(active_idx);
        self.lyrics_scroll_target_y = None;
        self.lyrics_scroll_y = target_y;
        self.lyrics_prog_scroll_y = Some(target_y);
        self.lyrics_prog_scroll_at = Some(Instant::now());
        scrollable::scroll_to(
            self.lyrics_scroll_id.clone(),
            scrollable::AbsoluteOffset { x: 0.0, y: target_y },
        )
    }

    fn fetch_jam_counts_task(&self) -> Task<Message> {
        let srv = self.jam_server_input.clone();
        Task::perform(
            async move { JamClient::fetch_room_counts(&srv).await.unwrap_or_default() },
            Message::JamCountsLoaded,
        )
    }

    fn jam_now_ms() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }

    fn jam_track_to_playable(track: &JamTrack) -> PlayableTrack {
        let is_yt_id = track.id.len() == 11
            && track
                .id
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-');
        PlayableTrack {
            album: track.album.clone().unwrap_or_default(),
            artwork_url: track.artwork_url.clone().unwrap_or_default(),
            video_id: if is_yt_id { track.id.clone() } else { String::new() },
            duration_ms: track.duration_ms.unwrap_or(0).max(0) as u64,
            ..PlayableTrack::new(track.title.clone(), track.artist.clone())
        }
    }

    fn jam_queue_key(tracks: &[PlayableTrack]) -> String {
        tracks
            .iter()
            .map(|t| t.queue_key())
            .collect::<Vec<_>>()
            .join("|")
    }

    /// Publishes the Host's exact Up Next queue (honoring shuffle/order via `upcoming_indices`)
    /// immediately whenever queue state mutates.
    fn sync_jam_queue_now(&mut self) {
        if self.jam_snap.phase != JamPhase::Active || !self.jam_snap.can_control() {
            return;
        }
        let upcoming: Vec<PlayableTrack> = self
            .audio
            .upcoming_indices()
            .into_iter()
            .filter_map(|idx| self.snap.queue.get(idx).cloned())
            .take(5)
            .collect();
        let qkey = Self::jam_queue_key(&upcoming);
        if qkey != self.jam_last_queue_key {
            self.jam_last_queue_key = qkey;
            self.jam.broadcast_queue(&upcoming);
        }
    }

    /// Keeps a non-host participant's local AudioEngine queue aligned with `jam_snap.queue`
    /// so their Queue drawer matches `"UP NEXT IN ROOM"` and never diverges to stale local tracks.
    fn sync_local_queue_with_jam(&mut self, current_track: PlayableTrack) -> Vec<Task<Message>> {
        let jam_upcoming: Vec<PlayableTrack> = self
            .jam_snap
            .queue
            .iter()
            .map(Self::jam_track_to_playable)
            .collect();
        let qkey = Self::jam_queue_key(&jam_upcoming);
        self.jam_last_queue_key = qkey;
        let mut full = Vec::with_capacity(1 + jam_upcoming.len());
        full.push(current_track);
        full.extend(jam_upcoming);
        self.audio.set_queue(full, 0);
        self.sync_snap_queue();
        self.refresh_snap();
        self.prefetch_upcoming_queue_artwork(12)
    }

    fn tick_jam_sync(&mut self) -> Option<Task<Message>> {
        let mut snap_changed = false;
        if let Some(updated) = self.jam.poll_snapshot_if_changed(&mut self.jam_version) {
            self.jam_snap = updated;
            snap_changed = true;
            self.sync_discord_presence();
        }
        if self.jam_snap.phase != JamPhase::Active && self.pending_jam_seek_ms.is_none() {
            return None;
        }
        let now = Self::jam_now_ms();

        // Apply delayed initial seek/pause once remote Jam track finishes loading buffer
        if let Some((ref key, target_ms, pause_after)) = self.pending_jam_seek_ms.clone() {
            if let Some(cur) = &self.snap.current {
                if &cur.queue_key() == key && !self.snap.is_loading && self.snap.duration_ms > 0 {
                    self.pending_jam_seek_ms = None;
                    self.jam_quiet_until_ms = now + 900;
                    if target_ms > 800 {
                        self.audio.seek_ms(target_ms);
                    }
                    self.snap = self.audio.snapshot();
                    if pause_after && self.snap.is_playing {
                        self.audio.toggle_play_pause();
                        self.snap = self.audio.snapshot();
                    }
                }
            }
        }

        let is_main_host_now =
            self.jam_snap.phase == JamPhase::Active && self.jam_snap.is_main_host();
        if is_main_host_now && !self.jam_last_was_main_host {
            self.jam_last_queue_key.clear();
        }
        self.jam_last_was_main_host = is_main_host_now;

        let mut tasks = Vec::new();
        let remotes = self.jam.drain_remote();
        if self.jam_snap.phase == JamPhase::Active {
            for ev in remotes {
                if let Some(t) = self.apply_jam_remote(ev) {
                    tasks.push(t);
                }
            }
        }

        if self.jam_snap.phase != JamPhase::Active {
            return if tasks.is_empty() {
                None
            } else {
                Some(Task::batch(tasks))
            };
        }

        if self.jam_snap.is_main_host() && !snap_changed && now >= self.jam_quiet_until_ms {
            self.sync_jam_queue_now();
        } else if !self.jam_snap.is_main_host() && snap_changed {
            let jam_upcoming: Vec<PlayableTrack> = self
                .jam_snap
                .queue
                .iter()
                .map(Self::jam_track_to_playable)
                .collect();
            let qkey = Self::jam_queue_key(&jam_upcoming);
            if qkey != self.jam_last_queue_key {
                self.jam_last_queue_key = qkey;
                if self.snap.current.is_some() {
                    self.audio.replace_upcoming(jam_upcoming);
                    self.sync_snap_queue();
                    self.refresh_snap();
                    tasks.extend(self.prefetch_upcoming_queue_artwork(12));
                }
            }
        }

        // Enforce live station lock or broadcast local playback actions
        if now >= self.jam_quiet_until_ms {
            if self.jam_snap.is_station_listener() {
                if self.jam_live_playing
                    && !self.snap.is_playing
                    && !self.snap.is_loading
                    && now.saturating_sub(self.jam_last_enforce_ms) > 1500
                {
                    self.jam_last_enforce_ms = now;
                    self.jam_quiet_until_ms = now + 800;
                    self.audio.toggle_play_pause();
                    self.snap = self.audio.snapshot();
                } else if self.jam_snap.track.is_some()
                    && now.saturating_sub(self.jam_last_enforce_ms) > 1800
                {
                    let elapsed = if self.jam_live_playing {
                        now.saturating_sub(self.jam_live_wall_ms)
                    } else {
                        0
                    };
                    let expected = self.jam_live_pos_ms + elapsed;
                    if (self.snap.position_ms as i64 - expected as i64).abs() > 4000 {
                        self.jam_last_enforce_ms = now;
                        self.jam_quiet_until_ms = now + 800;
                        self.audio.seek_ms(expected);
                        self.snap = self.audio.snapshot();
                    }
                }
            } else if self.jam_snap.can_control() {
                if let Some(cur) = self.snap.current.clone() {
                    let tkey = if !cur.video_id.is_empty() {
                        cur.video_id.clone()
                    } else {
                        cur.title.clone()
                    };
                    let pos = self.snap.position_ms;
                    if tkey != self.jam_last_track_key {
                        let send_pos = if !self.jam_last_track_key.is_empty() && pos > 1500 {
                            0
                        } else {
                            pos
                        };
                        self.jam_last_track_key = tkey;
                        self.jam_last_playing = Some(self.snap.is_playing);
                        self.jam_last_pos_ms = send_pos;
                        self.jam_last_wall_ms = now;
                        self.jam_quiet_until_ms = now + 1000;
                        self.jam
                            .broadcast_track(&cur, send_pos, self.snap.is_playing);
                    } else if Some(self.snap.is_playing) != self.jam_last_playing
                        && !self.snap.is_loading
                    {
                        self.jam_last_playing = Some(self.snap.is_playing);
                        self.jam_last_pos_ms = pos;
                        self.jam_last_wall_ms = now;
                        self.jam_quiet_until_ms = now + 800;
                        if self.snap.is_playing {
                            self.jam.broadcast_play(pos);
                        } else {
                            self.jam.broadcast_pause(pos);
                        }
                    } else {
                        let wall = now.saturating_sub(self.jam_last_wall_ms);
                        let expected = self.jam_last_pos_ms
                            + if self.snap.is_playing { wall } else { 0 };
                        if (pos as i64 - expected as i64).abs() > 2200 && wall < 4000 {
                            self.jam_last_pos_ms = pos;
                            self.jam_last_wall_ms = now;
                            self.jam_quiet_until_ms = now + 800;
                            self.jam.broadcast_seek(pos);
                        } else {
                            self.jam_last_pos_ms = pos;
                            self.jam_last_wall_ms = now;
                        }
                    }
                }
            }
        }

        if tasks.is_empty() {
            None
        } else {
            Some(Task::batch(tasks))
        }
    }

    fn apply_jam_remote(&mut self, event: JamRemote) -> Option<Task<Message>> {
        let now = Self::jam_now_ms();
        let latency_ms = |srv_ms: i64| -> i64 {
            if srv_ms <= 0 {
                return 0;
            }
            ((now as i64) - srv_ms).clamp(0, 3000)
        };

        let my_uid = self.jam_snap.user_id.as_str();
        match &event {
            JamRemote::Play {
                position_ms,
                server_time_ms,
                from_user_id,
            } => {
                self.jam_live_pos_ms = (*position_ms + latency_ms(*server_time_ms)).max(0) as u64;
                self.jam_live_wall_ms = now;
                self.jam_live_playing = true;
                if from_user_id.as_deref() == Some(my_uid) {
                    return None;
                }
                let target = self.jam_live_pos_ms;
                self.jam_quiet_until_ms = now + 800;
                if self.snap.current.is_none() {
                    if let Some(tr) = self.jam_snap.track.clone() {
                        return self.apply_jam_track(tr, true, target);
                    }
                    return None;
                }
                if (self.snap.position_ms as i64 - target as i64).abs() > 1500 {
                    self.audio.seek_ms(target);
                }
                if !self.snap.is_playing {
                    self.audio.toggle_play_pause();
                }
                self.snap = self.audio.snapshot();
                None
            }
            JamRemote::Pause {
                position_ms,
                from_user_id,
            } => {
                self.jam_live_pos_ms = (*position_ms).max(0) as u64;
                self.jam_live_wall_ms = now;
                self.jam_live_playing = false;
                if from_user_id.as_deref() == Some(my_uid) {
                    return None;
                }
                let target = self.jam_live_pos_ms;
                self.jam_quiet_until_ms = now + 800;
                if self.snap.is_playing {
                    self.audio.toggle_play_pause();
                }
                if (self.snap.position_ms as i64 - target as i64).abs() > 1500 {
                    self.audio.seek_ms(target);
                }
                self.snap = self.audio.snapshot();
                None
            }
            JamRemote::Seek {
                position_ms,
                from_user_id,
            } => {
                self.jam_live_pos_ms = (*position_ms).max(0) as u64;
                self.jam_live_wall_ms = now;
                if from_user_id.as_deref() == Some(my_uid) {
                    return None;
                }
                let target = self.jam_live_pos_ms;
                self.jam_quiet_until_ms = now + 800;
                if (self.snap.position_ms as i64 - target as i64).abs() > 1500 {
                    self.audio.seek_ms(target);
                    self.snap = self.audio.snapshot();
                }
                None
            }
            JamRemote::Track {
                track,
                is_playing,
                position_ms,
                from_user_id,
            } => {
                let target = (*position_ms).max(0) as u64;
                self.jam_live_pos_ms = target;
                self.jam_live_wall_ms = now;
                self.jam_live_playing = *is_playing;
                if from_user_id.as_deref() == Some(my_uid) {
                    return None;
                }
                self.apply_jam_track(track.clone(), *is_playing, target)
            }
            JamRemote::Full {
                track,
                is_playing,
                position_ms,
                server_time_ms,
            } => {
                let target = (*position_ms + latency_ms(*server_time_ms)).max(0) as u64;
                self.jam_live_pos_ms = target;
                self.jam_live_wall_ms = now;
                self.jam_live_playing = *is_playing;
                track
                    .clone()
                    .and_then(|t| self.apply_jam_track(t, *is_playing, target))
            }
            JamRemote::Queue {
                queue,
                from_user_id,
            } => {
                if from_user_id.as_deref() == Some(my_uid) {
                    return None;
                }
                let allow_remote_queue = !self.jam_snap.is_main_host()
                    || self.jam_snap.room_mode == JAM_MODE_COLLABORATIVE;
                if !allow_remote_queue {
                    return None;
                }
                let jam_upcoming: Vec<PlayableTrack> =
                    queue.iter().map(Self::jam_track_to_playable).collect();
                let qkey = Self::jam_queue_key(&jam_upcoming);
                if qkey != self.jam_last_queue_key {
                    self.jam_last_queue_key = qkey;
                    self.jam_quiet_until_ms = now + 1000;
                    if self.snap.current.is_some() {
                        self.audio.replace_upcoming(jam_upcoming);
                        self.sync_snap_queue();
                        self.refresh_snap();
                        let tasks = self.prefetch_upcoming_queue_artwork(12);
                        return if tasks.is_empty() {
                            None
                        } else {
                            Some(Task::batch(tasks))
                        };
                    }
                }
                None
            }
        }
    }

    fn apply_jam_track(
        &mut self,
        track: JamTrack,
        is_playing: bool,
        pos_ms: u64,
    ) -> Option<Task<Message>> {
        let now = Self::jam_now_ms();
        let same = self
            .snap
            .current
            .as_ref()
            .map(|cur| {
                (!cur.video_id.is_empty() && cur.video_id == track.id)
                    || (cur.title.eq_ignore_ascii_case(&track.title)
                        && (cur.artist.is_empty()
                            || track.artist.is_empty()
                            || cur.artist.eq_ignore_ascii_case(&track.artist)))
            })
            .unwrap_or(false);

        self.jam_quiet_until_ms = now + if same { 900 } else { 2600 };
        self.jam_last_track_key = if !track.id.is_empty() {
            track.id.clone()
        } else {
            track.title.clone()
        };
        self.jam_last_playing = Some(is_playing);
        self.jam_last_pos_ms = pos_ms;
        self.jam_last_wall_ms = now;

        if same {
            if (self.snap.position_ms as i64 - pos_ms as i64).abs() > 1500 {
                self.audio.seek_ms(pos_ms);
            }
            if is_playing != self.snap.is_playing && !self.snap.is_loading {
                self.audio.toggle_play_pause();
            }
            self.snap = self.audio.snapshot();
            return None;
        }

        let is_yt_id = track.id.len() == 11
            && track
                .id
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-');

        if is_yt_id {
            let pt = Self::jam_track_to_playable(&track);
            self.pending_jam_seek_ms = Some((pt.queue_key(), pos_ms, !is_playing));
            let mut tasks = self.sync_local_queue_with_jam(pt.clone());
            tasks.push(self.start_playing_track(pt));
            return Some(Task::batch(tasks));
        }

        if !track.title.is_empty() {
            let yt = self.innertube.clone();
            let q = format!("{} {}", track.artist, track.title);
            return Some(Task::perform(
                async move { yt.search_songs(&q).await.ok().and_then(|mut s| s.drain(..).next()) },
                move |maybe| match maybe {
                    Some(pt) => Message::JamTrackMatched(pt, pos_ms, is_playing),
                    None => Message::JamClearNotice,
                },
            ));
        }
        None
    }
}

pub(crate) fn format_ms(ms: u64) -> String {
    let total_sec = ms / 1000;
    let m = total_sec / 60;
    let s = total_sec % 60;
    format!("{m:02}:{s:02}")
}

/// Samples up to ~192 evenly spaced pixels from decoded RGBA artwork to derive a moody,
/// vibrant accent/stage color without touching extra RAM.
fn extract_cover_tint_rgba(rgba: &[u8]) -> Option<iced::Color> {
    let pixel_count = rgba.len() / 4;
    if pixel_count == 0 {
        return None;
    }
    let step = (pixel_count / 192).max(1);
    let mut sum_r = 0.0_f32;
    let mut sum_g = 0.0_f32;
    let mut sum_b = 0.0_f32;
    let mut weight_sum = 0.0_f32;
    for idx in (0..pixel_count).step_by(step) {
        let base = idx * 4;
        let a = rgba[base + 3] as f32 / 255.0;
        if a < 0.25 {
            continue;
        }
        let r = rgba[base] as f32 / 255.0;
        let g = rgba[base + 1] as f32 / 255.0;
        let b = rgba[base + 2] as f32 / 255.0;
        let max_c = r.max(g).max(b);
        let min_c = r.min(g).min(b);
        let sat = if max_c > 0.001 {
            (max_c - min_c) / max_c
        } else {
            0.0
        };
        let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        // Prefer rich saturated mid-tones over near-black or near-white background margins.
        let lum_weight = 1.0 - ((luma - 0.45).abs() * 1.4).clamp(0.0, 0.85);
        let w = (0.25 + sat * 2.6) * lum_weight * a;
        sum_r += r * w;
        sum_g += g * w;
        sum_b += b * w;
        weight_sum += w;
    }
    if weight_sum <= 0.001 {
        return None;
    }
    let r = (sum_r / weight_sum).clamp(0.08, 0.92);
    let g = (sum_g / weight_sum).clamp(0.08, 0.92);
    let b = (sum_b / weight_sum).clamp(0.08, 0.92);
    Some(iced::Color::from_rgb(r, g, b))
}

fn compact_artwork_url(url: &str) -> String {
    if (url.contains("googleusercontent.com") || url.contains("ggpht.com"))
        && let Some(eq_idx) = url.rfind('=')
    {
        let suffix = &url[eq_idx + 1..];
        if (suffix.starts_with('w') || suffix.starts_with('s'))
            && suffix.chars().any(|c| c.is_ascii_digit())
        {
            return format!("{}=w256-h256-l85-rj", &url[..eq_idx]);
        }
    }
    if url.contains("i.scdn.co/image/ab67616d0000b273") {
        return url.replacen("ab67616d0000b273", "ab67616d00001e02", 1);
    }
    url.to_string()
}

/// High-resolution cover URL for hero Album/Artist/Playlist headers and Now Playing stages.
fn compact_hero_artwork_url(url: &str) -> String {
    if (url.contains("googleusercontent.com") || url.contains("ggpht.com"))
        && let Some(eq_idx) = url.rfind('=')
    {
        let suffix = &url[eq_idx + 1..];
        if (suffix.starts_with('w') || suffix.starts_with('s'))
            && suffix.chars().any(|c| c.is_ascii_digit())
        {
            return format!("{}=w600-h600-l90-rj", &url[..eq_idx]);
        }
    }
    if url.contains("i.scdn.co/image/ab67616d00001e02") {
        return url.replacen("ab67616d00001e02", "ab67616d0000b273", 1);
    }
    url.to_string()
}

async fn fetch_artwork_payload(
    key: String,
    fetch_url: String,
    max_px: u32,
) -> (String, Option<ArtworkPayload>) {
    // Support local custom uploaded cover files cleanly without hitting HTTP or disk cache duplication
    if !fetch_url.starts_with("http://") && !fetch_url.starts_with("https://") {
        let path = std::path::PathBuf::from(&fetch_url);
        let payload = if let Ok(bytes) = tokio::fs::read(&path).await {
            if bytes.is_empty() {
                None
            } else {
                tokio::task::spawn_blocking(move || downscale_artwork_to(bytes, max_px))
                    .await
                    .ok()
            }
        } else {
            None
        };
        return (key, payload);
    }

    let disk_path = artwork_disk_cache_dir().map(|dir| artwork_disk_path(&dir, &fetch_url));
    if let Some(ref path) = disk_path {
        if let Ok(cached) = tokio::fs::read(path).await {
            if !cached.is_empty() {
                let payload = tokio::task::spawn_blocking(move || downscale_artwork_to(cached, max_px))
                    .await
                    .ok();
                if payload.is_some() {
                    return (key, payload);
                }
            }
        }
    }
    let http = shared_http_client();
    let raw_bytes = match http
        .get(&fetch_url)
        .timeout(Duration::from_secs(10))
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => resp.bytes().await.ok().map(|b| b.to_vec()),
        _ => None,
    };
    let payload = match raw_bytes {
        Some(bytes) => tokio::task::spawn_blocking(move || {
            if let Some(ref path) = disk_path {
                let _ = write_bytes_atomic(path, &bytes);
            }
            downscale_artwork_to(bytes, max_px)
        })
        .await
        .ok(),
        None => None,
    };
    (key, payload)
}

fn same_detail_target(a: &DetailView, b: &DetailView) -> bool {
    match (a, b) {
        (DetailView::None, DetailView::None) => true,
        (DetailView::Album(x), DetailView::Album(y)) => x.browse_id == y.browse_id,
        (DetailView::Artist(x), DetailView::Artist(y)) => x.browse_id == y.browse_id,
        (DetailView::Playlist(x), DetailView::Playlist(y)) => x.id == y.id,
        (DetailView::SavedPlaylist(x), DetailView::SavedPlaylist(y)) => x == y,
        _ => false,
    }
}

fn artist_banner_fetch_url(url: &str) -> String {
    if (url.contains("googleusercontent.com") || url.contains("ggpht.com"))
        && let Some(eq_idx) = url.rfind('=')
    {
        let suffix = &url[eq_idx + 1..];
        if (suffix.starts_with('w') || suffix.starts_with('s'))
            && suffix.chars().any(|c| c.is_ascii_digit())
        {
            return format!("{}=w720-h300-p-l85-rj", &url[..eq_idx]);
        }
    }
    url.to_string()
}

fn downscale_banner(bytes: Vec<u8>) -> Option<iced_image::Handle> {
    if let Ok(img) = image::load_from_memory(&bytes) {
        let (w, h) = (img.width(), img.height());
        let resized = if w > 720 || h > 320 {
            img.thumbnail(720, 320)
        } else {
            img
        };
        let rgba = resized.to_rgba8();
        return Some(iced_image::Handle::from_rgba(
            rgba.width(),
            rgba.height(),
            rgba.into_raw(),
        ));
    }
    None
}

fn artwork_disk_cache_dir() -> Option<std::path::PathBuf> {
    directories::ProjectDirs::from("app", "rustwave", "RustWave")
        .map(|d| d.cache_dir().join("art"))
}

fn artwork_disk_path(cache_dir: &std::path::Path, fetch_url: &str) -> std::path::PathBuf {
    use sha1::{Digest, Sha1};
    let digest = Sha1::digest(fetch_url.as_bytes());
    cache_dir.join(hex::encode(digest))
}

fn write_bytes_atomic(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    static NEXT_PART_SEQ: AtomicU64 = AtomicU64::new(0);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let seq = NEXT_PART_SEQ.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("art");
    let part = path.with_file_name(format!("{file_name}.part.{}.{seq}", std::process::id()));
    let write_res = std::fs::write(&part, bytes).and_then(|()| std::fs::rename(&part, path));
    if write_res.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    write_res
}

fn downscale_artwork_to(bytes: Vec<u8>, max_px: u32) -> ArtworkPayload {
    if let Ok(img) = image::load_from_memory(&bytes) {
        let (w, h) = (img.width(), img.height());
        let resized = if w > max_px || h > max_px {
            img.thumbnail(max_px, max_px)
        } else {
            img
        };
        let rgba = resized.to_rgba8();
        return ArtworkPayload::Rgba(rgba.width(), rgba.height(), rgba.into_raw());
    }
    ArtworkPayload::Bytes(bytes)
}

fn short_key_hash(raw: &str) -> String {
    use sha1::{Digest, Sha1};
    let hex_str = hex::encode(Sha1::digest(raw.as_bytes()));
    hex_str.chars().take(12).collect()
}

fn custom_covers_dir() -> Option<std::path::PathBuf> {
    directories::ProjectDirs::from("app", "rustwave", "RustWave")
        .map(|d| d.data_local_dir().join("custom_covers"))
}

async fn pick_and_copy_custom_cover(slug: &str) -> Result<Option<String>, String> {
    let output = tokio::process::Command::new("zenity")
        .args([
            "--file-selection",
            "--title=Choose Custom Cover",
            "--file-filter=Images | *.png *.jpg *.jpeg *.webp *.bmp *.gif *.PNG *.JPG *.JPEG *.WEBP",
        ])
        .output()
        .await
        .map_err(|e| format!("Failed to open file picker (zenity): {e}"))?;

    if !output.status.success() {
        return Ok(None);
    }
    let picked = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if picked.is_empty() {
        return Ok(None);
    }

    let src_path = std::path::PathBuf::from(&picked);
    let slug = slug.to_string();
    tokio::task::spawn_blocking(move || {
        let bytes = std::fs::read(&src_path)
            .map_err(|e| format!("Could not read selected image: {e}"))?;
        if image::load_from_memory(&bytes).is_err() {
            return Err("Selected file is not a valid image.".to_string());
        }
        let dir = custom_covers_dir()
            .ok_or_else(|| "Could not resolve local data directory".to_string())?;
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("Could not create covers folder: {e}"))?;
        let ext = src_path
            .extension()
            .and_then(|e| e.to_str())
            .filter(|e| e.len() <= 5 && e.chars().all(|c| c.is_ascii_alphanumeric()))
            .unwrap_or("png");
        let epoch_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let safe_slug: String = slug
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
            .collect();
        let dest = dir.join(format!("{safe_slug}_{epoch_ms}.{ext}"));
        std::fs::write(&dest, &bytes)
            .map_err(|e| format!("Failed to save custom cover: {e}"))?;
        Ok(Some(dest.to_string_lossy().into_owned()))
    })
    .await
    .map_err(|e| format!("Cover import task failed: {e}"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_software_vulkan_icds() {
        assert!(is_hw_vulkan_icd_name("intel_icd.x86_64.json"));
        assert!(is_hw_vulkan_icd_name("radeon_icd.x86_64.json"));
        assert!(!is_hw_vulkan_icd_name("lvp_icd.x86_64.json"));
        assert!(!is_hw_vulkan_icd_name("lavapipe.json"));
    }

    #[test]
    fn keeps_modern_fonts_and_prunes_archaic_scripts() {
        assert!(is_essential_font_family("adwaita sans"));
        assert!(is_essential_font_family("noto sans devanagari ui"));
        assert!(is_essential_font_family("noto sans cjk jp"));
        assert!(!is_essential_font_family("noto sans duployan"));
        assert!(!is_essential_font_family("noto sans signwriting"));
        assert!(!is_essential_font_family("noto serif tangut"));
    }

    #[test]
    fn compacts_googleusercontent_artwork_urls() {
        let big = "https://lh3.googleusercontent.com/abc=w1200-h1200-l90-rj";
        assert_eq!(
            compact_artwork_url(big),
            "https://lh3.googleusercontent.com/abc=w256-h256-l85-rj"
        );
        let spotify = "https://i.scdn.co/image/ab67616d0000b2731234";
        assert_eq!(
            compact_artwork_url(spotify),
            "https://i.scdn.co/image/ab67616d00001e021234"
        );
        let other = "https://example.com/cover.jpg";
        assert_eq!(compact_artwork_url(other), other);
    }

    #[test]
    fn persisted_session_roundtrips_with_defaults() {
        let s = PersistedSessionState {
            nav: NavDestination::Playlists,
            right_panel: RightPanelKind::Lyrics,
            settings_section: SettingsSection::Integrations,
            rail_expanded: false,
            queue: vec![PlayableTrack::new("Track One", "Artist")],
            queue_index: 0,
            position_ms: 42_500,
            duration_ms: 195_000,
        };
        let raw = serde_json::to_string(&s).expect("serialize session");
        let parsed: PersistedSessionState = serde_json::from_str(&raw).expect("deserialize session");
        assert_eq!(parsed.nav, NavDestination::Playlists);
        assert_eq!(parsed.right_panel, RightPanelKind::Lyrics);
        assert_eq!(parsed.settings_section, SettingsSection::Integrations);
        assert!(!parsed.rail_expanded);
        assert_eq!(parsed.queue.len(), 1);
        assert_eq!(parsed.position_ms, 42_500);
        let partial: PersistedSessionState =
            serde_json::from_str("{}").expect("partial session defaults");
        assert_eq!(partial.nav, NavDestination::Home);
        assert!(partial.rail_expanded);
    }

    #[test]
    fn atomic_disk_artwork_cache_roundtrips_cleanly() {
        let dir = std::env::temp_dir().join(format!("rw-art-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let p1 = artwork_disk_path(&dir, "https://example.com/a.jpg");
        let p2 = artwork_disk_path(&dir, "https://example.com/b.jpg");
        assert_ne!(p1, p2);
        write_bytes_atomic(&p1, b"fake-image-bytes").expect("atomic art write");
        assert_eq!(std::fs::read(&p1).expect("read cached art"), b"fake-image-bytes");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn detail_target_tracks_route_keys_without_retaining_payloads() {
        let album = YouTubeAlbumResult {
            browse_id: "MPRE123".into(),
            title: "Album".into(),
            artist: "Artist".into(),
            year: "2024".into(),
            artwork_url: String::new(),
            tracks: vec![],
        };
        let d = DetailView::Album(album);
        let t = DetailTarget::from_detail(&d);
        assert_eq!(t, DetailTarget::Album("MPRE123".into()));
        assert!(t.matches(&d));
        assert!(!DetailTarget::Album("OTHER".into()).matches(&d));
    }
}
