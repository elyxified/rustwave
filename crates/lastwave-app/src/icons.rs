use std::sync::OnceLock;

use iced::widget::{row, svg, text};
use iced::{Alignment, Color, Element};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconKind {
    Play,
    Pause,
    SkipPrev,
    SkipNext,
    Shuffle,
    Repeat,
    RepeatOne,
    VolumeHigh,
    VolumeLow,
    VolumeMute,
    HeartFilled,
    HeartOutline,
    Menu,
    Search,
    Back,
    Forward,
    ChevronDown,
    ChevronRight,
    Close,
    MoreDots,
    Expand,
    Refresh,
    Download,
    Folder,
    Settings,
    Sliders,
    QueueList,
    Lyrics,
    Sparkles,
    Palette,
    Plug,
    Cloud,
    Flask,
    Info,
    CheckOn,
    CheckOff,
    Disc,
    Dot,
    Home,
    Chart,
    Podcast,
    MusicNote,
}

const SVG_PLAY: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" d="M7 4.5v15l12-7.5z"/></svg>"##;
const SVG_PAUSE: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" d="M6.5 5h4v14h-4zm7 0h4v14h-4z"/></svg>"##;
const SVG_SKIP_PREV: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" d="M6 5h2.4v14H6zm3.6 7L19 5.5v13z"/></svg>"##;
const SVG_SKIP_NEXT: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" d="M15.6 5H18v14h-2.4zM5 5.5L14.4 12 5 18.5z"/></svg>"##;
const SVG_SHUFFLE: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" d="M10.6 9.2L5.4 4 4 5.4l5.2 5.2 1.4-1.4zM14.5 4l2 2L4 18.6 5.4 20 18 7.4l2 2V4h-5.5zm.3 9.4l-1.4 1.4 3.1 3.1L14.5 20H20v-5.5l-2 2-3.2-3.1z"/></svg>"##;
const SVG_REPEAT: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" d="M7 7h10v3l4-4-4-4v3H5v6h2V7zm10 10H7v-3l-4 4 4 4v-3h12v-6h-2v4z"/></svg>"##;
const SVG_REPEAT_ONE: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" d="M7 7h10v3l4-4-4-4v3H5v6h2V7zm10 10H7v-3l-4 4 4 4v-3h12v-6h-2v4zm-4-2V9h-1l-2 1v1h1.5v4H13z"/></svg>"##;
const SVG_VOL_HIGH: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" d="M3 9v6h4l5 5V4L7 9H3zm13.5 3c0-1.8-1-3.3-2.5-4v8c1.5-.7 2.5-2.2 2.5-4zM14 3.2v2.1c2.9.9 5 3.5 5 6.7s-2.1 5.8-5 6.7v2.1c4-.9 7-4.5 7-8.8s-3-7.9-7-8.8z"/></svg>"##;
const SVG_VOL_LOW: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" d="M5 9v6h4l5 5V4L9 9H5zm11.5 3c0-1.8-1-3.3-2.5-4v8c1.5-.7 2.5-2.2 2.5-4z"/></svg>"##;
const SVG_VOL_MUTE: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" d="M16.5 12c0-1.8-1-3.3-2.5-4v2.2l2.5 2.5zm2.5 0c0 .9-.2 1.8-.5 2.6l1.5 1.5c.7-1.2 1-2.6 1-4.1 0-4.3-3-7.9-7-8.8v2.1c2.9.9 5 3.5 5 6.7zM4.3 3L3 4.3 7.7 9H3v6h4l5 5v-6.7l4.3 4.3c-.7.5-1.4.9-2.3 1.2v2.1c1.4-.3 2.6-.9 3.7-1.8L19.7 21 21 19.7l-9-9L4.3 3zM12 4L9.9 6.1 12 8.2V4z"/></svg>"##;
const SVG_HEART_FILLED: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" d="M12 21.35l-1.45-1.32C5.4 15.36 2 12.28 2 8.5 2 5.42 4.42 3 7.5 3c1.74 0 3.41.81 4.5 2.09C13.09 3.81 14.76 3 16.5 3 19.58 3 22 5.42 22 8.5c0 3.78-3.4 6.86-8.55 11.54L12 21.35z"/></svg>"##;
const SVG_HEART_OUTLINE: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" d="M16.5 3c-1.74 0-3.41.81-4.5 2.09C10.91 3.81 9.24 3 7.5 3 4.42 3 2 5.42 2 8.5c0 3.78 3.4 6.86 8.55 11.54L12 21.35l1.45-1.32C18.6 15.36 22 12.28 22 8.5 22 5.42 19.58 3 16.5 3zm-4.4 15.55l-.1.1-.1-.1C7.14 14.24 4 11.39 4 8.5 4 6.5 5.5 5 7.5 5c1.54 0 3.04.99 3.57 2.36h1.87C13.46 5.99 14.96 5 16.5 5c2 0 3.5 1.5 3.5 3.5 0 2.89-3.14 5.74-7.9 10.05z"/></svg>"##;
const SVG_MENU: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" d="M3 6h18v2H3zm0 5h18v2H3zm0 5h18v2H3z"/></svg>"##;
const SVG_SEARCH: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" d="M15.5 14h-.79l-.28-.27A6.5 6.5 0 1 0 14 15.5l.27.28v.79l5 5L20.5 19l-5-5zm-6 0A4.5 4.5 0 1 1 14 9.5 4.5 4.5 0 0 1 9.5 14z"/></svg>"##;
const SVG_BACK: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" d="M15.4 7.4L14 6l-6 6 6 6 1.4-1.4L10.8 12z"/></svg>"##;
const SVG_FORWARD: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" d="M10 6L8.6 7.4 13.2 12l-4.6 4.6L10 18l6-6z"/></svg>"##;
const SVG_CHEVRON_DOWN: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" d="M7.4 8.6L12 13.2l4.6-4.6L18 10l-6 6-6-6z"/></svg>"##;
const SVG_CHEVRON_RIGHT: &[u8] = SVG_FORWARD;
const SVG_CLOSE: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" d="M19 6.4L17.6 5 12 10.6 6.4 5 5 6.4 10.6 12 5 17.6 6.4 19 12 13.4 17.6 19 19 17.6 13.4 12z"/></svg>"##;
const SVG_MORE_DOTS: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" d="M6 10a2 2 0 1 0 0 4 2 2 0 0 0 0-4zm6 0a2 2 0 1 0 0 4 2 2 0 0 0 0-4zm6 0a2 2 0 1 0 0 4 2 2 0 0 0 0-4z"/></svg>"##;
const SVG_EXPAND: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" d="M7 14H5v5h5v-2H7v-3zm-2-4h2V7h3V5H5v5zm12 7h-3v2h5v-5h-2v3zM14 5v2h3v3h2V5h-5z"/></svg>"##;
const SVG_REFRESH: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" d="M17.65 6.35A7.96 7.96 0 0 0 12 4a8 8 0 1 0 7.75 10h-2.1A6 6 0 1 1 16.2 7.8L13 11h7V4l-2.35 2.35z"/></svg>"##;
const SVG_DOWNLOAD: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" d="M5 20h14v-2H5v2zM19 9h-4V3H9v6H5l7 7 7-7z"/></svg>"##;
const SVG_FOLDER: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" d="M10 4H4c-1.1 0-2 .9-2 2v12c0 1.1.9 2 2 2h16c1.1 0 2-.9 2-2V8c0-1.1-.9-2-2-2h-8l-2-2z"/></svg>"##;
const SVG_SETTINGS: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" d="M19.14 12.94c.04-.3.06-.61.06-.94s-.02-.64-.07-.94l2.03-1.58a.5.5 0 0 0 .12-.61l-1.92-3.32a.5.5 0 0 0-.59-.22l-2.39.96a7.1 7.1 0 0 0-1.62-.94l-.36-2.54a.49.49 0 0 0-.48-.41h-3.84a.49.49 0 0 0-.47.41l-.36 2.54a7.3 7.3 0 0 0-1.63.94l-2.39-.96a.48.48 0 0 0-.59.22L2.74 8.87a.47.47 0 0 0 .12.61l2.03 1.58c-.05.3-.09.63-.09.94s.04.64.09.94l-2.03 1.58a.5.5 0 0 0-.12.61l1.92 3.32c.12.22.37.29.59.22l2.39-.96c.5.38 1.03.7 1.62.94l.36 2.54c.05.24.24.41.48.41h3.84c.24 0 .44-.17.47-.41l.36-2.54c.59-.24 1.13-.56 1.62-.94l2.39.96c.22.08.47 0 .59-.22l1.92-3.32c.12-.22.07-.47-.12-.61l-2.01-1.58zM12 15.6A3.6 3.6 0 1 1 12 8.4a3.6 3.6 0 0 1 0 7.2z"/></svg>"##;
const SVG_SLIDERS: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" d="M3 17v2h6v-2H3zM3 5v2h10V5H3zm10 16v-2h8v-2h-8v-2h-2v6h2zM7 9v2H3v2h4v2h2V9H7zm14 4v-2H11v2h10zm-6-4h2V7h4V5h-4V3h-2v6z"/></svg>"##;
const SVG_QUEUE_LIST: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" d="M3 6h14v2H3V6zm0 4h14v2H3v-2zm0 4h10v2H3v-2zm16-2v6l4-3-4-3z"/></svg>"##;
const SVG_LYRICS: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" d="M12 3v10.55A4 4 0 1 0 14 17V7h4V3h-6z"/></svg>"##;
const SVG_SPARKLES: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" d="M12 2l2.1 5.9L20 10l-5.9 2.1L12 18l-2.1-5.9L4 10l5.9-2.1L12 2zm7 12l1.1 2.9L23 18l-2.9 1.1L19 22l-1.1-2.9L15 18l2.9-1.1L19 14z"/></svg>"##;
const SVG_PALETTE: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" d="M12 3a9 9 0 0 0 0 18c.83 0 1.5-.67 1.5-1.5 0-.39-.15-.74-.39-1.01-.23-.26-.38-.61-.38-.99 0-.83.67-1.5 1.5-1.5H16a5 5 0 0 0 5-5c0-4.42-4.03-8-9-8zm-5.5 9a1.5 1.5 0 1 1 0-3 1.5 1.5 0 0 1 0 3zm3-4a1.5 1.5 0 1 1 0-3 1.5 1.5 0 0 1 0 3zm5 0a1.5 1.5 0 1 1 0-3 1.5 1.5 0 0 1 0 3zm3 4a1.5 1.5 0 1 1 0-3 1.5 1.5 0 0 1 0 3z"/></svg>"##;
const SVG_PLUG: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" d="M16 7V3h-2v4h-4V3H8v4H6v5.5L9.5 16v5h5v-5L18 12.5V7h-2z"/></svg>"##;
const SVG_CLOUD: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" d="M19.35 10.04A7.49 7.49 0 0 0 12 4C9.11 4 6.6 5.64 5.35 8.04A5.99 5.99 0 0 0 0 14a6 6 0 0 0 6 6h13a5 5 0 0 0 .35-9.96z"/></svg>"##;
const SVG_FLASK: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" d="M7 2v2h1v4.5l-4.6 8.05A2 2 0 0 0 5.13 20h13.74a2 2 0 0 0 1.73-3.45L16 8.5V4h1V2H7zm3 2h4v5l2.5 4.4H7.5L10 9V4z"/></svg>"##;
const SVG_INFO: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" d="M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20zm1 15h-2v-6h2v6zm0-8h-2V7h2v2z"/></svg>"##;
const SVG_CHECK_ON: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" d="M19 3H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2V5a2 2 0 0 0-2-2zm-9 14l-5-5 1.4-1.4L10 14.2l7.6-7.6L19 8l-9 9z"/></svg>"##;
const SVG_CHECK_OFF: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" d="M19 5v14H5V5h14m0-2H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2V5a2 2 0 0 0-2-2z"/></svg>"##;
const SVG_DISC: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" d="M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20zm0 13a3 3 0 1 1 0-6 3 3 0 0 1 0 6zm0-4.2a1.2 1.2 0 1 0 0 2.4 1.2 1.2 0 0 0 0-2.4z"/></svg>"##;
const SVG_DOT: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><circle cx="12" cy="12" r="5" fill="#fff"/></svg>"##;
const SVG_HOME: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" d="M10 20v-6h4v6h5v-8h3L12 3 2 12h3v8z"/></svg>"##;
const SVG_CHART: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" d="M5 9.2h3V19H5zM10.6 5h2.8v14h-2.8zm5.6 8H19v6h-2.8z"/></svg>"##;
const SVG_PODCAST: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" d="M12 1a11 11 0 0 0-7.78 18.78l1.42-1.42A9 9 0 1 1 18.36 18.36l1.42 1.42A11 11 0 0 0 12 1zm0 5a6 6 0 0 0-4.24 10.24l1.42-1.42a4 4 0 1 1 5.64 0l1.42 1.42A6 6 0 0 0 12 6zm0 4a2 2 0 1 0 1.4 3.42L12 22h-2l.6-8.58A2 2 0 0 0 12 10z"/></svg>"##;
const SVG_MUSIC_NOTE: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" d="M12 3v10.55a4 4 0 1 0 2 3.45V7h5V3h-7z"/></svg>"##;

fn cached_handle(kind: IconKind) -> svg::Handle {
    macro_rules! slot {
        ($bytes:expr) => {{
            static CACHE: OnceLock<svg::Handle> = OnceLock::new();
            CACHE
                .get_or_init(|| svg::Handle::from_memory($bytes))
                .clone()
        }};
    }
    match kind {
        IconKind::Play => slot!(SVG_PLAY),
        IconKind::Pause => slot!(SVG_PAUSE),
        IconKind::SkipPrev => slot!(SVG_SKIP_PREV),
        IconKind::SkipNext => slot!(SVG_SKIP_NEXT),
        IconKind::Shuffle => slot!(SVG_SHUFFLE),
        IconKind::Repeat => slot!(SVG_REPEAT),
        IconKind::RepeatOne => slot!(SVG_REPEAT_ONE),
        IconKind::VolumeHigh => slot!(SVG_VOL_HIGH),
        IconKind::VolumeLow => slot!(SVG_VOL_LOW),
        IconKind::VolumeMute => slot!(SVG_VOL_MUTE),
        IconKind::HeartFilled => slot!(SVG_HEART_FILLED),
        IconKind::HeartOutline => slot!(SVG_HEART_OUTLINE),
        IconKind::Menu => slot!(SVG_MENU),
        IconKind::Search => slot!(SVG_SEARCH),
        IconKind::Back => slot!(SVG_BACK),
        IconKind::Forward => slot!(SVG_FORWARD),
        IconKind::ChevronDown => slot!(SVG_CHEVRON_DOWN),
        IconKind::ChevronRight => slot!(SVG_CHEVRON_RIGHT),
        IconKind::Close => slot!(SVG_CLOSE),
        IconKind::MoreDots => slot!(SVG_MORE_DOTS),
        IconKind::Expand => slot!(SVG_EXPAND),
        IconKind::Refresh => slot!(SVG_REFRESH),
        IconKind::Download => slot!(SVG_DOWNLOAD),
        IconKind::Folder => slot!(SVG_FOLDER),
        IconKind::Settings => slot!(SVG_SETTINGS),
        IconKind::Sliders => slot!(SVG_SLIDERS),
        IconKind::QueueList => slot!(SVG_QUEUE_LIST),
        IconKind::Lyrics => slot!(SVG_LYRICS),
        IconKind::Sparkles => slot!(SVG_SPARKLES),
        IconKind::Palette => slot!(SVG_PALETTE),
        IconKind::Plug => slot!(SVG_PLUG),
        IconKind::Cloud => slot!(SVG_CLOUD),
        IconKind::Flask => slot!(SVG_FLASK),
        IconKind::Info => slot!(SVG_INFO),
        IconKind::CheckOn => slot!(SVG_CHECK_ON),
        IconKind::CheckOff => slot!(SVG_CHECK_OFF),
        IconKind::Disc => slot!(SVG_DISC),
        IconKind::Dot => slot!(SVG_DOT),
        IconKind::Home => slot!(SVG_HOME),
        IconKind::Chart => slot!(SVG_CHART),
        IconKind::Podcast => slot!(SVG_PODCAST),
        IconKind::MusicNote => slot!(SVG_MUSIC_NOTE),
    }
}

pub fn ui_icon<'a, M: 'a>(kind: IconKind, size: f32, color: Color) -> Element<'a, M> {
    svg(cached_handle(kind))
        .width(size)
        .height(size)
        .style(move |_theme, _status| svg::Style { color: Some(color) })
        .into()
}

pub fn icon_label<'a, M: 'a>(
    kind: IconKind,
    label: impl Into<String>,
    icon_size: f32,
    text_size: f32,
    color: Color,
) -> Element<'a, M> {
    let s = label.into();
    let adv = !s.is_ascii();
    let mut txt = text(s).size(text_size).color(color);
    if adv {
        txt = txt.shaping(iced::widget::text::Shaping::Advanced);
    }
    row![ui_icon(kind, icon_size, color), txt]
        .spacing(6)
        .align_y(Alignment::Center)
        .into()
}
