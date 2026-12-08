use std::sync::Arc;

use iced::widget::canvas::{self, gradient, Canvas, Frame, Path, Stroke};
use iced::widget::text::{Span, Wrapping};
use iced::widget::{
    Column, Row, Space, button, column, container, horizontal_space, image as iced_image,
    mouse_area, pick_list, rich_text, row, scrollable, slider, span, stack, text, text_input,
    tooltip, vertical_space,
};
use iced::{Alignment, Background, Border, Color, Element, Font, Length, Padding, Point, Rectangle};

use lastwave_audio::{
    EQ_BAND_FREQS_HZ, EQ_MAX_GAIN_DB, EqualizerPresets, HeadphoneProfiles, eq_band_label,
};
use lastwave_core::{
    AlbumStatRow, ArtistStatRow, HomeFeedMode, LocalPlayEntry, MiniPlayerStyle, NavDestination,
    NowPlayingStyle, PlayableTrack, RepeatMode, SettingsSection, StatsTimeRange, ThemeVariant,
    TrackStatRow,
};
use lastwave_innertube::YouTubeMusicEntity;
use lastwave_services::{
    JAM_MODE_HOST_ONLY, JAM_STATIONS, JamPhase, ListenBrainzRange, LyricLine, LyricsProviderId,
    SpotifyHomeItem, normalize_lb_server, split_syllable_chars,
};

use crate::icons::{IconKind, icon_label, ui_icon};
use crate::theme::{
    UiColors, ambient_stage_style, art_frame_style, box_style, card_button_style,
    chip_button_style, dock_style, ghost_button_style, input_style, lerp_color, lyric_card_style,
    menu_style, modal_style, nav_button_style, on_accent, panel_style, pick_list_style,
    pill_button_style, primary_circle_button_style, resize_handle_style, scrollable_style,
    shell_style, slider_style, spotify_hero_style, topbar_style, track_row_button_style,
};
use crate::{
    ArtistDiscographyTab, DetailView, LastWaveApp, LibraryFolderFilter, Message, ResizeTarget,
    RightPanelKind, RowTrackAction, SearchFilter, StatsSort, StatsTab, TrackQueue, format_ms,
};

const FONT_BOLD: Font = Font {
    family: iced::font::Family::Name("Space Grotesk"),
    weight: iced::font::Weight::Bold,
    stretch: iced::font::Stretch::Normal,
    style: iced::font::Style::Normal,
};
const FONT_MEDIUM: Font = Font {
    family: iced::font::Family::Name("Space Grotesk"),
    weight: iced::font::Weight::Medium,
    stretch: iced::font::Stretch::Normal,
    style: iced::font::Style::Normal,
};

const TRACK_ROW_HEIGHT: f32 = 58.0;
const TRACK_ROW_SPACING: f32 = 6.0;
const TRACK_ROW_PITCH: f32 = TRACK_ROW_HEIGHT + TRACK_ROW_SPACING;
const TABLE_ROW_HEIGHT: f32 = 52.0;
const TABLE_ROW_SPACING: f32 = 4.0;
const TABLE_ROW_PITCH: f32 = TABLE_ROW_HEIGHT + TABLE_ROW_SPACING;
const VIRTUAL_THRESHOLD: usize = 24;

#[inline]
fn uni_text<'a>(s: impl AsRef<str> + iced::widget::text::IntoFragment<'a>) -> iced::widget::Text<'a> {
    let adv = s.as_ref().chars().any(|ch| {
        !(ch.is_ascii()
            || matches!(
                ch,
                '\u{00A0}'..='\u{00FF}' | '–' | '—' | '…' | '’' | '‘' | '“' | '”' | '•'
            ))
    });
    let w = text(s);
    if adv {
        w.shaping(iced::widget::text::Shaping::Advanced)
    } else {
        w
    }
}

fn with_shortcut_tip<'a>(
    c: UiColors,
    content: impl Into<Element<'a, Message>>,
    tip: &'static str,
    position: tooltip::Position,
) -> Element<'a, Message> {
    tooltip(
        content,
        container(text(tip).size(11).color(c.text_primary)).padding([5, 9]),
        position,
    )
    .gap(6.0)
    .padding(0)
    .snap_within_viewport(true)
    .style(modal_style(c, 8.0))
    .into()
}

fn pill_fg(c: UiColors, filled: bool) -> Color {
    if filled {
        on_accent(c)
    } else {
        c.text_primary
    }
}

fn nav_fg(c: UiColors, active: bool) -> Color {
    if active {
        c.text_primary
    } else {
        c.text_secondary
    }
}

fn close_icon_btn<'a>(c: UiColors, msg: Message) -> Element<'a, Message> {
    button(ui_icon(IconKind::Close, 13.0, c.text_secondary))
        .padding([6, 8])
        .on_press(msg)
        .style(ghost_button_style(c, false))
        .into()
}

fn back_pill_btn<'a>(c: UiColors, msg: Message) -> Element<'a, Message> {
    button(icon_label(IconKind::Back, "Back", 14.0, 12.0, c.text_primary))
        .padding([7, 14])
        .on_press(msg)
        .style(pill_button_style(c, false))
        .into()
}

fn nav_dest_icon(dest: NavDestination, has_liked: bool) -> IconKind {
    match dest {
        NavDestination::Home => IconKind::Home,
        NavDestination::Search => IconKind::Search,
        NavDestination::Stats => IconKind::Chart,
        NavDestination::LikedSongs => {
            if has_liked {
                IconKind::HeartFilled
            } else {
                IconKind::HeartOutline
            }
        }
        NavDestination::Podcasts => IconKind::Podcast,
        NavDestination::Playlists => IconKind::QueueList,
        NavDestination::Library => IconKind::Folder,
        NavDestination::Jam => IconKind::Sparkles,
        NavDestination::Settings => IconKind::Settings,
        NavDestination::NowPlaying => IconKind::Disc,
    }
}

struct WavyProgressCanvas {
    ratio: f32,
    duration_ms: f32,
    phase: f32,
    is_playing: bool,
    accent: Color,
    track_bg: Color,
}

impl canvas::Program<Message> for WavyProgressCanvas {
    type State = bool;

    fn update(
        &self,
        dragging: &mut Self::State,
        event: canvas::Event,
        bounds: Rectangle,
        cursor: iced::mouse::Cursor,
    ) -> (canvas::event::Status, Option<Message>) {
        match event {
            canvas::Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left)) => {
                if let Some(pos) = cursor.position_in(bounds) {
                    *dragging = true;
                    let r = (pos.x / bounds.width.max(1.0)).clamp(0.0, 1.0);
                    return (
                        canvas::event::Status::Captured,
                        Some(Message::SeekChanged(r * self.duration_ms)),
                    );
                }
            }
            canvas::Event::Mouse(iced::mouse::Event::CursorMoved { .. }) => {
                if *dragging {
                    if let Some(pos) = cursor.position() {
                        let r = ((pos.x - bounds.x) / bounds.width.max(1.0)).clamp(0.0, 1.0);
                        return (
                            canvas::event::Status::Captured,
                            Some(Message::SeekChanged(r * self.duration_ms)),
                        );
                    }
                }
            }
            canvas::Event::Mouse(iced::mouse::Event::ButtonReleased(iced::mouse::Button::Left)) => {
                if *dragging {
                    *dragging = false;
                    return (canvas::event::Status::Captured, None);
                }
            }
            _ => {}
        }
        (canvas::event::Status::Ignored, None)
    }

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &iced::Renderer,
        _theme: &iced::Theme,
        bounds: Rectangle,
        _cursor: iced::mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let w = bounds.width.max(10.0);
        let mid_y = bounds.height * 0.5;
        let fill_x = (w * self.ratio.clamp(0.0, 1.0)).clamp(0.0, w);

        // Background track line from thumb to end
        if fill_x < w {
            let track_line = Path::line(Point::new(fill_x, mid_y), Point::new(w, mid_y));
            frame.stroke(
                &track_line,
                Stroke::default().with_color(self.track_bg).with_width(2.5),
            );
        }

        // Signature LastWave wavy progress path up to fill_x
        if fill_x > 2.0 {
            let mut builder = canvas::path::Builder::new();
            let amp = if self.is_playing { 3.2 } else { 1.4 };
            let freq = 0.28;
            let steps = (fill_x as usize / 2).max(2).min(240);
            for s in 0..=steps {
                let x = (s as f32 / steps as f32) * fill_x;
                let y = mid_y + (x * freq - self.phase).sin() * amp;
                if s == 0 {
                    builder.move_to(Point::new(x, y));
                } else {
                    builder.line_to(Point::new(x, y));
                }
            }
            frame.stroke(
                &builder.build(),
                Stroke::default().with_color(self.accent).with_width(2.6),
            );
        }

        // Scrub handle dot
        frame.fill(&Path::circle(Point::new(fill_x, mid_y), 5.0), self.accent);
        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        _state: &Self::State,
        bounds: Rectangle,
        cursor: iced::mouse::Cursor,
    ) -> iced::mouse::Interaction {
        if cursor.is_over(bounds) {
            iced::mouse::Interaction::Pointer
        } else {
            iced::mouse::Interaction::default()
        }
    }
}

struct AudioVisualizerCanvas {
    vu_level: f32,
    phase: f32,
    is_playing: bool,
    accent: Color,
    accent_dim: Color,
}

impl canvas::Program<Message> for AudioVisualizerCanvas {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &iced::Renderer,
        _theme: &iced::Theme,
        bounds: Rectangle,
        _cursor: iced::mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let bars = 24usize;
        let gap = 4.0;
        let bar_w = ((bounds.width - gap * (bars as f32 - 1.0)) / bars as f32).max(2.0);
        let max_h = (bounds.height - 8.0).max(8.0);
        let energy = if self.is_playing {
            (self.vu_level * 2.4).clamp(0.18, 1.0)
        } else {
            0.08
        };

        if !self.is_playing {
            let h = (0.08 * max_h).max(4.0);
            let y = bounds.height - h;
            for i in 0..bars {
                let x = (i as f32) * (bar_w + gap);
                let bar = Path::rounded_rectangle(Point::new(x, y), iced::Size::new(bar_w, h), 3.0.into());
                frame.fill(&bar, self.accent_dim);
            }
            return vec![frame.into_geometry()];
        }

        for i in 0..bars {
            let fi = i as f32;
            let wave = ((self.phase * (1.1 + (i % 5) as f32 * 0.25) + fi * 0.55).sin() * 0.5 + 0.5)
                * ((fi * 0.31 + self.phase * 0.7).cos() * 0.35 + 0.65);
            let h = (wave * energy * max_h).max(4.0);
            let x = fi * (bar_w + gap);
            let y = bounds.height - h;
            let bar = Path::rounded_rectangle(Point::new(x, y), iced::Size::new(bar_w, h), 3.0.into());
            let col = lerp_color(self.accent_dim, self.accent, (h / max_h).clamp(0.0, 1.0));
            frame.fill(&bar, col);
        }

        vec![frame.into_geometry()]
    }
}

struct LyricsFadeCanvas<'a> {
    top: bool,
    surface: Color,
    cache: &'a canvas::Cache,
}

impl canvas::Program<Message> for LyricsFadeCanvas<'_> {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &iced::Renderer,
        _theme: &iced::Theme,
        bounds: Rectangle,
        _cursor: iced::mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let geom = self.cache.draw(renderer, bounds.size(), |frame| {
            let h = bounds.height.max(1.0);
            let opaque = Color {
                a: 0.96,
                ..self.surface
            };
            let clear = Color {
                a: 0.0,
                ..self.surface
            };
            let (start_col, end_col) = if self.top {
                (opaque, clear)
            } else {
                (clear, opaque)
            };
            let grad = gradient::Linear::new(Point::ORIGIN, Point::new(0.0, h))
                .add_stop(0.0, start_col)
                .add_stop(1.0, end_col);
            frame.fill_rectangle(Point::ORIGIN, bounds.size(), canvas::Fill::from(grad));
        });
        vec![geom]
    }
}

struct FullBleedEdgeFadeCanvas {
    bg: Color,
    fade_right: bool,
}

impl canvas::Program<Message> for FullBleedEdgeFadeCanvas {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &iced::Renderer,
        _theme: &iced::Theme,
        bounds: Rectangle,
        _cursor: iced::mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let w = bounds.width.max(1.0);
        let h = bounds.height.max(1.0);
        let clear = Color {
            a: 0.0,
            ..self.bg
        };
        if self.fade_right {
            // Smooth cover melt completing cleanly before the lyrics margin so text stays readable.
            let horiz = gradient::Linear::new(Point::new(w * 0.18, 0.0), Point::new(w * 0.95, 0.0))
                .add_stop(0.00, clear)
                .add_stop(0.20, Color { a: 0.12, ..self.bg })
                .add_stop(0.42, Color { a: 0.36, ..self.bg })
                .add_stop(0.64, Color { a: 0.68, ..self.bg })
                .add_stop(0.84, Color { a: 0.92, ..self.bg })
                .add_stop(1.00, Color { a: 1.00, ..self.bg });
            frame.fill_rectangle(Point::ORIGIN, bounds.size(), canvas::Fill::from(horiz));
            let cap = Path::rectangle(Point::new(w * 0.94, 0.0), iced::Size::new(w * 0.08, h));
            frame.fill(&cap, Color { a: 1.0, ..self.bg });
        }
        let bottom = gradient::Linear::new(Point::new(0.0, h * 0.50), Point::new(0.0, h))
            .add_stop(0.00, clear)
            .add_stop(0.52, Color { a: 0.42, ..self.bg })
            .add_stop(0.82, Color { a: 0.78, ..self.bg })
            .add_stop(1.00, Color { a: 0.95, ..self.bg });
        frame.fill_rectangle(Point::ORIGIN, bounds.size(), canvas::Fill::from(bottom));
        vec![frame.into_geometry()]
    }
}

struct PlayingBarsCanvas {
    phase: f32,
    vu_level: f32,
    color: Color,
}

impl canvas::Program<Message> for PlayingBarsCanvas {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &iced::Renderer,
        _theme: &iced::Theme,
        bounds: Rectangle,
        _cursor: iced::mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let bars = 4usize;
        let gap = 2.0;
        let bar_w = ((bounds.width - gap * (bars as f32 - 1.0)) / bars as f32).max(2.0);
        let max_h = bounds.height.max(6.0);
        let energy = (self.vu_level * 2.2).clamp(0.45, 1.0);
        for i in 0..bars {
            let fi = i as f32;
            let wave = ((self.phase * (1.7 + fi * 0.42) + fi * 1.15).sin() * 0.5 + 0.5)
                .max(0.22);
            let h = (wave * energy * max_h).max(3.0);
            let x = fi * (bar_w + gap);
            let y = max_h - h;
            let p = Path::rounded_rectangle(Point::new(x, y), iced::Size::new(bar_w, h), 1.5.into());
            frame.fill(&p, self.color);
        }
        vec![frame.into_geometry()]
    }
}

struct EqCurveCanvas<'a> {
    gains: [f32; 10],
    enabled: bool,
    accent: Color,
    grid: Color,
    cache: &'a canvas::Cache,
}

impl canvas::Program<Message> for EqCurveCanvas<'_> {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &iced::Renderer,
        _theme: &iced::Theme,
        bounds: Rectangle,
        _cursor: iced::mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let geom = self.cache.draw(renderer, bounds.size(), |frame| {
            let w = bounds.width;
            let h = bounds.height;
            let mid_y = h * 0.5;

            let zero_line = Path::line(Point::new(0.0, mid_y), Point::new(w, mid_y));
            frame.stroke(&zero_line, Stroke::default().with_color(self.grid).with_width(1.0));

            let mut builder = canvas::path::Builder::new();
            for (i, &gain) in self.gains.iter().enumerate() {
                let x = (i as f32 / 9.0) * (w - 16.0) + 8.0;
                let norm = if self.enabled {
                    (gain / EQ_MAX_GAIN_DB).clamp(-1.0, 1.0)
                } else {
                    0.0
                };
                let y = mid_y - norm * (h * 0.40);
                if i == 0 {
                    builder.move_to(Point::new(x, y));
                } else {
                    builder.line_to(Point::new(x, y));
                }
                frame.fill(
                    &Path::circle(Point::new(x, y), 3.5),
                    if self.enabled { self.accent } else { self.grid },
                );
            }
            frame.stroke(
                &builder.build(),
                Stroke::default()
                    .with_color(if self.enabled { self.accent } else { self.grid })
                    .with_width(2.0),
            );
        });
        vec![geom]
    }
}

impl LastWaveApp {
    pub(crate) fn view(&self) -> Element<'_, Message> {
        let c = self.colors();
        let is_glass = c.vibe == lastwave_core::UiVibe::Glass;
        let is_full_bleed_np = self.nav == NavDestination::NowPlaying
            && matches!(self.detail, DetailView::None)
            && self.prefs.lw_now_playing_style == NowPlayingStyle::FullBleed;
        let immersive_fs = self.window_fullscreen
            && self.nav == NavDestination::NowPlaying
            && matches!(self.detail, DetailView::None);

        let rail = self.view_rail(c);
        let main_content = self.view_main_content(c);

        let mut center_row = row![].spacing(if is_glass && !immersive_fs { 4.0 } else { 0.0 });
        if self.rail_expanded && !immersive_fs {
            center_row = center_row.push(rail);
            let resizing_rail = self.resizing == Some(ResizeTarget::LeftRail);
            let rail_handle = mouse_area(
                container(Space::new(Length::Fill, Length::Fill))
                    .width(Length::Fixed(5.0))
                    .height(Length::Fill)
                    .style(resize_handle_style(c, resizing_rail)),
            )
            .on_press(Message::StartResize(ResizeTarget::LeftRail))
            .interaction(iced::mouse::Interaction::ResizingHorizontally);
            center_row = center_row.push(rail_handle);
        }

        let main_pane = container(main_content)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(if is_full_bleed_np { 0 } else { 20 });
        let main_pane = if is_glass && !immersive_fs {
            main_pane.style(panel_style(c, c.surface, 14.0))
        } else {
            main_pane.style(move |_| box_style(Color::TRANSPARENT, Color::TRANSPARENT, 0.0))
        };
        center_row = center_row.push(main_pane);

        if let Some((panel_kind, anim_factor)) = self.visible_right_panel_state() {
            let resizing_right = self.resizing == Some(ResizeTarget::RightPanel);
            let right_handle = mouse_area(
                container(Space::new(Length::Fill, Length::Fill))
                    .width(Length::Fixed(5.0))
                    .height(Length::Fill)
                    .style(resize_handle_style(c, resizing_right)),
            )
            .on_press(Message::StartResize(ResizeTarget::RightPanel))
            .interaction(iced::mouse::Interaction::ResizingHorizontally);
            center_row = center_row.push(right_handle);
            let target_w = self.prefs.lw_right_panel_width.clamp(280.0, 620.0);
            let shown_w = (target_w * anim_factor).max(1.0);
            let panel: Element<'_, Message> = match panel_kind {
                RightPanelKind::Equalizer => self.view_eq_panel(c),
                RightPanelKind::Queue => self.view_queue_panel(c),
                RightPanelKind::Lyrics => self.view_lyrics_panel(c),
                RightPanelKind::FormatDetails => self.view_format_details_panel(c),
                RightPanelKind::Canvas => self.view_canvas_panel(c),
                RightPanelKind::None => Space::new(0, 0).into(),
            };
            center_row = center_row.push(
                container(panel)
                    .width(Length::Fixed(shown_w))
                    .height(Length::Fill)
                    .clip(true),
            );
        }

        let is_card_dock = self.prefs.lw_mini_style == MiniPlayerStyle::Card;
        let dock = container(self.view_player_dock(c))
            .padding(Padding {
                top: 0.0,
                right: if is_card_dock { 16.0 } else if is_glass { 0.0 } else { 8.0 },
                bottom: if is_card_dock { 12.0 } else if is_glass { 0.0 } else { 8.0 },
                left: if is_card_dock { 16.0 } else if is_glass { 0.0 } else { 8.0 },
            });

        let mut base = Column::new()
            .spacing(if is_glass && !immersive_fs { 8.0 } else if immersive_fs { 0.0 } else { 4.0 })
            .width(Length::Fill)
            .height(Length::Fill);
        if !immersive_fs {
            base = base.push(self.view_top_bar(c));
        }
        base = base.push(container(center_row).height(Length::Fill));
        base = base.push(dock);

        let root = container(base)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(if is_glass && !immersive_fs { 8 } else { 0 })
            .style(shell_style(c));

        let mut layers: Vec<Element<'_, Message>> = vec![root.into()];
        if self.command_palette_open {
            layers.push(self.view_command_palette(c));
        }
        if let Some(menu) = &self.context_menu {
            layers.push(self.view_track_context_menu(c, menu));
        }
        stack(layers).into()
    }

    fn view_top_bar(&self, c: UiColors) -> Element<'_, Message> {
        let toggle_rail_btn = with_shortcut_tip(
            c,
            button(ui_icon(
                IconKind::Menu,
                16.0,
                if self.rail_expanded {
                    c.text_primary
                } else {
                    c.text_secondary
                },
            ))
            .on_press(Message::ToggleRail)
            .padding([6, 8])
            .style(ghost_button_style(c, false)),
            "Toggle Navigation Sidebar",
            tooltip::Position::Bottom,
        );

        let back_btn = with_shortcut_tip(
            c,
            button(ui_icon(
                IconKind::Back,
                16.0,
                if self.nav_back.is_empty() {
                    c.text_tertiary
                } else {
                    c.text_primary
                },
            ))
            .on_press(Message::NavBack)
            .padding([6, 8])
            .style(ghost_button_style(c, false)),
            "Back (Alt+Left)",
            tooltip::Position::Bottom,
        );

        let fwd_btn = with_shortcut_tip(
            c,
            button(ui_icon(
                IconKind::Forward,
                16.0,
                if self.nav_forward.is_empty() {
                    c.text_tertiary
                } else {
                    c.text_primary
                },
            ))
            .on_press(Message::NavForward)
            .padding([6, 8])
            .style(ghost_button_style(c, false)),
            "Forward (Alt+Right)",
            tooltip::Position::Bottom,
        );

        let brand = row![
            iced_image(self.app_logo_handle.clone())
                .width(Length::Fixed(22.0))
                .height(Length::Fixed(22.0)),
            row![
                text("Rust")
                    .size(16)
                    .font(FONT_BOLD)
                    .color(c.text_primary),
                text("Wave")
                    .size(16)
                    .font(FONT_BOLD)
                    .color(Color::from_rgb(0.98, 0.24, 0.20)),
            ]
            .spacing(0),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let search_suffix: Element<'_, Message> = if self.search_query.is_empty() {
            container(text("Ctrl+F").size(10).color(c.text_tertiary))
                .padding([2, 7])
                .style(move |_| {
                    box_style(
                        Color {
                            a: 0.55,
                            ..c.surface_overlay
                        },
                        Color::TRANSPARENT,
                        6.0,
                    )
                })
                .into()
        } else {
            button(ui_icon(IconKind::Close, 12.0, c.text_secondary))
                .padding([3, 5])
                .on_press(Message::ClearSearchQuery)
                .style(ghost_button_style(c, false))
                .into()
        };

        let search_input = text_input("Search songs, artists, albums...", &self.search_query)
            .id(self.top_search_id.clone())
            .on_input(Message::TopSearchInputChanged)
            .on_submit(Message::TopSearchSubmitted)
            .size(12)
            .padding([4, 6])
            .width(Length::Fill)
            .style(move |_, _| text_input::Style {
                background: Background::Color(Color::TRANSPARENT),
                border: Border::default(),
                icon: c.text_secondary,
                placeholder: c.text_tertiary,
                value: c.text_primary,
                selection: Color {
                    a: 0.25,
                    ..c.accent
                },
            });

        let search_pill = container(
            row![
                button(ui_icon(IconKind::Search, 14.0, c.text_secondary))
                    .padding([3, 4])
                    .on_press(if self.search_query.trim().is_empty() {
                        Message::FocusTopSearch
                    } else {
                        Message::TopSearchSubmitted
                    })
                    .style(ghost_button_style(c, false)),
                search_input,
                search_suffix,
            ]
            .spacing(4)
            .align_y(Alignment::Center),
        )
        .width(Length::Fixed(316.0))
        .padding([3, 10])
        .style(move |_| {
            box_style(
                Color {
                    a: 0.72,
                    ..c.surface_raised
                },
                Color {
                    a: 0.28,
                    ..c.outline_soft
                },
                999.0,
            )
        });
        let search_bar = with_shortcut_tip(
            c,
            search_pill,
            "Search Spotify & YouTube Music (Ctrl+F or /)",
            tooltip::Position::Bottom,
        );

        let format_open = self.right_panel == RightPanelKind::FormatDetails;
        let bp_color = if format_open {
            c.accent
        } else if self.snap.bit_perfect_status.is_bit_perfect() {
            c.success
        } else {
            c.text_secondary
        };
        let audio_badge = with_shortcut_tip(
            c,
            button(
                text(format!(
                    "{} · {}",
                    self.snap.quality_badge,
                    if self.snap.bit_perfect_status.is_bit_perfect() {
                        "BIT-PERFECT"
                    } else {
                        "SHARED"
                    }
                ))
                .size(11)
                .color(bp_color),
            )
            .on_press(Message::ToggleFormatDetails)
            .padding([5, 10])
            .style(chip_button_style(c, format_open)),
            "Audio Format & Signal Path",
            tooltip::Position::Bottom,
        );

        let canvas_active = self.right_panel == RightPanelKind::Canvas;
        let canvas_btn = with_shortcut_tip(
            c,
            button(icon_label(
                IconKind::Sparkles,
                "Canvas",
                13.0,
                11.0,
                if canvas_active { c.accent } else { c.text_secondary },
            ))
            .on_press(Message::ToggleCanvas)
            .padding([5, 10])
            .style(chip_button_style(c, canvas_active)),
            "Toggle Visualizer Canvas (V)",
            tooltip::Position::Bottom,
        );

        let jam_active = self.jam_snap.phase == JamPhase::Active;
        let jam_highlighted = self.nav == NavDestination::Jam || jam_active;
        let jam_fg = if jam_highlighted { c.accent } else { c.text_secondary };
        let jam_content: Element<'_, Message> = if jam_active {
            icon_label(
                IconKind::Dot,
                format!("Jam ({})", self.jam_snap.people.len().max(1)),
                9.0,
                11.0,
                jam_fg,
            )
        } else {
            text("Jam").size(11).color(jam_fg).into()
        };
        let jam_btn = with_shortcut_tip(
            c,
            button(jam_content)
                .on_press(Message::Navigate(NavDestination::Jam))
                .padding([5, 10])
                .style(chip_button_style(c, jam_highlighted)),
            "Jam Listen Together",
            tooltip::Position::Bottom,
        );

        let next_theme = match self.prefs.lw_theme_variant {
            ThemeVariant::Graphite => ThemeVariant::Amoled,
            ThemeVariant::Amoled => ThemeVariant::Pearl,
            ThemeVariant::Pearl => ThemeVariant::Noctalia,
            ThemeVariant::Noctalia => ThemeVariant::Graphite,
        };
        let theme_active = self.prefs.lw_theme_variant == ThemeVariant::Noctalia;
        let theme_btn = with_shortcut_tip(
            c,
            button(
                icon_label(
                    IconKind::Palette,
                    match self.prefs.lw_theme_variant {
                        ThemeVariant::Graphite => "Graphite",
                        ThemeVariant::Amoled => "AMOLED",
                        ThemeVariant::Pearl => "Pearl",
                        ThemeVariant::Noctalia => "Noctalia",
                    },
                    12.0,
                    11.0,
                    if theme_active { c.accent } else { c.text_secondary },
                ),
            )
            .on_press(Message::SelectTheme(next_theme))
            .padding([5, 10])
            .style(chip_button_style(c, theme_active)),
            "Cycle Theme",
            tooltip::Position::Bottom,
        );

        let settings_active = self.nav == NavDestination::Settings;
        let settings_btn = with_shortcut_tip(
            c,
            button(ui_icon(
                IconKind::Settings,
                16.0,
                if settings_active { c.accent } else { c.text_secondary },
            ))
            .on_press(Message::Navigate(NavDestination::Settings))
            .padding([6, 8])
            .style(ghost_button_style(c, settings_active)),
            "Settings",
            tooltip::Position::Bottom,
        );

        let bar = row![
            toggle_rail_btn,
            back_btn,
            fwd_btn,
            Space::new(4, 1),
            brand,
            horizontal_space(),
            search_bar,
            horizontal_space(),
            audio_badge,
            canvas_btn,
            jam_btn,
            theme_btn,
            settings_btn,
        ]
        .spacing(6)
        .align_y(Alignment::Center);

        container(bar)
            .width(Length::Fill)
            .height(Length::Fixed(50.0))
            .padding([6, 14])
            .style(topbar_style(c))
            .into()
    }

    fn view_rail(&self, c: UiColors) -> Element<'_, Message> {
        let rail_w = self.prefs.lw_rail_width.clamp(180.0, 340.0);
        let is_glass = c.vibe == lastwave_core::UiVibe::Glass;
        let mut col = Column::new().spacing(2).width(Length::Fill);

        let nav_row_btn = |dest: NavDestination, label: String, active: bool, icon_color: Color, icon_kind: IconKind| -> Element<'_, Message> {
            let indicator = container(Space::new(3, 14))
                .style(move |_| box_style(
                    if active { c.accent } else { Color::TRANSPARENT },
                    Color::TRANSPARENT,
                    999.0,
                ));
            button(
                row![
                    indicator,
                    ui_icon(icon_kind, 15.0, icon_color),
                    text(label)
                        .size(13)
                        .font(if active { FONT_MEDIUM } else { Font::with_name("Space Grotesk") })
                        .color(nav_fg(c, active)),
                ]
                .spacing(9)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([7, 10])
            .on_press(Message::Navigate(dest))
            .style(nav_button_style(c, active))
            .into()
        };

        let sections: &[(&str, &[NavDestination])] = &[
            ("DISCOVER", &NavDestination::RAIL_LISTEN),
            ("YOUR LIBRARY", &NavDestination::RAIL_COLLECTION),
        ];
        for (title, items) in sections {
            col = col.push(
                container(text(*title).size(10).font(FONT_BOLD).color(c.text_tertiary))
                    .padding([8, 12]),
            );
            for &dest in *items {
                let active = self.nav == dest && matches!(self.detail, DetailView::None);
                let has_liked = !self.liked_tracks.is_empty();
                let label = if dest == NavDestination::LikedSongs && has_liked {
                    format!("{} ({})", dest.label(), self.liked_tracks.len())
                } else {
                    dest.label().to_string()
                };
                let icon_color = if dest == NavDestination::LikedSongs && has_liked {
                    c.accent
                } else if active {
                    c.accent
                } else {
                    nav_fg(c, active)
                };
                col = col.push(nav_row_btn(
                    dest,
                    label,
                    active,
                    icon_color,
                    nav_dest_icon(dest, has_liked),
                ));
            }
            if *title == "YOUR LIBRARY" {
                let lib_active = self.nav == NavDestination::Library && matches!(self.detail, DetailView::None);
                let dl_count = self.downloaded_tracks.len();
                let lib_label = if dl_count > 0 {
                    format!("Library ({dl_count} offline)")
                } else {
                    "Library".to_string()
                };
                col = col.push(nav_row_btn(
                    NavDestination::Library,
                    lib_label,
                    lib_active,
                    if lib_active { c.accent } else { nav_fg(c, lib_active) },
                    IconKind::Folder,
                ));
            }
        }

        // Scrollable imported & saved playlists directly accessible in sidebar like Spotify.
        let mut pl_col = Column::new().spacing(3).width(Length::Fill);
        if !self.playlists.is_empty() {
            pl_col = pl_col.push(
                container(
                    row![
                        text("PLAYLISTS").size(10).font(FONT_BOLD).color(c.text_tertiary),
                        horizontal_space(),
                        text(format!("{}", self.playlists.len()))
                            .size(10)
                            .color(c.text_tertiary),
                    ]
                    .align_y(Alignment::Center),
                )
                .padding([8, 12]),
            );
            for pl in &self.playlists {
                let active = matches!(self.detail, DetailView::SavedPlaylist(pid) if pid == pl.id);
                let thumb_url = {
                    let c = self.resolved_playlist_cover(pl);
                    if !c.is_empty() {
                        c
                    } else {
                        pl.tracks
                            .iter()
                            .map(|t| self.resolved_track_artwork(t))
                            .find(|u| !u.is_empty())
                            .unwrap_or("")
                    }
                };
                let row_btn = button(
                    row![
                        self.artwork_widget(c, thumb_url, 34.0),
                        column![
                            uni_text(&pl.title)
                                .size(12)
                                .font(if active { FONT_MEDIUM } else { Font::with_name("Space Grotesk") })
                                .color(if active { c.accent } else { c.text_primary })
                                .wrapping(Wrapping::None),
                            uni_text(format!("Playlist · {} tracks", pl.tracks.len()))
                                .size(10)
                                .color(c.text_secondary)
                                .wrapping(Wrapping::None),
                        ]
                        .spacing(1)
                        .width(Length::Fill)
                        .clip(true),
                    ]
                    .spacing(9)
                    .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .padding([5, 8])
                .on_press(Message::OpenSavedPlaylist(pl.id))
                .style(nav_button_style(c, active));
                pl_col = pl_col.push(row_btn);
            }
        } else {
            pl_col = pl_col.push(
                container(
                    text("Import a playlist to pin it here")
                        .size(11)
                        .color(c.text_tertiary),
                )
                .padding([10, 12]),
            );
        }

        col = col.push(
            scrollable(pl_col)
                .height(Length::Fill)
                .style(scrollable_style(c)),
        );
        col = col.push(
            container(text("SYSTEM").size(10).font(FONT_BOLD).color(c.text_tertiary))
                .padding([6, 12]),
        );
        for &dest in &NavDestination::RAIL_SYSTEM {
            let active = self.nav == dest && matches!(self.detail, DetailView::None);
            col = col.push(nav_row_btn(
                dest,
                dest.label().to_string(),
                active,
                if active { c.accent } else { nav_fg(c, active) },
                nav_dest_icon(dest, false),
            ));
        }

        let rail = container(col)
            .width(Length::Fixed(rail_w))
            .height(Length::Fill)
            .padding([8, 10]);
        if is_glass {
            rail.style(panel_style(c, c.rail_bg, 14.0)).into()
        } else {
            rail.style(panel_style(c, c.rail_bg, 10.0)).into()
        }
    }

    fn view_main_content(&self, c: UiColors) -> Element<'_, Message> {
        let banner = self.status_banner.as_ref().map(|msg| {
            container(
                row![
                    text(msg.as_str()).size(12).color(c.text_primary),
                    horizontal_space(),
                    close_icon_btn(c, Message::DismissBanner),
                ]
                .align_y(Alignment::Center),
            )
            .padding([8, 14])
            .width(Length::Fill)
            .style(panel_style(c, c.surface_raised, 10.0))
        });

        let body: Element<'_, Message> = match &self.detail {
            DetailView::Album(album) => self.view_album_detail(c, album),
            DetailView::Artist(artist) => self.view_artist_detail(c, artist),
            DetailView::Playlist(pl) => self.view_playlist_detail(c, pl),
            DetailView::SavedPlaylist(id) => self.view_saved_playlist_detail(c, *id),
            DetailView::None => match self.nav {
                NavDestination::Home => self.view_home(c),
                NavDestination::Search => self.view_search(c),
                NavDestination::Stats => self.view_stats(c),
                NavDestination::LikedSongs => self.view_liked_songs(c),
                NavDestination::Podcasts => self.view_podcasts(c),
                NavDestination::Playlists => self.view_playlists(c),
                NavDestination::Library => self.view_library(c),
                NavDestination::Jam => self.view_jam(c),
                NavDestination::Settings => self.view_settings_page(c),
                NavDestination::NowPlaying => self.view_now_playing(c),
            },
        };

        let mut col = Column::new().spacing(12);
        if let Some(b) = banner {
            col = col.push(b);
        }
        col = col.push(body);
        col.into()
    }

    fn resolved_artwork_handle(&self, url: &str, size: f32) -> Option<&iced_image::Handle> {
        let url = url.trim();
        if size >= 140.0 {
            if let Some((_, handle)) = self.hero_artwork.as_ref().filter(|(u, _)| u == url) {
                return Some(handle);
            }
        }
        self.artwork_cache.get(url)
    }

    fn artwork_widget(&self, c: UiColors, url: &str, size: f32) -> Element<'_, Message> {
        let radius = if size >= 80.0 { 10.0 } else { 7.0 };
        if let Some(handle) = self.resolved_artwork_handle(url, size) {
            container(
                iced_image(handle.clone())
                    .width(Length::Fixed(size))
                    .height(Length::Fixed(size)),
            )
            .clip(true)
            .style(art_frame_style(c, radius))
            .into()
        } else {
            container(ui_icon(
                IconKind::MusicNote,
                (size * 0.36).max(16.0),
                c.text_tertiary,
            ))
            .width(Length::Fixed(size))
            .height(Length::Fixed(size))
            .align_x(Alignment::Center)
            .align_y(Alignment::Center)
            .style(art_frame_style(c, radius))
            .into()
        }
    }

    fn view_track_row<'a>(
        &'a self,
        c: UiColors,
        track: &'a PlayableTrack,
        queue: &TrackQueue,
        idx: usize,
    ) -> Element<'a, Message> {
        let is_current = self
            .snap
            .current
            .as_ref()
            .map(|cur| cur.queue_key() == track.queue_key())
            .unwrap_or(false);

        let art = self.artwork_widget(c, self.resolved_track_artwork(track), 42.0);
        let dur = if track.duration_ms > 0 {
            format_ms(track.duration_ms)
        } else {
            String::new()
        };

        let title_color = if is_current { c.accent } else { c.text_primary };
        let playing_bars: Element<'a, Message> = if is_current
            && self.snap.is_playing
            && self.prefs.lw_animations_enabled
        {
            Canvas::new(PlayingBarsCanvas {
                phase: self.anim_phase,
                vu_level: self.snap.vu_level,
                color: c.accent,
            })
            .width(Length::Fixed(18.0))
            .height(Length::Fixed(14.0))
            .into()
        } else {
            Space::with_width(0).into()
        };
        let play_btn = button(
            row![
                art,
                column![
                    uni_text(&track.title)
                        .size(14)
                        .color(title_color)
                        .wrapping(Wrapping::None),
                    uni_text(if track.album.is_empty() {
                        track.artist.clone()
                    } else {
                        format!("{} · {}", track.artist, track.album)
                    })
                    .size(12)
                    .color(c.text_secondary)
                    .wrapping(Wrapping::None),
                ]
                .spacing(2)
                .width(Length::Fill)
                .clip(true),
                playing_bars,
                text(dur).size(12).color(c.text_tertiary),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([8, 10])
        .on_press(Message::PlayTrack(Arc::clone(queue), idx))
        .style(track_row_button_style(c, is_current));

        let liked = self.is_liked(track);
        let like_btn = button(ui_icon(
            if liked {
                IconKind::HeartFilled
            } else {
                IconKind::HeartOutline
            },
            14.0,
            if liked { c.accent } else { c.text_tertiary },
        ))
        .padding([7, 8])
        .on_press(Message::QueueRowAction(RowTrackAction::Like, Arc::clone(queue), idx))
        .style(ghost_button_style(c, liked));

        let menu_btn = button(ui_icon(IconKind::MoreDots, 15.0, c.text_secondary))
            .padding([7, 8])
            .on_press(Message::OpenTrackMenu(Arc::clone(queue), idx))
            .style(ghost_button_style(c, false));

        let mut row_el = row![play_btn, like_btn]
            .spacing(2)
            .align_y(Alignment::Center);

        if track.playback_url.is_empty() {
            row_el = row_el.push(
                button(ui_icon(IconKind::Download, 14.0, c.text_secondary))
                    .padding([7, 8])
                    .on_press(Message::QueueRowAction(RowTrackAction::Download, Arc::clone(queue), idx))
                    .style(ghost_button_style(c, false)),
            );
        }
        row_el = row_el.push(menu_btn);

        container(
            mouse_area(row_el)
                .on_right_press(Message::OpenTrackMenu(Arc::clone(queue), idx)),
        )
        .height(Length::Fixed(TRACK_ROW_HEIGHT))
        .width(Length::Fill)
        .clip(true)
        .into()
    }

    fn render_track_list<'a>(&'a self, c: UiColors, queue: &'a TrackQueue) -> Column<'a, Message> {
        let len = queue.len();
        if len == 0 {
            return Column::new();
        }
        if len <= VIRTUAL_THRESHOLD {
            let mut rows = Column::new().spacing(TRACK_ROW_SPACING);
            for (idx, t) in queue.iter().enumerate() {
                rows = rows.push(self.view_track_row(c, t, queue, idx));
            }
            return rows;
        }

        let view_h = if self.track_view_h > 80.0 {
            self.track_view_h
        } else {
            (self.window_size.height - 240.0).max(320.0)
        };
        let scroll_y = self.track_scroll_y.max(0.0);
        let first = ((scroll_y / TRACK_ROW_PITCH).floor() as isize - 6).max(0) as usize;
        let first = first.min(len.saturating_sub(1));
        let visible_count = (view_h / TRACK_ROW_PITCH).ceil() as usize + 14;
        let end = (first + visible_count).min(len);

        let top_pad = (first as f32) * TRACK_ROW_PITCH;
        let bottom_pad = ((len - end) as f32) * TRACK_ROW_PITCH;

        let mut visible_rows = Column::new().spacing(TRACK_ROW_SPACING);
        for idx in first..end {
            visible_rows = visible_rows.push(self.view_track_row(c, &queue[idx], queue, idx));
        }

        let mut wrapper = Column::new().spacing(0);
        if top_pad > 0.0 {
            wrapper = wrapper.push(Space::with_height(top_pad));
        }
        wrapper = wrapper.push(visible_rows);
        if bottom_pad > 0.0 {
            wrapper = wrapper.push(Space::with_height(bottom_pad));
        }
        wrapper
    }

    fn view_track_list_scrollable<'a>(
        &'a self,
        c: UiColors,
        queue: &'a TrackQueue,
    ) -> Element<'a, Message> {
        scrollable(self.render_track_list(c, queue))
            .id(self.track_scroll_id.clone())
            .on_scroll(Message::TrackListScrolled)
            .height(Length::Fill)
            .style(scrollable_style(c))
            .into()
    }

    fn view_collection_mosaic<'a>(
        &'a self,
        c: UiColors,
        cover_url: &str,
        tracks: &[PlayableTrack],
        size: f32,
    ) -> Element<'a, Message> {
        let trimmed = cover_url.trim();
        if !trimmed.is_empty()
            && (self.resolved_artwork_handle(trimmed, size).is_some()
                || (!trimmed.starts_with("http://") && !trimmed.starts_with("https://")))
        {
            return self.artwork_widget(c, trimmed, size);
        }
        let mut unique: Vec<&str> = Vec::with_capacity(4);
        for t in tracks {
            let u = self.resolved_track_artwork(t).trim();
            if !u.is_empty() && !unique.contains(&u) {
                unique.push(u);
                if unique.len() == 4 {
                    break;
                }
            }
        }
        if unique.len() == 4 {
            let half = size * 0.5;
            return container(
                column![
                    row![
                        self.artwork_widget(c, unique[0], half),
                        self.artwork_widget(c, unique[1], half),
                    ]
                    .spacing(0),
                    row![
                        self.artwork_widget(c, unique[2], half),
                        self.artwork_widget(c, unique[3], half),
                    ]
                    .spacing(0),
                ]
                .spacing(0),
            )
            .width(Length::Fixed(size))
            .height(Length::Fixed(size))
            .clip(true)
            .style(art_frame_style(c, 12.0))
            .into();
        }
        let single = if !trimmed.is_empty() {
            trimmed
        } else {
            unique.first().copied().unwrap_or("")
        };
        self.artwork_widget(c, single, size)
    }

    fn collection_tint(&self, c: UiColors, cover_url: &str, tracks: &[PlayableTrack]) -> Color {
        let primary = cover_url.trim();
        if !primary.is_empty() {
            return self.tint_for_url(c, primary);
        }
        for t in tracks.iter().take(6) {
            let u = self.resolved_track_artwork(t).trim();
            if !u.is_empty() {
                if let Some(&col) = self.artwork_tints.get(u) {
                    return col;
                }
            }
        }
        c.accent
    }

    fn view_spotify_track_row<'a>(
        &'a self,
        c: UiColors,
        track: &'a PlayableTrack,
        queue: &TrackQueue,
        idx: usize,
        fallback_album: &'a str,
    ) -> Element<'a, Message> {
        let is_current = self
            .snap
            .current
            .as_ref()
            .map(|cur| cur.queue_key() == track.queue_key())
            .unwrap_or(false);

        let index_cell: Element<'a, Message> = if is_current
            && self.snap.is_playing
            && self.prefs.lw_animations_enabled
        {
            container(
                Canvas::new(PlayingBarsCanvas {
                    phase: self.anim_phase,
                    vu_level: self.snap.vu_level,
                    color: c.accent,
                })
                .width(Length::Fixed(16.0))
                .height(Length::Fixed(13.0)),
            )
            .width(Length::Fixed(28.0))
            .align_x(Alignment::Center)
            .into()
        } else {
            container(
                text(format!("{}", idx + 1))
                    .size(12)
                    .font(if is_current { FONT_BOLD } else { Font::with_name("Space Grotesk") })
                    .color(if is_current { c.accent } else { c.text_tertiary }),
            )
            .width(Length::Fixed(28.0))
            .align_x(Alignment::Center)
            .into()
        };

        let art = self.artwork_widget(c, self.resolved_track_artwork(track), 38.0);
        let dur = if track.duration_ms > 0 {
            format_ms(track.duration_ms)
        } else {
            "—".to_string()
        };
        let album_label = if track.album.is_empty() {
            fallback_album
        } else {
            track.album.as_str()
        };
        let title_col = column![
            uni_text(&track.title)
                .size(13)
                .font(if is_current { FONT_BOLD } else { FONT_MEDIUM })
                .color(if is_current { c.accent } else { c.text_primary })
                .wrapping(Wrapping::None),
            uni_text(&track.artist)
                .size(11)
                .color(c.text_secondary)
                .wrapping(Wrapping::None),
        ]
        .spacing(1)
        .width(Length::FillPortion(5))
        .clip(true);

        let album_col = container(
            uni_text(album_label)
                .size(12)
                .color(c.text_secondary)
                .wrapping(Wrapping::None),
        )
        .width(Length::FillPortion(3))
        .clip(true);

        let play_btn = button(
            row![
                index_cell,
                art,
                title_col,
                album_col,
                text(dur).size(12).color(c.text_tertiary),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([6, 10])
        .on_press(Message::PlayTrack(Arc::clone(queue), idx))
        .style(track_row_button_style(c, is_current));

        let liked = self.is_liked(track);
        let like_btn = button(ui_icon(
            if liked {
                IconKind::HeartFilled
            } else {
                IconKind::HeartOutline
            },
            14.0,
            if liked { c.accent } else { c.text_tertiary },
        ))
        .padding([6, 7])
        .on_press(Message::QueueRowAction(RowTrackAction::Like, Arc::clone(queue), idx))
        .style(ghost_button_style(c, liked));

        let menu_btn = button(ui_icon(IconKind::MoreDots, 14.0, c.text_secondary))
            .padding([6, 7])
            .on_press(Message::OpenTrackMenu(Arc::clone(queue), idx))
            .style(ghost_button_style(c, false));

        let row_el = row![play_btn, like_btn, menu_btn]
            .spacing(2)
            .align_y(Alignment::Center);

        container(
            mouse_area(row_el)
                .on_right_press(Message::OpenTrackMenu(Arc::clone(queue), idx)),
        )
        .height(Length::Fixed(TABLE_ROW_HEIGHT))
        .width(Length::Fill)
        .clip(true)
        .into()
    }

    fn view_spotify_table<'a>(
        &'a self,
        c: UiColors,
        queue: &'a TrackQueue,
        fallback_album: &'a str,
    ) -> Element<'a, Message> {
        let header = column![
            row![
                container(text("#").size(11).font(FONT_MEDIUM).color(c.text_tertiary))
                    .width(Length::Fixed(28.0))
                    .align_x(Alignment::Center),
                Space::with_width(38.0),
                container(text("Title").size(11).font(FONT_MEDIUM).color(c.text_tertiary))
                    .width(Length::FillPortion(5)),
                container(text("Album").size(11).font(FONT_MEDIUM).color(c.text_tertiary))
                    .width(Length::FillPortion(3)),
                text("Duration").size(11).font(FONT_MEDIUM).color(c.text_tertiary),
                Space::with_width(60.0),
            ]
            .spacing(12)
            .padding([4, 10])
            .align_y(Alignment::Center),
            container(Space::with_height(1))
                .width(Length::Fill)
                .style(move |_| box_style(
                    Color { a: 0.24, ..c.outline_soft },
                    Color::TRANSPARENT,
                    0.0,
                )),
        ]
        .spacing(4);

        let len = queue.len();
        let list_body: Element<'a, Message> = if len == 0 {
            container(text("No tracks in this collection yet.").size(13).color(c.text_tertiary))
                .padding([28, 12])
                .width(Length::Fill)
                .align_x(Alignment::Center)
                .into()
        } else if len <= VIRTUAL_THRESHOLD {
            let mut rows = Column::new().spacing(TABLE_ROW_SPACING);
            for (idx, t) in queue.iter().enumerate() {
                rows = rows.push(self.view_spotify_track_row(c, t, queue, idx, fallback_album));
            }
            rows.into()
        } else {
            let view_h = if self.track_view_h > 80.0 {
                self.track_view_h
            } else {
                (self.window_size.height - 260.0).max(320.0)
            };
            let scroll_y = self.track_scroll_y.max(0.0);
            let first = ((scroll_y / TABLE_ROW_PITCH).floor() as isize - 6).max(0) as usize;
            let first = first.min(len.saturating_sub(1));
            let visible_count = (view_h / TABLE_ROW_PITCH).ceil() as usize + 14;
            let end = (first + visible_count).min(len);
            let top_pad = (first as f32) * TABLE_ROW_PITCH;
            let bottom_pad = ((len - end) as f32) * TABLE_ROW_PITCH;

            let mut visible_rows = Column::new().spacing(TABLE_ROW_SPACING);
            for idx in first..end {
                visible_rows = visible_rows.push(self.view_spotify_track_row(
                    c,
                    &queue[idx],
                    queue,
                    idx,
                    fallback_album,
                ));
            }
            let mut wrapper = Column::new().spacing(0);
            if top_pad > 0.0 {
                wrapper = wrapper.push(Space::with_height(top_pad));
            }
            wrapper = wrapper.push(visible_rows);
            if bottom_pad > 0.0 {
                wrapper = wrapper.push(Space::with_height(bottom_pad));
            }
            wrapper.into()
        };

        column![
            header,
            scrollable(list_body)
                .id(self.track_scroll_id.clone())
                .on_scroll(Message::TrackListScrolled)
                .height(Length::Fill)
                .style(scrollable_style(c)),
        ]
        .spacing(6)
        .height(Length::Fill)
        .into()
    }

    fn view_spotify_collection_hero<'a>(
        &'a self,
        c: UiColors,
        badge: &'a str,
        title: &'a str,
        meta_line: String,
        cover_url: &str,
        tracks: &[PlayableTrack],
        queue: &'a TrackQueue,
        cover_press: Option<Message>,
        extra_action: Option<Element<'a, Message>>,
    ) -> Element<'a, Message> {
        let tint = self.collection_tint(c, cover_url, tracks);
        let art_raw = self.view_collection_mosaic(c, cover_url, tracks, 168.0);
        let art: Element<'a, Message> = if let Some(msg) = cover_press {
            with_shortcut_tip(
                c,
                button(art_raw)
                    .padding(0)
                    .on_press(msg)
                    .style(ghost_button_style(c, false)),
                "Choose custom photo",
                tooltip::Position::Bottom,
            )
        } else {
            art_raw
        };

        let play_circle = button(ui_icon(IconKind::Play, 20.0, on_accent(c)))
            .width(Length::Fixed(46.0))
            .height(Length::Fixed(46.0))
            .on_press_maybe((!queue.is_empty()).then(|| Message::PlayTrack(Arc::clone(queue), 0)))
            .style(primary_circle_button_style(c));

        let shuffle_btn = button(icon_label(
            IconKind::Shuffle,
            "Shuffle",
            14.0,
            12.0,
            c.text_primary,
        ))
        .padding([8, 14])
        .on_press_maybe((!queue.is_empty()).then(|| Message::ShufflePlayQueue(Arc::clone(queue))))
        .style(pill_button_style(c, false));

        let queue_all_btn = button(icon_label(
            IconKind::QueueList,
            "Add to queue",
            14.0,
            12.0,
            c.text_primary,
        ))
        .padding([8, 14])
        .on_press_maybe((!queue.is_empty()).then(|| Message::QueueAllTracks(Arc::clone(queue))))
        .style(pill_button_style(c, false));

        let mut actions = row![play_circle, shuffle_btn, queue_all_btn]
            .spacing(10)
            .align_y(Alignment::Center);
        if let Some(extra) = extra_action {
            actions = actions.push(extra);
        }

        let hero_card = container(
            column![
                row![back_pill_btn(c, Message::BackFromDetail), horizontal_space()]
                    .align_y(Alignment::Center),
                row![
                    art,
                    column![
                        text(badge)
                            .size(11)
                            .font(FONT_BOLD)
                            .color(c.text_secondary),
                        uni_text(title)
                            .size(34)
                            .line_height(1.08)
                            .font(FONT_BOLD)
                            .color(c.text_primary),
                        uni_text(meta_line)
                            .size(13)
                            .font(FONT_MEDIUM)
                            .color(c.text_secondary),
                    ]
                    .spacing(6)
                    .width(Length::Fill),
                ]
                .spacing(20)
                .align_y(Alignment::End),
                actions,
            ]
            .spacing(14),
        )
        .padding([18, 22])
        .width(Length::Fill)
        .style(spotify_hero_style(c, tint));

        hero_card.into()
    }

    fn view_entity_card<'a>(&'a self, c: UiColors, e: &'a YouTubeMusicEntity) -> Element<'a, Message> {
        let art = self.artwork_widget(c, &e.artwork_url, 136.0);
        button(
            column![
                art,
                uni_text(&e.name).size(13).color(c.text_primary),
                uni_text(&e.subtitle).size(11).color(c.text_secondary),
            ]
            .spacing(7)
            .width(Length::Fixed(144.0)),
        )
        .padding(10)
        .on_press(Message::OpenEntity(e.clone()))
        .style(card_button_style(c))
        .into()
    }

    fn view_spotify_home_card<'a>(
        &'a self,
        c: UiColors,
        item: &'a SpotifyHomeItem,
    ) -> Element<'a, Message> {
        let art: Element<'a, Message> = if item.kind == "artist" {
            self.circular_artwork_widget(c, &item.artwork_url, 136.0)
        } else {
            self.artwork_widget(c, &item.artwork_url, 136.0)
        };
        let sub = if item.subtitle.trim().is_empty() {
            match item.kind.as_str() {
                "playlist" => "Spotify Playlist",
                "album" => "Album",
                "artist" => "Artist",
                _ => "Spotify",
            }
        } else {
            item.subtitle.as_str()
        };
        button(
            column![
                art,
                uni_text(&item.name)
                    .size(13)
                    .font(FONT_MEDIUM)
                    .color(c.text_primary)
                    .wrapping(Wrapping::None),
                uni_text(sub)
                    .size(11)
                    .color(c.text_secondary)
                    .wrapping(Wrapping::None),
            ]
            .spacing(6)
            .width(Length::Fixed(142.0))
            .clip(true),
        )
        .padding(10)
        .on_press(Message::OpenSpotifyHomeItem(item.clone()))
        .style(card_button_style(c))
        .into()
    }

    fn view_home(&self, c: UiColors) -> Element<'_, Message> {
        let mut col = Column::new().spacing(20);
        let subtitle = match self.prefs.lw_home_feed_mode {
            HomeFeedMode::Blended => {
                if self.prefs.is_spotify_connected() {
                    "Personalized Spotify mixes + your local listening history"
                } else {
                    "Your local mixes, quick picks & optional Spotify Home feed"
                }
            }
            HomeFeedMode::Spotify => "Spotify Web Home feed synced via your sp_dc cookie",
            HomeFeedMode::Local => "Local quick picks, heavy rotation & recently played",
        };
        col = col.push(
            row![
                column![
                    text("Home").size(28).font(FONT_BOLD).color(c.text_primary),
                    text(subtitle).size(12).color(c.text_secondary),
                ]
                .spacing(4),
                horizontal_space(),
                with_shortcut_tip(
                    c,
                    button(ui_icon(IconKind::Refresh, 15.0, c.text_secondary))
                        .padding([9, 11])
                        .on_press(Message::RefreshHome)
                        .style(pill_button_style(c, false)),
                    "Refresh Home",
                    tooltip::Position::Bottom,
                ),
                button(icon_label(
                    IconKind::Search,
                    "Search Music",
                    13.0,
                    12.0,
                    on_accent(c),
                ))
                .padding([9, 16])
                .on_press(Message::Navigate(NavDestination::Search))
                .style(pill_button_style(c, true)),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );

        // Togglable feed mode & section chips right at top of Home
        let mut filter_row = Row::new().spacing(8).align_y(Alignment::Center);
        for mode in HomeFeedMode::ALL {
            let active = self.prefs.lw_home_feed_mode == *mode;
            filter_row = filter_row.push(
                button(text(mode.label()).size(12))
                    .padding([6, 13])
                    .on_press(Message::SelectHomeFeedMode(*mode))
                    .style(chip_button_style(c, active)),
            );
        }
        filter_row = filter_row.push(Space::with_width(8));
        filter_row = filter_row.push(
            button(text("Quick Picks").size(12))
                .padding([6, 12])
                .on_press(Message::ToggleHomeQuickPicks)
                .style(chip_button_style(c, self.prefs.lw_home_show_quick_picks)),
        );
        filter_row = filter_row.push(
            button(text("YT Discovery").size(12))
                .padding([6, 12])
                .on_press(Message::ToggleHomeIncludeYt)
                .style(chip_button_style(c, self.prefs.lw_home_include_yt)),
        );
        col = col.push(filter_row.wrap());

        let show_spotify = self.prefs.lw_home_feed_mode != HomeFeedMode::Local;
        let show_local = self.prefs.lw_home_feed_mode != HomeFeedMode::Spotify;

        // Top Quick-Picks 2-column Spotify-style grid
        if self.prefs.lw_home_show_quick_picks {
            let mut tiles: Vec<Element<'_, Message>> = Vec::new();
            tiles.push(
                button(
                    row![
                        container(ui_icon(IconKind::HeartFilled, 18.0, on_accent(c)))
                            .width(Length::Fixed(44.0))
                            .height(Length::Fixed(44.0))
                            .align_x(Alignment::Center)
                            .align_y(Alignment::Center)
                            .style(move |_| box_style(c.accent, Color::TRANSPARENT, 7.0)),
                        column![
                            uni_text("Liked Songs")
                                .size(13)
                                .font(FONT_MEDIUM)
                                .color(c.text_primary)
                                .wrapping(Wrapping::None),
                            uni_text(format!("{} saved tracks", self.liked_tracks.len()))
                                .size(11)
                                .color(c.text_secondary)
                                .wrapping(Wrapping::None),
                        ]
                        .spacing(2)
                        .width(Length::Fill)
                        .clip(true),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .padding([6, 10])
                .on_press(Message::Navigate(NavDestination::LikedSongs))
                .style(card_button_style(c))
                .into(),
            );

            for pl in self.playlists.iter().take(3) {
                let thumb = {
                    let custom = self.resolved_playlist_cover(pl);
                    if !custom.is_empty() {
                        custom
                    } else {
                        pl.tracks
                            .iter()
                            .map(|t| self.resolved_track_artwork(t))
                            .find(|u| !u.is_empty())
                            .unwrap_or("")
                    }
                };
                tiles.push(
                    button(
                        row![
                            self.artwork_widget(c, thumb, 44.0),
                            column![
                                uni_text(&pl.title)
                                    .size(13)
                                    .font(FONT_MEDIUM)
                                    .color(c.text_primary)
                                    .wrapping(Wrapping::None),
                                uni_text(format!("Playlist · {} tracks", pl.tracks.len()))
                                    .size(11)
                                    .color(c.text_secondary)
                                    .wrapping(Wrapping::None),
                            ]
                            .spacing(2)
                            .width(Length::Fill)
                            .clip(true),
                        ]
                        .spacing(10)
                        .align_y(Alignment::Center),
                    )
                    .width(Length::Fill)
                    .padding([6, 10])
                    .on_press(Message::OpenSavedPlaylist(pl.id))
                    .style(card_button_style(c))
                    .into(),
                );
            }

            let remaining = 6usize.saturating_sub(tiles.len());
            for (idx, t) in self.home_local_recent.iter().take(remaining).enumerate() {
                tiles.push(
                    button(
                        row![
                            self.artwork_widget(c, self.resolved_track_artwork(t), 44.0),
                            column![
                                uni_text(&t.title)
                                    .size(13)
                                    .font(FONT_MEDIUM)
                                    .color(c.text_primary)
                                    .wrapping(Wrapping::None),
                                uni_text(&t.artist)
                                    .size(11)
                                    .color(c.text_secondary)
                                    .wrapping(Wrapping::None),
                            ]
                            .spacing(2)
                            .width(Length::Fill)
                            .clip(true),
                        ]
                        .spacing(10)
                        .align_y(Alignment::Center),
                    )
                    .width(Length::Fill)
                    .padding([6, 10])
                    .on_press(Message::PlayTrack(Arc::clone(&self.home_local_recent), idx))
                    .style(card_button_style(c))
                    .into(),
                );
            }

            let mut grid = Column::new().spacing(8);
            let mut iter = tiles.into_iter();
            while let Some(left) = iter.next() {
                let right = iter
                    .next()
                    .unwrap_or_else(|| Space::with_width(Length::Fill).into());
                grid = grid.push(
                    row![
                        container(left).width(Length::FillPortion(1)),
                        container(right).width(Length::FillPortion(1)),
                    ]
                    .spacing(10),
                );
            }
            col = col.push(grid);
        }

        // Spotify Home section (authenticated via sp_dc cookie)
        if show_spotify {
            if !self.prefs.is_spotify_connected() {
                col = col.push(
                    container(
                        row![
                            column![
                                text("Unlock Your Spotify Home Feed")
                                    .size(14)
                                    .font(FONT_BOLD)
                                    .color(c.text_primary),
                                text("Connect your sp_dc cookie in Settings to pull Discover Weekly, Daily Mixes, Release Radar, and Jump Back In.")
                                    .size(12)
                                    .color(c.text_secondary),
                            ]
                            .spacing(3)
                            .width(Length::Fill),
                            button(text("Open Integrations").size(12))
                                .padding([8, 14])
                                .on_press(Message::OpenSpotifyIntegrations)
                                .style(pill_button_style(c, true)),
                        ]
                        .spacing(12)
                        .align_y(Alignment::Center),
                    )
                    .padding(14)
                    .width(Length::Fill)
                    .style(panel_style(c, c.surface_raised, 12.0)),
                );
            } else if self.spotify_home_loading {
                col = col.push(
                    text("Loading personalized Spotify Home mixes...")
                        .size(13)
                        .color(c.text_secondary),
                );
            } else if let Some(err) = &self.spotify_home_error {
                col = col.push(
                    container(
                        row![
                            column![
                                text("Could not load Spotify Home feed")
                                    .size(14)
                                    .color(c.warn),
                                text(err).size(12).color(c.text_secondary),
                            ]
                            .spacing(3)
                            .width(Length::Fill),
                            button(text("Retry").size(12))
                                .padding([7, 13])
                                .on_press(Message::RefreshHome)
                                .style(pill_button_style(c, false)),
                            button(text("Settings").size(12))
                                .padding([7, 13])
                                .on_press(Message::OpenSpotifyIntegrations)
                                .style(pill_button_style(c, false)),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                    )
                    .padding(14)
                    .width(Length::Fill)
                    .style(panel_style(c, c.surface, 12.0)),
                );
            } else {
                for sec in &self.spotify_home_sections {
                    let mut shelf_col = Column::new().spacing(10);
                    shelf_col = shelf_col.push(
                        uni_text(&sec.title)
                            .size(19)
                            .font(FONT_BOLD)
                            .color(c.text_primary),
                    );
                    let mut cards = Row::new().spacing(12);
                    for item in sec.items.iter().take(12) {
                        cards = cards.push(self.view_spotify_home_card(c, item));
                    }
                    shelf_col = shelf_col.push(
                        scrollable(cards)
                            .direction(scrollable::Direction::Horizontal(Default::default()))
                            .style(scrollable_style(c)),
                    );
                    col = col.push(shelf_col);
                }
            }
        }

        // Local history & heavy rotation shelves
        if show_local {
            if !self.home_local_recent.is_empty() {
                let mut cards = Row::new().spacing(12);
                for (idx, t) in self.home_local_recent.iter().take(12).enumerate() {
                    let art = self.artwork_widget(c, self.resolved_track_artwork(t), 136.0);
                    cards = cards.push(
                        mouse_area(
                            button(
                                column![
                                    art,
                                    uni_text(&t.title)
                                        .size(13)
                                        .font(FONT_MEDIUM)
                                        .color(c.text_primary)
                                        .wrapping(Wrapping::None),
                                    uni_text(&t.artist)
                                        .size(11)
                                        .color(c.text_secondary)
                                        .wrapping(Wrapping::None),
                                ]
                                .spacing(6)
                                .width(Length::Fixed(142.0))
                                .clip(true),
                            )
                            .padding(10)
                            .on_press(Message::PlayTrack(Arc::clone(&self.home_local_recent), idx))
                            .style(card_button_style(c)),
                        )
                        .on_right_press(Message::OpenTrackMenu(
                            Arc::clone(&self.home_local_recent),
                            idx,
                        )),
                    );
                }
                col = col.push(
                    column![
                        text("Jump back in")
                            .size(19)
                            .font(FONT_BOLD)
                            .color(c.text_primary),
                        scrollable(cards)
                            .direction(scrollable::Direction::Horizontal(Default::default()))
                            .style(scrollable_style(c)),
                    ]
                    .spacing(10),
                );
            }

            if !self.home_local_favorites.is_empty() {
                let mut fav_col = Column::new().spacing(8);
                fav_col = fav_col.push(
                    text("Your heavy rotation")
                        .size(19)
                        .font(FONT_BOLD)
                        .color(c.text_primary),
                );
                for (idx, t) in self.home_local_favorites.iter().take(6).enumerate() {
                    fav_col = fav_col.push(self.view_track_row(
                        c,
                        t,
                        &self.home_local_favorites,
                        idx,
                    ));
                }
                col = col.push(fav_col);
            }
        }

        // Optional YouTube Music discovery shelves
        if self.prefs.lw_home_include_yt
            || (!self.prefs.is_spotify_connected()
                && self.home_local_recent.is_empty()
                && !self.home_shelves.is_empty())
        {
            if self.home_loading {
                col = col.push(
                    text("Loading YouTube Music discovery shelves...")
                        .size(13)
                        .color(c.text_secondary),
                );
            } else if let Some(err) = &self.home_error {
                col = col.push(
                    container(
                        column![
                            text("Could not reach YouTube Music Home feed")
                                .size(14)
                                .color(c.warn),
                            text(err).size(12).color(c.text_secondary),
                        ]
                        .spacing(6),
                    )
                    .padding(14)
                    .style(panel_style(c, c.surface, 12.0)),
                );
            }

            for (s_idx, shelf) in self.home_shelves.iter().enumerate() {
                let mut shelf_col = Column::new().spacing(12);
                shelf_col = shelf_col.push(uni_text(&shelf.title).size(19).color(c.text_primary));
                if let Some((tracks_q, cards_q)) = self.home_shelf_queues.get(s_idx) {
                    if !tracks_q.is_empty() {
                        for (idx, t) in tracks_q.iter().take(6).enumerate() {
                            shelf_col = shelf_col.push(self.view_track_row(c, t, tracks_q, idx));
                        }
                    }
                    if !cards_q.is_empty() {
                        let mut cards = Row::new().spacing(12);
                        for (idx, t) in cards_q.iter().take(8).enumerate() {
                            let art = self.artwork_widget(c, self.resolved_track_artwork(t), 136.0);
                            cards = cards.push(
                                mouse_area(
                                    button(
                                        column![
                                            art,
                                            uni_text(&t.title).size(13).color(c.text_primary),
                                            uni_text(&t.artist).size(11).color(c.text_secondary),
                                        ]
                                        .spacing(7)
                                        .width(Length::Fixed(144.0)),
                                    )
                                    .padding(10)
                                    .on_press(Message::PlayTrack(Arc::clone(cards_q), idx))
                                    .style(card_button_style(c)),
                                )
                                .on_right_press(Message::OpenTrackMenu(Arc::clone(cards_q), idx)),
                            );
                        }
                        shelf_col = shelf_col.push(
                            scrollable(cards)
                                .direction(scrollable::Direction::Horizontal(Default::default()))
                                .style(scrollable_style(c)),
                        );
                    }
                }
                if !shelf.entities.is_empty() {
                    let mut cards = Row::new().spacing(12);
                    for ent in shelf.entities.iter().take(10) {
                        cards = cards.push(self.view_entity_card(c, ent));
                    }
                    shelf_col = shelf_col.push(
                        scrollable(cards)
                            .direction(scrollable::Direction::Horizontal(Default::default()))
                            .style(scrollable_style(c)),
                    );
                }
                col = col.push(shelf_col);
            }
        }

        scrollable(col)
            .id(self.track_scroll_id.clone())
            .on_scroll(Message::TrackListScrolled)
            .style(scrollable_style(c))
            .into()
    }

    fn view_search(&self, c: UiColors) -> Element<'_, Message> {
        let mut search_bar = row![
            text_input("Search songs, albums, artists, playlists...", &self.search_query)
                .on_input(Message::SearchInputChanged)
                .on_submit(Message::SubmitSearch)
                .padding(10)
                .style(input_style(c))
                .width(Length::Fill),
            button(text("Search").size(13))
                .padding([10, 18])
                .on_press(Message::SubmitSearch)
                .style(pill_button_style(c, true)),
        ]
        .spacing(10);

        if !self.search_query.is_empty() || !self.search_results.songs.is_empty() {
            search_bar = search_bar.push(
                button(text("Clear").size(13))
                    .padding([10, 14])
                    .on_press(Message::ClearSearchQuery)
                    .style(pill_button_style(c, false)),
            );
        }

        let filters = [
            (SearchFilter::All, "All"),
            (SearchFilter::Songs, "Songs"),
            (SearchFilter::Albums, "Albums"),
            (SearchFilter::Artists, "Artists"),
            (SearchFilter::Playlists, "Playlists"),
        ];
        let mut filter_row = Row::new().spacing(8);
        for (f, label) in filters {
            filter_row = filter_row.push(
                button(text(label).size(12))
                    .padding([6, 12])
                    .on_press(Message::SearchFilterChanged(f))
                    .style(pill_button_style(c, self.search_filter == f)),
            );
        }

        let mut col = Column::new().spacing(14);
        col = col.push(text("Search").size(26).color(c.text_primary));
        col = col.push(search_bar);
        col = col.push(filter_row);

        if !self.search_history.is_empty() && self.search_results.songs.is_empty() {
            let mut hist_row = Row::new().spacing(8);
            for h in self.search_history.iter().take(6) {
                let h_clone = h.clone();
                hist_row = hist_row.push(
                    button(text(h).size(12))
                        .padding([5, 10])
                        .on_press(Message::SearchInputChanged(h_clone))
                        .style(pill_button_style(c, false)),
                );
            }
            col = col.push(
                row![
                    text("Recent searches").size(12).color(c.text_tertiary),
                    horizontal_space(),
                    button(text("Clear History").size(11))
                        .padding([3, 8])
                        .on_press(Message::ClearSearchHistory)
                        .style(pill_button_style(c, false)),
                ]
                .align_y(Alignment::Center),
            );
            col = col.push(hist_row);
        }

        if self.search_loading {
            col = col.push(text("Searching Spotify & YouTube Music...").size(14).color(c.text_secondary));
        }
        if let Some(err) = &self.search_error {
            col = col.push(text(format!("Search error: {err}")).size(13).color(c.danger));
        }

        if !self.search_results.songs.is_empty() {
            col = col.push(text("Songs").size(18).color(c.text_primary));
            col = col.push(self.render_track_list(c, &self.search_queue));
        }
        if !self.search_results.entities.is_empty() {
            col = col.push(text("Albums, Artists & Playlists").size(18).color(c.text_primary));
            let mut cards = Row::new().spacing(10);
            for ent in &self.search_results.entities {
                cards = cards.push(self.view_entity_card(c, ent));
            }
            col = col.push(
                scrollable(cards)
                    .direction(scrollable::Direction::Horizontal(Default::default()))
                    .style(scrollable_style(c)),
            );
        }

        scrollable(col)
            .id(self.track_scroll_id.clone())
            .on_scroll(Message::TrackListScrolled)
            .style(scrollable_style(c))
            .into()
    }

    fn view_album_detail<'a>(
        &'a self,
        c: UiColors,
        album: &'a lastwave_innertube::YouTubeAlbumResult,
    ) -> Element<'a, Message> {
        let total_dur = format_collection_duration(&self.detail_queue);
        let meta = if total_dur.is_empty() {
            format!("{} · {} songs", album.artist, self.detail_queue.len())
        } else {
            format!(
                "{} · {} songs, {}",
                album.artist,
                self.detail_queue.len(),
                total_dur
            )
        };
        let hero = self.view_spotify_collection_hero(
            c,
            "ALBUM",
            &album.title,
            meta,
            &album.artwork_url,
            &self.detail_queue,
            &self.detail_queue,
            None,
            None,
        );
        column![
            hero,
            self.view_spotify_table(c, &self.detail_queue, &album.title),
        ]
        .spacing(12)
        .height(Length::Fill)
        .into()
    }

    fn circular_artwork_widget(&self, c: UiColors, url: &str, size: f32) -> Element<'_, Message> {
        let radius = size * 0.5;
        if let Some(handle) = self.resolved_artwork_handle(url, size) {
            container(
                iced_image(handle.clone())
                    .content_fit(iced::ContentFit::Cover)
                    .width(Length::Fixed(size))
                    .height(Length::Fixed(size)),
            )
            .clip(true)
            .style(art_frame_style(c, radius))
            .into()
        } else {
            container(ui_icon(
                IconKind::MusicNote,
                (size * 0.36).max(16.0),
                c.text_tertiary,
            ))
            .width(Length::Fixed(size))
            .height(Length::Fixed(size))
            .align_x(Alignment::Center)
            .align_y(Alignment::Center)
            .style(art_frame_style(c, radius))
            .into()
        }
    }

    fn view_artist_circle_card<'a>(
        &'a self,
        c: UiColors,
        e: &'a YouTubeMusicEntity,
    ) -> Element<'a, Message> {
        let art = self.circular_artwork_widget(c, &e.artwork_url, 132.0);
        button(
            column![
                art,
                uni_text(&e.name)
                    .size(13)
                    .color(c.text_primary)
                    .wrapping(Wrapping::None),
                uni_text(if e.subtitle.is_empty() {
                    "Artist"
                } else {
                    e.subtitle.as_str()
                })
                .size(11)
                .color(c.text_secondary)
                .wrapping(Wrapping::None),
            ]
            .spacing(8)
            .align_x(Alignment::Center)
            .width(Length::Fixed(140.0))
            .clip(true),
        )
        .padding(10)
        .on_press(Message::OpenEntity(e.clone()))
        .style(card_button_style(c))
        .into()
    }

    fn view_artist_popular_row<'a>(
        &'a self,
        c: UiColors,
        track: &'a PlayableTrack,
        play_count: &'a str,
        queue: &TrackQueue,
        idx: usize,
        compact: bool,
    ) -> Element<'a, Message> {
        let is_current = self
            .snap
            .current
            .as_ref()
            .map(|cur| cur.queue_key() == track.queue_key())
            .unwrap_or(false);

        let rank_widget: Element<'a, Message> = if is_current {
            container(ui_icon(IconKind::MusicNote, 13.0, c.accent))
                .width(Length::Fixed(24.0))
                .align_x(Alignment::Center)
                .into()
        } else {
            container(text(format!("{}", idx + 1)).size(13).color(c.text_secondary))
                .width(Length::Fixed(24.0))
                .align_x(Alignment::Center)
                .into()
        };

        let art = self.artwork_widget(c, &track.artwork_url, 40.0);
        let dur = if track.duration_ms > 0 {
            format_ms(track.duration_ms)
        } else {
            String::new()
        };
        let title_color = if is_current { c.accent } else { c.text_primary };
        let sub_text = if !track.album.is_empty() {
            track.album.clone()
        } else {
            track.artist.clone()
        };

        let mut btn_row = row![
            rank_widget,
            art,
            column![
                uni_text(&track.title)
                    .size(14)
                    .color(title_color)
                    .wrapping(Wrapping::None),
                uni_text(sub_text)
                    .size(11)
                    .color(c.text_secondary)
                    .wrapping(Wrapping::None),
            ]
            .spacing(2)
            .width(Length::Fill)
            .clip(true),
        ]
        .spacing(12)
        .align_y(Alignment::Center);

        if !compact && !play_count.is_empty() {
            btn_row = btn_row.push(
                container(
                    uni_text(play_count)
                        .size(12)
                        .color(c.text_secondary)
                        .wrapping(Wrapping::None),
                )
                .width(Length::Fixed(92.0))
                .align_x(Alignment::End),
            );
        }

        if !dur.is_empty() {
            btn_row = btn_row.push(
                container(text(dur).size(12).color(c.text_tertiary))
                    .width(Length::Fixed(42.0))
                    .align_x(Alignment::End),
            );
        }

        let play_btn = button(btn_row)
            .width(Length::Fill)
            .padding([7, 10])
            .on_press(Message::PlayTrack(Arc::clone(queue), idx))
            .style(track_row_button_style(c, is_current));

        let liked = self.is_liked(track);
        let like_btn = button(ui_icon(
            if liked {
                IconKind::HeartFilled
            } else {
                IconKind::HeartOutline
            },
            14.0,
            if liked { c.accent } else { c.text_tertiary },
        ))
        .padding([6, 7])
        .on_press(Message::QueueRowAction(RowTrackAction::Like, Arc::clone(queue), idx))
        .style(ghost_button_style(c, liked));

        let menu_btn = button(ui_icon(IconKind::MoreDots, 15.0, c.text_secondary))
            .padding([6, 7])
            .on_press(Message::OpenTrackMenu(Arc::clone(queue), idx))
            .style(ghost_button_style(c, false));

        container(
            mouse_area(
                row![play_btn, like_btn, menu_btn]
                    .spacing(2)
                    .align_y(Alignment::Center),
            )
            .on_right_press(Message::OpenTrackMenu(Arc::clone(queue), idx)),
        )
        .height(Length::Fixed(54.0))
        .width(Length::Fill)
        .clip(true)
        .into()
    }

    fn view_artist_release_card<'a>(
        &'a self,
        c: UiColors,
        e: &'a YouTubeMusicEntity,
    ) -> Element<'a, Message> {
        let art = self.artwork_widget(c, &e.artwork_url, 144.0);
        let sub = if e.subtitle.is_empty() {
            "Release"
        } else {
            e.subtitle.as_str()
        };
        button(
            column![
                art,
                uni_text(&e.name)
                    .size(13)
                    .color(c.text_primary)
                    .wrapping(Wrapping::None),
                uni_text(sub)
                    .size(11)
                    .color(c.text_secondary)
                    .wrapping(Wrapping::None),
            ]
            .spacing(7)
            .width(Length::Fixed(144.0))
            .clip(true),
        )
        .padding(10)
        .on_press(Message::OpenEntity(e.clone()))
        .style(card_button_style(c))
        .into()
    }

    fn view_artist_entity_shelf<'a>(
        &'a self,
        c: UiColors,
        heading: String,
        items: &'a [YouTubeMusicEntity],
        circular: bool,
    ) -> Element<'a, Message> {
        let mut cards = Row::new().spacing(12);
        for ent in items {
            if circular {
                cards = cards.push(self.view_artist_circle_card(c, ent));
            } else {
                cards = cards.push(self.view_artist_release_card(c, ent));
            }
        }
        column![
            uni_text(heading).size(19).color(c.text_primary),
            scrollable(cards)
                .direction(scrollable::Direction::Horizontal(Default::default()))
                .style(scrollable_style(c)),
        ]
        .spacing(12)
        .into()
    }

    fn view_artist_detail<'a>(
        &'a self,
        c: UiColors,
        artist: &'a lastwave_innertube::YtArtistPage,
    ) -> Element<'a, Message> {
        let rail_w = if self.rail_expanded {
            self.prefs.lw_rail_width + 5.0
        } else {
            0.0
        };
        let panel_w = if self.right_panel != RightPanelKind::None {
            self.prefs.lw_right_panel_width + 5.0
        } else {
            0.0
        };
        let avail_w = (self.window_size.width - rail_w - panel_w - 48.0).max(460.0);

        // -- Hero Banner ---------------------------------------------------------
        let hero_h = 236.0;
        let banner_handle = self
            .artist_banner
            .as_ref()
            .filter(|(u, _)| u == &artist.banner_url)
            .map(|(_, h)| h)
            .or_else(|| self.artwork_cache.get(&artist.artwork_url));

        let hero_bg: Element<'a, Message> = if let Some(handle) = banner_handle {
            iced_image(handle.clone())
                .content_fit(iced::ContentFit::Cover)
                .width(Length::Fill)
                .height(Length::Fixed(hero_h))
                .into()
        } else {
            container(Space::new(Length::Fill, Length::Fixed(hero_h)))
                .style(ambient_stage_style(c))
                .into()
        };

        let scrim = container(Space::new(Length::Fill, Length::Fixed(hero_h)))
            .style(move |_| {
                let grad = iced::gradient::Linear::new(iced::Radians(std::f32::consts::FRAC_PI_2))
                    .add_stop(0.0, Color::from_rgba(0.03, 0.03, 0.05, 0.24))
                    .add_stop(0.45, Color::from_rgba(0.04, 0.04, 0.07, 0.48))
                    .add_stop(1.0, Color::from_rgba(0.05, 0.05, 0.08, 0.90));
                container::Style {
                    background: Some(Background::from(grad)),
                    ..Default::default()
                }
            });

        let audience_text = if !artist.monthly_listeners.is_empty()
            && !artist.subscribers.is_empty()
        {
            format!("{} · {} subscribers", artist.monthly_listeners, artist.subscribers)
        } else if !artist.monthly_listeners.is_empty() {
            artist.monthly_listeners.clone()
        } else if !artist.subscribers.is_empty() {
            format!("{} subscribers", artist.subscribers)
        } else {
            "Artist".to_string()
        };

        let catalog_summary = format!(
            "{} popular tracks · {} albums · {} singles",
            artist.songs.len(),
            artist.albums.len(),
            artist.singles.len()
        );

        let verified_badge = row![
            container(ui_icon(IconKind::CheckOn, 13.0, Color::WHITE))
                .padding([3, 5])
                .style(move |_| container::Style {
                    background: Some(Background::Color(Color::from_rgb(0.24, 0.57, 0.96))),
                    border: Border {
                        radius: 999.0.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }),
            text("Verified Artist")
                .size(12)
                .color(Color::from_rgba(1.0, 1.0, 1.0, 0.92)),
        ]
        .spacing(7)
        .align_y(Alignment::Center);

        let hero_overlay = container(
            column![
                row![back_pill_btn(c, Message::BackFromDetail)],
                vertical_space(),
                verified_badge,
                uni_text(&artist.name).size(38).color(Color::WHITE),
                row![
                    uni_text(audience_text)
                        .size(13)
                        .color(Color::from_rgba(1.0, 1.0, 1.0, 0.92)),
                    text("·").size(13).color(Color::from_rgba(1.0, 1.0, 1.0, 0.55)),
                    text(catalog_summary)
                        .size(12)
                        .color(Color::from_rgba(1.0, 1.0, 1.0, 0.72)),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            ]
            .spacing(6),
        )
        .width(Length::Fill)
        .height(Length::Fixed(hero_h))
        .padding([16, 22]);

        let hero_card = container(stack![hero_bg, scrim, hero_overlay])
            .width(Length::Fill)
            .height(Length::Fixed(hero_h))
            .clip(true)
            .style(panel_style(c, c.surface_raised, 16.0));

        // -- Action Bar ----------------------------------------------------------
        let is_followed = self.followed_artists.contains_key(&artist.browse_id);
        let play_circle = button(
            container(ui_icon(IconKind::Play, 20.0, on_accent(c)))
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Alignment::Center)
                .align_y(Alignment::Center),
        )
        .width(Length::Fixed(46.0))
        .height(Length::Fixed(46.0))
        .padding(0)
        .on_press(Message::PlayArtistAll(false))
        .style(primary_circle_button_style(c));

        let shuffle_btn = button(icon_label(
            IconKind::Shuffle,
            "Shuffle",
            14.0,
            13.0,
            c.text_primary,
        ))
        .padding([9, 16])
        .on_press(Message::PlayArtistAll(true))
        .style(pill_button_style(c, false));

        let radio_btn = button(icon_label(
            IconKind::Sparkles,
            "Artist Radio",
            14.0,
            13.0,
            c.text_primary,
        ))
        .padding([9, 16])
        .on_press(Message::StartArtistRadio)
        .style(pill_button_style(c, false));

        let follow_btn = button(text(if is_followed { "Following" } else { "Follow" }).size(13))
            .padding([9, 18])
            .on_press(Message::ToggleFollowArtist)
            .style(pill_button_style(c, is_followed));

        let action_bar = row![play_circle, shuffle_btn, radio_btn, follow_btn]
            .spacing(12)
            .align_y(Alignment::Center);

        // -- Popular + You Liked -------------------------------------------------
        let compact_rows = avail_w < 920.0;
        let show_limit = self.artist_popular_limit.min(artist.songs.len());
        let mut popular_list = Column::new().spacing(2);
        for (idx, t) in artist.songs.iter().take(show_limit).enumerate() {
            let play_str = artist
                .song_play_counts
                .get(idx)
                .map(String::as_str)
                .unwrap_or("");
            popular_list = popular_list.push(self.view_artist_popular_row(
                c,
                t,
                play_str,
                &self.detail_queue,
                idx,
                compact_rows,
            ));
        }

        let mut popular_col = Column::new().spacing(10).push(
            row![
                text("Popular").size(20).color(c.text_primary),
                horizontal_space(),
                text(format!("{} songs", artist.songs.len()))
                    .size(12)
                    .color(c.text_tertiary),
            ]
            .align_y(Alignment::Center),
        );
        if artist.songs.is_empty() {
            popular_col = popular_col.push(
                text("No top tracks returned for this artist.")
                    .size(13)
                    .color(c.text_secondary),
            );
        } else {
            popular_col = popular_col.push(popular_list);
            if artist.songs.len() > 5 {
                let toggle_label = if show_limit <= 5 {
                    "See more".to_string()
                } else if show_limit <= 15 && artist.songs.len() > 15 {
                    format!("Show more ({} total)", artist.songs.len())
                } else {
                    "Show less".to_string()
                };
                popular_col = popular_col.push(
                    button(text(toggle_label).size(12).color(c.text_secondary))
                        .padding([6, 10])
                        .on_press(Message::CycleArtistPopularLimit)
                        .style(ghost_button_style(c, false)),
                );
            }
        }

        let liked_matches = self.artist_liked_tracks(&artist.name);
        let liked_count = liked_matches.len();
        let liked_label = if liked_count == 1 {
            "1 liked song".to_string()
        } else {
            format!("{liked_count} liked songs")
        };

        let liked_avatar = stack![
            self.circular_artwork_widget(c, &artist.artwork_url, 60.0),
            container(
                container(ui_icon(IconKind::HeartFilled, 11.0, on_accent(c)))
                    .padding(5)
                    .style(move |_| container::Style {
                        background: Some(Background::Color(c.accent)),
                        border: Border {
                            color: c.surface_raised,
                            width: 2.0,
                            radius: 999.0.into(),
                        },
                        ..Default::default()
                    }),
            )
            .width(Length::Fixed(64.0))
            .height(Length::Fixed(64.0))
            .align_x(Alignment::End)
            .align_y(Alignment::End),
        ];

        let mut liked_card_col = Column::new().spacing(12).push(
            row![
                liked_avatar,
                column![
                    text(liked_label).size(15).color(c.text_primary),
                    uni_text(format!("By {}", artist.name))
                        .size(12)
                        .color(c.text_secondary),
                ]
                .spacing(4),
            ]
            .spacing(14)
            .align_y(Alignment::Center),
        );

        if liked_count > 0 {
            let mut preview = Column::new().spacing(4);
            for t in liked_matches.iter().take(3) {
                preview = preview.push(
                    uni_text(format!("• {}", t.title))
                        .size(12)
                        .color(c.text_secondary)
                        .wrapping(Wrapping::None),
                );
            }
            liked_card_col = liked_card_col.push(preview);
            liked_card_col = liked_card_col.push(
                button(icon_label(
                    IconKind::Play,
                    "Play Liked",
                    12.0,
                    12.0,
                    on_accent(c),
                ))
                .padding([7, 14])
                .on_press(Message::PlayArtistLiked)
                .style(pill_button_style(c, true)),
            );
        } else {
            liked_card_col = liked_card_col.push(
                text("Like songs by this artist to see them collected here.")
                    .size(12)
                    .color(c.text_tertiary),
            );
        }

        let liked_card_container = container(liked_card_col)
            .padding(16)
            .width(Length::Fill)
            .style(panel_style(c, c.surface_raised, 12.0));

        let liked_section = column![
            text("You Liked").size(20).color(c.text_primary),
            if liked_count > 0 {
                Element::from(
                    button(liked_card_container)
                        .padding(0)
                        .width(Length::Fill)
                        .on_press(Message::PlayArtistLiked)
                        .style(card_button_style(c)),
                )
            } else {
                liked_card_container.into()
            },
        ]
        .spacing(12);

        let top_split: Element<'a, Message> = if avail_w >= 760.0 {
            row![
                container(popular_col).width(Length::FillPortion(13)),
                container(liked_section).width(Length::Fixed(292.0)),
            ]
            .spacing(24)
            .align_y(Alignment::Start)
            .into()
        } else {
            column![popular_col, liked_section].spacing(18).into()
        };

        // -- Discography (Albums + Singles & EPs) --------------------------------
        let discography_items = self.artist_discography_items(artist);
        let pop_count = {
            let mut seen = std::collections::HashSet::new();
            artist
                .albums
                .iter()
                .chain(artist.singles.iter())
                .filter(|e| {
                    seen.insert(if !e.browse_id.is_empty() {
                        e.browse_id.as_str()
                    } else {
                        e.name.as_str()
                    })
                })
                .count()
        };
        let disc_tabs = [
            (
                ArtistDiscographyTab::PopularReleases,
                format!("Popular releases ({pop_count})"),
            ),
            (
                ArtistDiscographyTab::Albums,
                format!("Albums ({})", artist.albums.len()),
            ),
            (
                ArtistDiscographyTab::SinglesAndEps,
                format!("Singles and EPs ({})", artist.singles.len()),
            ),
        ];

        let mut filter_pills = Row::new().spacing(8);
        for (tab_kind, label) in disc_tabs {
            let active = self.artist_discography_tab == tab_kind;
            filter_pills = filter_pills.push(
                button(text(label).size(12))
                    .padding([6, 14])
                    .on_press(Message::SetArtistDiscographyTab(tab_kind))
                    .style(chip_button_style(c, active)),
            );
        }

        let mut discography_col = Column::new().spacing(12).push(
            row![
                text("Discography").size(20).color(c.text_primary),
                horizontal_space(),
                button(
                    text(if self.artist_discography_expanded {
                        "Show less"
                    } else {
                        "Show all"
                    })
                    .size(12)
                    .color(c.text_secondary),
                )
                .padding([5, 10])
                .on_press(Message::ToggleArtistDiscographyExpanded)
                .style(ghost_button_style(c, false)),
            ]
            .align_y(Alignment::Center),
        );
        discography_col = discography_col.push(filter_pills);

        if discography_items.is_empty() {
            discography_col = discography_col.push(
                text("No releases available in this category.")
                    .size(13)
                    .color(c.text_secondary),
            );
        } else if self.artist_discography_expanded {
            let cols_per_row = (avail_w / 176.0).floor().clamp(2.0, 8.0) as usize;
            let mut grid = Column::new().spacing(12);
            for chunk in discography_items.chunks(cols_per_row) {
                let mut r = Row::new().spacing(12);
                for ent in chunk {
                    r = r.push(self.view_artist_release_card(c, ent));
                }
                grid = grid.push(r);
            }
            discography_col = discography_col.push(grid);
        } else {
            let mut cards = Row::new().spacing(12);
            for ent in discography_items {
                cards = cards.push(self.view_artist_release_card(c, ent));
            }
            discography_col = discography_col.push(
                scrollable(cards)
                    .direction(scrollable::Direction::Horizontal(Default::default()))
                    .style(scrollable_style(c)),
            );
        }

        // -- Build Full Scrollable Artist Page -----------------------------------
        let mut page_col = Column::new()
            .spacing(26)
            .push(hero_card)
            .push(action_bar)
            .push(top_split)
            .push(discography_col);

        if !artist.featured_on.is_empty() {
            page_col = page_col.push(self.view_artist_entity_shelf(
                c,
                format!("Featuring {}", artist.name),
                &artist.featured_on,
                false,
            ));
        }

        if !self.artist_video_queue.is_empty() {
            let mut v_cards = Row::new().spacing(12);
            for (idx, v) in self.artist_video_queue.iter().enumerate() {
                let art = self.artwork_widget(c, &v.artwork_url, 144.0);
                v_cards = v_cards.push(
                    mouse_area(
                        button(
                            column![
                                art,
                                uni_text(&v.title)
                                    .size(13)
                                    .color(c.text_primary)
                                    .wrapping(Wrapping::None),
                                uni_text(&v.artist)
                                    .size(11)
                                    .color(c.text_secondary)
                                    .wrapping(Wrapping::None),
                            ]
                            .spacing(7)
                            .width(Length::Fixed(144.0))
                            .clip(true),
                        )
                        .padding(10)
                        .on_press(Message::PlayTrack(Arc::clone(&self.artist_video_queue), idx))
                        .style(card_button_style(c)),
                    )
                    .on_right_press(Message::OpenTrackMenu(
                        Arc::clone(&self.artist_video_queue),
                        idx,
                    )),
                );
            }
            page_col = page_col.push(
                column![
                    text("Music Videos").size(19).color(c.text_primary),
                    scrollable(v_cards)
                        .direction(scrollable::Direction::Horizontal(Default::default()))
                        .style(scrollable_style(c)),
                ]
                .spacing(12),
            );
        }

        if !artist.artist_playlists.is_empty() {
            page_col = page_col.push(self.view_artist_entity_shelf(
                c,
                "Artist Playlists".to_string(),
                &artist.artist_playlists,
                false,
            ));
        }

        if !artist.related_artists.is_empty() {
            page_col = page_col.push(self.view_artist_entity_shelf(
                c,
                "Fans also like".to_string(),
                &artist.related_artists,
                true,
            ));
        }

        for shelf in &artist.shelves {
            if !shelf.entities.is_empty() {
                page_col = page_col.push(self.view_artist_entity_shelf(
                    c,
                    shelf.title.clone(),
                    &shelf.entities,
                    false,
                ));
            }
        }

        if !artist.description.is_empty()
            || !artist.monthly_listeners.is_empty()
            || !artist.subscribers.is_empty()
        {
            let about_stats = if !artist.monthly_listeners.is_empty() {
                artist.monthly_listeners.clone()
            } else {
                format!("{} subscribers", artist.subscribers)
            };
            let about_card = container(
                row![
                    self.circular_artwork_widget(c, &artist.artwork_url, 96.0),
                    column![
                        uni_text(about_stats).size(16).color(c.text_primary),
                        if !artist.description.is_empty() {
                            Element::from(
                                uni_text(&artist.description)
                                    .size(13)
                                    .color(c.text_secondary),
                            )
                        } else {
                            Space::new(0, 0).into()
                        },
                    ]
                    .spacing(8)
                    .width(Length::Fill),
                ]
                .spacing(20)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding(20)
            .style(panel_style(c, c.surface_raised, 14.0));

            page_col = page_col.push(
                column![text("About").size(20).color(c.text_primary), about_card].spacing(12),
            );
        }

        scrollable(page_col.padding(Padding {
            top: 0.0,
            right: 8.0,
            bottom: 24.0,
            left: 0.0,
        }))
        .id(self.track_scroll_id.clone())
        .on_scroll(Message::TrackListScrolled)
        .height(Length::Fill)
        .style(scrollable_style(c))
        .into()
    }

    fn view_playlist_detail<'a>(
        &'a self,
        c: UiColors,
        pl: &'a lastwave_innertube::YouTubePlaylistResult,
    ) -> Element<'a, Message> {
        let total_dur = format_collection_duration(&self.detail_queue);
        let owner = if pl.author.trim().is_empty() {
            "Playlist"
        } else {
            pl.author.as_str()
        };
        let meta = if total_dur.is_empty() {
            format!("{owner} · {} songs", self.detail_queue.len())
        } else {
            format!("{owner} · {} songs, {total_dur}", self.detail_queue.len())
        };
        let hero = self.view_spotify_collection_hero(
            c,
            "PUBLIC PLAYLIST",
            &pl.title,
            meta,
            &pl.artwork_url,
            &self.detail_queue,
            &self.detail_queue,
            None,
            None,
        );
        column![
            hero,
            self.view_spotify_table(c, &self.detail_queue, ""),
        ]
        .spacing(12)
        .height(Length::Fill)
        .into()
    }

    fn view_saved_playlist_detail(&self, c: UiColors, id: i64) -> Element<'_, Message> {
        let Some(pl) = self.playlists.iter().find(|p| p.id == id) else {
            return column![back_pill_btn(c, Message::BackFromDetail)]
                .spacing(14)
                .into();
        };
        let queue = self
            .saved_playlist_queues
            .get(&id)
            .unwrap_or(&self.detail_queue);
        let total_dur = format_collection_duration(queue);
        let meta = if total_dur.is_empty() {
            format!("{} · {} songs", pl.subtitle, queue.len())
        } else {
            format!("{} · {} songs, {total_dur}", pl.subtitle, queue.len())
        };
        let has_custom = self.custom_playlist_covers.contains_key(&pl.id);
        let mut extra_row = Row::new().spacing(8).align_y(Alignment::Center);
        extra_row = extra_row.push(
            button(icon_label(
                IconKind::Palette,
                "Choose Photo",
                13.0,
                12.0,
                c.text_primary,
            ))
            .padding([8, 13])
            .on_press(Message::PickPlaylistCover(pl.id))
            .style(pill_button_style(c, false)),
        );
        if has_custom {
            extra_row = extra_row.push(
                button(text("Reset Cover").size(12).color(c.text_secondary))
                    .padding([8, 12])
                    .on_press(Message::ClearPlaylistCover(pl.id))
                    .style(pill_button_style(c, false)),
            );
        }
        extra_row = extra_row.push(
            button(text("Delete").size(12).color(c.text_secondary))
                .padding([8, 12])
                .on_press(Message::DeletePlaylist(pl.id))
                .style(pill_button_style(c, false)),
        );
        let hero = self.view_spotify_collection_hero(
            c,
            "PUBLIC PLAYLIST",
            &pl.title,
            meta,
            self.resolved_playlist_cover(pl),
            queue,
            queue,
            Some(Message::PickPlaylistCover(pl.id)),
            Some(extra_row.into()),
        );
        column![hero, self.view_spotify_table(c, queue, "")]
            .spacing(12)
            .height(Length::Fill)
            .into()
    }

    fn view_stats(&self, c: UiColors) -> Element<'_, Message> {
        let s = &self.stats;
        let avail_w = self.stats_content_width();

        let mut period_row = Row::new().spacing(6).align_y(Alignment::Center);
        for range in StatsTimeRange::ALL {
            let active = self.stats_range == range;
            period_row = period_row.push(
                button(text(range.label()).size(11))
                    .padding([5, 11])
                    .on_press(Message::SelectStatsRange(range))
                    .style(chip_button_style(c, active)),
            );
        }
        period_row = period_row.push(
            button(ui_icon(IconKind::Refresh, 13.0, c.text_secondary))
                .padding([6, 8])
                .on_press(Message::RefreshStats)
                .style(ghost_button_style(c, false)),
        );

        let header = row![
            column![
                text("Statistics").size(27).color(c.text_primary),
                text(format!(
                    "{} · {} plays across {} days",
                    s.range_label, s.total_plays, s.active_days
                ))
                .size(12)
                .color(c.text_secondary),
            ]
            .spacing(3),
            horizontal_space(),
            period_row,
        ]
        .spacing(12)
        .align_y(Alignment::Center);

        let mut tabs_row = Row::new().spacing(8).align_y(Alignment::Center);
        for tab in StatsTab::ALL {
            let active = self.stats_tab == tab;
            let count_opt = match tab {
                StatsTab::Overview => None,
                StatsTab::Tracks => Some(s.rich_tracks.len()),
                StatsTab::Artists => Some(s.rich_artists.len()),
                StatsTab::Albums => Some(s.rich_albums.len()),
                StatsTab::Genres => Some(s.rich_genres.len()),
                StatsTab::History => Some(s.recent_plays.len()),
            };
            let label = match count_opt {
                Some(n) if n > 0 => format!("{} ({n})", tab.label()),
                _ => tab.label().to_string(),
            };
            tabs_row = tabs_row.push(
                button(text(label).size(12))
                    .padding([7, 13])
                    .on_press(Message::SelectStatsTab(tab))
                    .style(chip_button_style(c, active)),
            );
        }

        let body: Element<'_, Message> = match self.stats_tab {
            StatsTab::Overview => self.view_stats_overview(c, avail_w),
            StatsTab::Tracks => self.view_stats_tracks_tab(c),
            StatsTab::Artists => self.view_stats_artists_tab(c),
            StatsTab::Albums => self.view_stats_albums_tab(c),
            StatsTab::Genres => self.view_stats_genres_tab(c),
            StatsTab::History => self.view_stats_history_tab(c),
        };

        let content = column![
            header,
            scrollable(tabs_row)
                .direction(scrollable::Direction::Horizontal(Default::default()))
                .style(scrollable_style(c)),
            body,
        ]
        .spacing(16)
        .padding(Padding {
            top: 0.0,
            right: 8.0,
            bottom: 24.0,
            left: 0.0,
        });

        scrollable(content)
            .id(self.track_scroll_id.clone())
            .on_scroll(Message::TrackListScrolled)
            .style(scrollable_style(c))
            .into()
    }

    fn stats_content_width(&self) -> f32 {
        let rail_w = if self.rail_expanded {
            self.prefs.lw_rail_width + 5.0
        } else {
            0.0
        };
        let panel_w = if self.right_panel != RightPanelKind::None {
            self.prefs.lw_right_panel_width + 5.0
        } else {
            0.0
        };
        (self.window_size.width - rail_w - panel_w - 48.0).max(460.0)
    }

    fn view_stats_kpi_tile<'a>(
        &'a self,
        c: UiColors,
        overline: &'a str,
        value: String,
        sub: String,
    ) -> Element<'a, Message> {
        container(
            column![
                text(overline).size(10).color(c.text_tertiary),
                uni_text(value).size(24).color(c.text_primary),
                uni_text(sub)
                    .size(11)
                    .color(c.text_secondary)
                    .wrapping(Wrapping::None),
            ]
            .spacing(5)
            .clip(true),
        )
        .padding(14)
        .width(Length::FillPortion(1))
        .style(panel_style(c, c.surface_raised, 12.0))
        .into()
    }

    fn view_stats_progress_bar(
        &self,
        c: UiColors,
        ratio: f32,
        height: f32,
    ) -> Element<'_, Message> {
        let pct = (ratio.clamp(0.0, 1.0) * 1000.0).round().max(1.0) as u16;
        let fill_w = (pct.clamp(1, 1000)).max(8);
        let rem_w = 1000u16.saturating_sub(fill_w);
        let track_bg = Color {
            a: 0.16,
            ..c.outline_soft
        };
        let mut r = Row::new().spacing(0).height(Length::Fixed(height));
        r = r.push(
            container(Space::new(Length::Fill, Length::Fixed(height)))
                .width(Length::FillPortion(fill_w))
                .style(move |_| box_style(c.accent, Color::TRANSPARENT, height * 0.5)),
        );
        if rem_w > 0 {
            r = r.push(
                container(Space::new(Length::Fill, Length::Fixed(height)))
                    .width(Length::FillPortion(rem_w))
                    .style(move |_| box_style(Color::TRANSPARENT, Color::TRANSPARENT, 0.0)),
            );
        }
        container(r)
            .width(Length::Fill)
            .height(Length::Fixed(height))
            .clip(true)
            .style(move |_| box_style(track_bg, Color::TRANSPARENT, height * 0.5))
            .into()
    }

    fn view_stats_personality_card<'a>(
        &'a self,
        c: UiColors,
        title: &'a str,
        pct: usize,
        sub: &'a str,
    ) -> Element<'a, Message> {
        let ratio = pct as f32 / 100.0;
        container(
            column![
                row![
                    uni_text(title).size(13).color(c.text_primary),
                    horizontal_space(),
                    text(format!("{pct}%")).size(12).color(c.accent),
                ]
                .align_y(Alignment::Center),
                self.view_stats_progress_bar(c, ratio, 5.0),
                uni_text(sub)
                    .size(11)
                    .color(c.text_secondary)
                    .wrapping(Wrapping::None),
            ]
            .spacing(7)
            .clip(true),
        )
        .padding(12)
        .width(Length::FillPortion(1))
        .style(panel_style(c, c.surface, 10.0))
        .into()
    }

    fn view_stats_overview(&self, c: UiColors, avail_w: f32) -> Element<'_, Message> {
        let s = &self.stats;
        let daily_avg_ms = if s.active_days > 0 {
            s.total_duration_ms / s.active_days as i64
        } else {
            0
        };
        let streak_val = if s.current_streak_days == 1 {
            "1 day".to_string()
        } else {
            format!("{} days", s.current_streak_days)
        };
        let discovery_pct = if s.unique_artists > 0 {
            (s.new_artists_count * 100) / s.unique_artists
        } else {
            0
        };
        let peak_label = if s.total_plays > 0 {
            format_hour_12(s.peak_hour)
        } else {
            "—".to_string()
        };
        let peak_phase = match s.peak_hour {
            5..=11 => "Morning listener",
            12..=16 => "Afternoon listener",
            17..=21 => "Evening listener",
            _ => "Night listener",
        };

        let kpi_row1 = row![
            self.view_stats_kpi_tile(
                c,
                "TIME LISTENED",
                format_stats_duration(s.total_duration_ms),
                format!("{} active days · {} total tracks", s.active_days, s.total_plays),
            ),
            self.view_stats_kpi_tile(
                c,
                "PLAYS",
                s.total_plays.to_string(),
                format!("{} artists · {} tracks · {} albums", s.unique_artists, s.unique_tracks, s.unique_albums),
            ),
            self.view_stats_kpi_tile(
                c,
                "DAILY AVERAGE",
                format_stats_duration(daily_avg_ms),
                format!("{} active days of {}", s.active_days, s.window_days.max(1)),
            ),
            self.view_stats_kpi_tile(
                c,
                "STREAK",
                streak_val,
                format!("Longest: {} days", s.longest_streak_days),
            ),
        ]
        .spacing(12);

        let kpi_row2 = row![
            self.view_stats_kpi_tile(
                c,
                "DISCOVERY",
                s.new_artists_count.to_string(),
                format!("new artists ({discovery_pct}% new)"),
            ),
            self.view_stats_kpi_tile(
                c,
                "SESSIONS",
                s.session_count.to_string(),
                format!(
                    "avg {:.1} tracks · longest {}",
                    s.avg_tracks_per_session, s.longest_session_tracks
                ),
            ),
            self.view_stats_kpi_tile(
                c,
                "PEAK HOUR",
                peak_label.clone(),
                format!("{peak_phase} · heaviest bucket"),
            ),
            self.view_stats_kpi_tile(
                c,
                "REPLAYS",
                format!("{}%", s.replay_pct),
                format!("of total plays ({} in top 5)", s.top5_plays),
            ),
        ]
        .spacing(12);

        // -- Listening Personality (4 cards) -------------------------------------
        let p = &s.personality;
        let personality_panel = container(
            column![
                row![
                    text("Your listening personality").size(15).color(c.text_primary),
                    horizontal_space(),
                    text(format!("based on {}", s.range_label))
                        .size(11)
                        .color(c.text_tertiary),
                ]
                .align_y(Alignment::Center),
                row![
                    self.view_stats_personality_card(c, "Explorer", p.explorer_pct, &p.explorer_sub),
                    self.view_stats_personality_card(
                        c,
                        "Variety seeker",
                        p.variety_pct,
                        &p.variety_sub,
                    ),
                    self.view_stats_personality_card(c, &p.rhythm_title, p.rhythm_pct, &p.rhythm_sub),
                    self.view_stats_personality_card(c, "Loyalist", p.loyalist_pct, &p.loyalist_sub),
                ]
                .spacing(10),
            ]
            .spacing(12),
        )
        .padding(16)
        .width(Length::Fill)
        .style(panel_style(c, c.surface_raised, 14.0));

        // -- Listening Activity Bar Chart ----------------------------------------
        let daily_slice: Vec<&(String, usize, i64)> = if s.daily_bars.len() > 30 {
            s.daily_bars[s.daily_bars.len() - 30..].iter().collect()
        } else {
            s.daily_bars.iter().collect()
        };
        let max_val = daily_slice
            .iter()
            .map(|(_, cnt, dur)| {
                if self.stats_activity_by_time {
                    (*dur / 60_000).max(0) as usize
                } else {
                    *cnt
                }
            })
            .max()
            .unwrap_or(1)
            .max(1);

        let bars_view: Element<'_, Message> = if daily_slice.is_empty() {
            container(
                text("Play songs to populate your daily listening activity.")
                    .size(12)
                    .color(c.text_tertiary),
            )
            .height(Length::Fixed(110.0))
            .width(Length::Fill)
            .align_x(Alignment::Center)
            .align_y(Alignment::Center)
            .into()
        } else {
            let mut bars_row = Row::new().spacing(4).height(Length::Fixed(116.0));
            let step = (daily_slice.len() / 10).max(1);
            for (idx, (date_str, cnt, dur_ms)) in daily_slice.iter().enumerate() {
                let val = if self.stats_activity_by_time {
                    (*dur_ms / 60_000).max(0) as usize
                } else {
                    *cnt
                };
                let fill_p = ((val as f32 / max_val as f32) * 100.0)
                    .round()
                    .clamp(8.0, 100.0) as u16;
                let gap_p = 100u16.saturating_sub(fill_p);
                let selected = self.stats_selected_day.as_deref() == Some(date_str.as_str());
                let bar_col = if selected {
                    c.accent
                } else if val == max_val && val > 0 {
                    c.accent
                } else {
                    Color { a: 0.56, ..c.accent }
                };
                let short_day = date_str.get(5..).unwrap_or(date_str.as_str());
                let show_lbl = idx % step == 0 || idx + 1 == daily_slice.len();
                let mut bar_stack = Column::new().width(Length::Fill).height(Length::Fixed(92.0));
                if gap_p > 0 {
                    bar_stack = bar_stack.push(Space::new(Length::Fill, Length::FillPortion(gap_p)));
                }
                bar_stack = bar_stack.push(
                    container(Space::new(Length::Fill, Length::Fill))
                        .width(Length::Fill)
                        .height(Length::FillPortion(fill_p))
                        .style(move |_| {
                            box_style(
                                bar_col,
                                if selected { Color::WHITE } else { Color::TRANSPARENT },
                                4.0,
                            )
                        }),
                );
                let tip = format!(
                    "{date_str}: {cnt} plays ({})",
                    format_stats_duration(*dur_ms)
                );
                let bar_btn = tooltip(
                    button(
                        column![
                            bar_stack,
                            text(if show_lbl { short_day } else { "" })
                                .size(9)
                                .color(c.text_tertiary),
                        ]
                        .spacing(4)
                        .align_x(Alignment::Center),
                    )
                    .padding(1)
                    .width(Length::Fill)
                    .on_press(Message::SelectStatsDay(Some(date_str.clone())))
                    .style(ghost_button_style(c, selected)),
                    container(text(tip).size(11).color(c.text_primary)).padding([4, 8]),
                    tooltip::Position::Top,
                )
                .style(modal_style(c, 8.0));
                bars_row = bars_row.push(container(bar_btn).width(Length::FillPortion(1)));
            }
            bars_row.into()
        };

        let mut activity_col = Column::new().spacing(12).push(
            row![
                column![
                    text("Listening activity").size(15).color(c.text_primary),
                    text("by day · click any bar to inspect")
                        .size(11)
                        .color(c.text_tertiary),
                ]
                .spacing(2),
                horizontal_space(),
                button(text("Time").size(11))
                    .padding([4, 10])
                    .on_press(Message::ToggleStatsActivityMetric)
                    .style(chip_button_style(c, self.stats_activity_by_time)),
                button(text("Plays").size(11))
                    .padding([4, 10])
                    .on_press(Message::ToggleStatsActivityMetric)
                    .style(chip_button_style(c, !self.stats_activity_by_time)),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        );
        activity_col = activity_col.push(bars_view);
        if let Some(ref day) = self.stats_selected_day {
            let mut day_list = Column::new().spacing(4);
            day_list = day_list.push(
                row![
                    text(format!(
                        "Played on {day} ({})",
                        self.stats_selected_day_plays.len()
                    ))
                    .size(12)
                    .color(c.text_primary),
                    horizontal_space(),
                    close_icon_btn(c, Message::SelectStatsDay(None)),
                ]
                .align_y(Alignment::Center),
            );
            for p in self.stats_selected_day_plays.iter().take(6) {
                day_list = day_list.push(
                    button(
                        row![
                            uni_text(&p.title).size(12).color(c.text_primary),
                            text("·").size(12).color(c.text_tertiary),
                            uni_text(&p.artist).size(11).color(c.text_secondary),
                            horizontal_space(),
                            text(format_clock_12(&p.time_label))
                                .size(11)
                                .color(c.text_tertiary),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                    )
                    .width(Length::Fill)
                    .padding([4, 6])
                    .on_press(Message::PlayStatsTrack {
                        title: p.title.clone(),
                        artist: p.artist.clone(),
                        album: p.album.clone(),
                        artwork_url: p.artwork_url.clone(),
                        video_id: String::new(),
                    })
                    .style(ghost_button_style(c, false)),
                );
            }
            activity_col = activity_col.push(
                container(day_list)
                    .padding(10)
                    .style(panel_style(c, c.surface, 10.0)),
            );
        }

        let activity_card = container(activity_col)
            .padding(16)
            .width(Length::Fill)
            .style(panel_style(c, c.surface_raised, 14.0));

        // -- Listening Clock (7x24) + Time of Day (24h) --------------------------
        let clock_card = container(self.view_stats_clock_grid(c))
            .padding(16)
            .width(Length::FillPortion(3))
            .style(panel_style(c, c.surface_raised, 14.0));

        let time_of_day_card = container(self.view_stats_time_of_day(c, &peak_label))
            .padding(16)
            .width(Length::FillPortion(2))
            .style(panel_style(c, c.surface_raised, 14.0));

        let clock_row: Element<'_, Message> = if avail_w >= 860.0 {
            row![clock_card, time_of_day_card]
                .spacing(12)
                .align_y(Alignment::Start)
                .into()
        } else {
            column![
                container(self.view_stats_clock_grid(c))
                    .padding(16)
                    .width(Length::Fill)
                    .style(panel_style(c, c.surface_raised, 14.0)),
                container(self.view_stats_time_of_day(c, &peak_label))
                    .padding(16)
                    .width(Length::Fill)
                    .style(panel_style(c, c.surface_raised, 14.0)),
            ]
            .spacing(12)
            .into()
        };

        // -- Past Year Heatmap (52 weeks x 7 days) -------------------------------
        let year_card = container(self.view_stats_year_grid(c))
            .padding(16)
            .width(Length::Fill)
            .style(panel_style(c, c.surface_raised, 14.0));

        // -- 4 Spotlight Cards ---------------------------------------------------
        let spot_artist = s.rich_artists.first();
        let spot_track = s.rich_tracks.first();
        let spot_album = s.rich_albums.first();
        let spot_discovery = s.new_artists.first();

        let spotlight_row = row![
            self.view_stats_spotlight_card(
                c,
                "MOST PLAYED ARTIST",
                spot_artist.map(|a| a.name.as_str()).unwrap_or("—"),
                spot_artist
                    .map(|a| format!("{} plays · {}", a.plays, format_stats_duration(a.duration_ms)))
                    .unwrap_or_else(|| "No plays yet".into()),
                spot_artist.map(|a| a.artwork_url.as_str()).unwrap_or(""),
                true,
                spot_artist.map(|a| Message::OpenStatsArtist(a.name.clone())),
            ),
            self.view_stats_spotlight_card(
                c,
                "TOP SONG",
                spot_track.map(|t| t.title.as_str()).unwrap_or("—"),
                spot_track
                    .map(|t| format!("{} · {} plays", t.artist, t.plays))
                    .unwrap_or_else(|| "No plays yet".into()),
                spot_track.map(|t| t.artwork_url.as_str()).unwrap_or(""),
                false,
                spot_track.map(|t| Message::PlayStatsTrack {
                    title: t.title.clone(),
                    artist: t.artist.clone(),
                    album: t.album.clone(),
                    artwork_url: t.artwork_url.clone(),
                    video_id: t.video_id.clone(),
                }),
            ),
            self.view_stats_spotlight_card(
                c,
                "TOP ALBUM",
                spot_album.map(|a| a.name.as_str()).unwrap_or("—"),
                spot_album
                    .map(|a| format!("{} · {} plays", a.artist, a.plays))
                    .unwrap_or_else(|| "No album plays yet".into()),
                spot_album.map(|a| a.artwork_url.as_str()).unwrap_or(""),
                false,
                spot_album.map(|a| Message::OpenStatsAlbum {
                    album: a.name.clone(),
                    artist: a.artist.clone(),
                }),
            ),
            self.view_stats_spotlight_card(
                c,
                "NEW DISCOVERY",
                spot_discovery.map(|a| a.name.as_str()).unwrap_or("—"),
                spot_discovery
                    .map(|a| format!("First discovered · {} plays", a.plays))
                    .unwrap_or_else(|| "Listen to a new artist".into()),
                spot_discovery.map(|a| a.artwork_url.as_str()).unwrap_or(""),
                true,
                spot_discovery.map(|a| Message::OpenStatsArtist(a.name.clone())),
            ),
        ]
        .spacing(12);

        // -- Top Tracks + Top Artists Previews (1..8) ----------------------------
        let mut tracks_prev = Column::new().spacing(6).push(
            row![
                text("Top tracks").size(16).color(c.text_primary),
                horizontal_space(),
                button(text("See all >").size(12).color(c.text_secondary))
                    .padding([4, 8])
                    .on_press(Message::SelectStatsTab(StatsTab::Tracks))
                    .style(ghost_button_style(c, false)),
            ]
            .align_y(Alignment::Center),
        );
        if s.rich_tracks.is_empty() {
            tracks_prev = tracks_prev.push(
                text("Play songs to rank your top tracks.")
                    .size(12)
                    .color(c.text_tertiary),
            );
        } else {
            for (idx, t) in s.rich_tracks.iter().take(8).enumerate() {
                tracks_prev = tracks_prev.push(
                    button(
                        row![
                            container(text(format!("{}", idx + 1)).size(12).color(c.text_secondary))
                                .width(Length::Fixed(20.0)),
                            self.artwork_widget(c, &t.artwork_url, 34.0),
                            column![
                                uni_text(&t.title)
                                    .size(13)
                                    .color(c.text_primary)
                                    .wrapping(Wrapping::None),
                                uni_text(&t.artist)
                                    .size(11)
                                    .color(c.text_secondary)
                                    .wrapping(Wrapping::None),
                            ]
                            .spacing(1)
                            .width(Length::Fill)
                            .clip(true),
                            text(format!("{} plays", t.plays))
                                .size(11)
                                .color(c.text_secondary),
                        ]
                        .spacing(10)
                        .align_y(Alignment::Center),
                    )
                    .width(Length::Fill)
                    .padding([5, 6])
                    .on_press(Message::PlayStatsTrack {
                        title: t.title.clone(),
                        artist: t.artist.clone(),
                        album: t.album.clone(),
                        artwork_url: t.artwork_url.clone(),
                        video_id: t.video_id.clone(),
                    })
                    .style(ghost_button_style(c, false)),
                );
            }
        }

        let mut artists_prev = Column::new().spacing(6).push(
            row![
                text("Top artists").size(16).color(c.text_primary),
                horizontal_space(),
                button(text("See all >").size(12).color(c.text_secondary))
                    .padding([4, 8])
                    .on_press(Message::SelectStatsTab(StatsTab::Artists))
                    .style(ghost_button_style(c, false)),
            ]
            .align_y(Alignment::Center),
        );
        if s.rich_artists.is_empty() {
            artists_prev = artists_prev.push(
                text("Play songs to rank your top artists.")
                    .size(12)
                    .color(c.text_tertiary),
            );
        } else {
            for (idx, a) in s.rich_artists.iter().take(8).enumerate() {
                artists_prev = artists_prev.push(
                    button(
                        row![
                            container(text(format!("{}", idx + 1)).size(12).color(c.text_secondary))
                                .width(Length::Fixed(20.0)),
                            self.circular_artwork_widget(c, &a.artwork_url, 34.0),
                            column![
                                uni_text(&a.name)
                                    .size(13)
                                    .color(c.text_primary)
                                    .wrapping(Wrapping::None),
                                text(format!("{} tracks", a.track_count))
                                    .size(11)
                                    .color(c.text_secondary),
                            ]
                            .spacing(1)
                            .width(Length::Fill)
                            .clip(true),
                            text(format!("{} plays", a.plays))
                                .size(11)
                                .color(c.text_secondary),
                        ]
                        .spacing(10)
                        .align_y(Alignment::Center),
                    )
                    .width(Length::Fill)
                    .padding([5, 6])
                    .on_press(Message::OpenStatsArtist(a.name.clone()))
                    .style(ghost_button_style(c, false)),
                );
            }
        }

        let top_lists_row = row![
            container(tracks_prev)
                .padding(16)
                .width(Length::FillPortion(1))
                .style(panel_style(c, c.surface_raised, 14.0)),
            container(artists_prev)
                .padding(16)
                .width(Length::FillPortion(1))
                .style(panel_style(c, c.surface_raised, 14.0)),
        ]
        .spacing(12);

        // -- Top Genres (2 columns) ----------------------------------------------
        let max_g_plays = s.rich_genres.first().map(|g| g.plays).unwrap_or(1).max(1);
        let mut g_left = Column::new().spacing(10).width(Length::FillPortion(1));
        let mut g_right = Column::new().spacing(10).width(Length::FillPortion(1));
        for (i, g) in s.rich_genres.iter().take(6).enumerate() {
            let ratio = g.plays as f32 / max_g_plays as f32;
            let row_btn = button(
                column![
                    row![
                        uni_text(format!("{}. {}", i + 1, g.name))
                            .size(13)
                            .color(c.text_primary),
                        horizontal_space(),
                        text(format!("{}%", g.share_pct))
                            .size(12)
                            .color(c.text_secondary),
                    ]
                    .align_y(Alignment::Center),
                    self.view_stats_progress_bar(c, ratio, 5.0),
                    uni_text(g.artists.join(", "))
                        .size(11)
                        .color(c.text_tertiary)
                        .wrapping(Wrapping::None),
                ]
                .spacing(5)
                .clip(true),
            )
            .width(Length::Fill)
            .padding([6, 8])
            .on_press(Message::PlayStatsGenre(g.name.clone()))
            .style(ghost_button_style(c, false));
            if i % 2 == 0 {
                g_left = g_left.push(row_btn);
            } else {
                g_right = g_right.push(row_btn);
            }
        }
        let genres_card = container(
            column![
                row![
                    text("Top genres").size(16).color(c.text_primary),
                    horizontal_space(),
                    button(text("See all >").size(12).color(c.text_secondary))
                        .padding([4, 8])
                        .on_press(Message::SelectStatsTab(StatsTab::Genres))
                        .style(ghost_button_style(c, false)),
                ]
                .align_y(Alignment::Center),
                if s.rich_genres.is_empty() {
                    Element::from(
                        text("Genres will appear as your local history grows.")
                            .size(12)
                            .color(c.text_tertiary),
                    )
                } else {
                    row![g_left, g_right].spacing(18).into()
                },
            ]
            .spacing(12),
        )
        .padding(16)
        .width(Length::Fill)
        .style(panel_style(c, c.surface_raised, 14.0));

        // -- Top Albums Horizontal Shelf -----------------------------------------
        let mut album_cards = Row::new().spacing(12);
        for (i, al) in s.rich_albums.iter().take(12).enumerate() {
            album_cards = album_cards.push(
                button(
                    column![
                        self.artwork_widget(c, &al.artwork_url, 128.0),
                        uni_text(format!("#{} {}", i + 1, al.name))
                            .size(12)
                            .color(c.text_primary)
                            .wrapping(Wrapping::None),
                        uni_text(format!("{} · {} plays", al.artist, al.plays))
                            .size(11)
                            .color(c.text_secondary)
                            .wrapping(Wrapping::None),
                    ]
                    .spacing(6)
                    .width(Length::Fixed(132.0))
                    .clip(true),
                )
                .padding(8)
                .on_press(Message::OpenStatsAlbum {
                    album: al.name.clone(),
                    artist: al.artist.clone(),
                })
                .style(card_button_style(c)),
            );
        }
        let albums_card = container(
            column![
                row![
                    text("Top albums").size(16).color(c.text_primary),
                    horizontal_space(),
                    button(text("See all >").size(12).color(c.text_secondary))
                        .padding([4, 8])
                        .on_press(Message::SelectStatsTab(StatsTab::Albums))
                        .style(ghost_button_style(c, false)),
                ]
                .align_y(Alignment::Center),
                if s.rich_albums.is_empty() {
                    Element::from(
                        text("Album plays will appear here.")
                            .size(12)
                            .color(c.text_tertiary),
                    )
                } else {
                    scrollable(album_cards)
                        .direction(scrollable::Direction::Horizontal(Default::default()))
                        .style(scrollable_style(c))
                        .into()
                },
            ]
            .spacing(12),
        )
        .padding(16)
        .width(Length::Fill)
        .style(panel_style(c, c.surface_raised, 14.0));

        // -- Bottom Row: New Discoveries + Recently Played -----------------------
        let mut disc_col = Column::new().spacing(10).push(
            row![
                text("New discoveries").size(16).color(c.text_primary),
                horizontal_space(),
                text(format!("{} artists", s.new_artists_count))
                    .size(11)
                    .color(c.text_tertiary),
            ]
            .align_y(Alignment::Center),
        );
        if s.new_artists.is_empty() {
            disc_col = disc_col.push(
                text("Newly played artists in this period appear here.")
                    .size(12)
                    .color(c.text_tertiary),
            );
        } else {
            let mut d_grid = Column::new().spacing(10);
            for chunk in s.new_artists.iter().take(12).collect::<Vec<_>>().chunks(4) {
                let mut r = Row::new().spacing(10);
                for a in chunk {
                    r = r.push(
                        button(
                            column![
                                self.circular_artwork_widget(c, &a.artwork_url, 56.0),
                                uni_text(&a.name)
                                    .size(11)
                                    .color(c.text_primary)
                                    .wrapping(Wrapping::None),
                            ]
                            .spacing(5)
                            .align_x(Alignment::Center)
                            .width(Length::FillPortion(1))
                            .clip(true),
                        )
                        .padding(6)
                        .width(Length::FillPortion(1))
                        .on_press(Message::OpenStatsArtist(a.name.clone()))
                        .style(ghost_button_style(c, false)),
                    );
                }
                d_grid = d_grid.push(r);
            }
            disc_col = disc_col.push(d_grid);
        }

        let mut recent_col = Column::new().spacing(6).push(
            row![
                text("Recently played").size(16).color(c.text_primary),
                horizontal_space(),
                button(text("Full history >").size(12).color(c.text_secondary))
                    .padding([4, 8])
                    .on_press(Message::SelectStatsTab(StatsTab::History))
                    .style(ghost_button_style(c, false)),
            ]
            .align_y(Alignment::Center),
        );
        if s.recent_plays.is_empty() {
            recent_col = recent_col.push(
                text("Recent plays will appear here.")
                    .size(12)
                    .color(c.text_tertiary),
            );
        } else {
            for p in s.recent_plays.iter().take(8) {
                recent_col = recent_col.push(
                    button(
                        row![
                            self.artwork_widget(c, &p.artwork_url, 32.0),
                            column![
                                uni_text(&p.title)
                                    .size(12)
                                    .color(c.text_primary)
                                    .wrapping(Wrapping::None),
                                uni_text(&p.artist)
                                    .size(11)
                                    .color(c.text_secondary)
                                    .wrapping(Wrapping::None),
                            ]
                            .spacing(1)
                            .width(Length::Fill)
                            .clip(true),
                            text(format_relative_ms(p.played_at_millis))
                                .size(11)
                                .color(c.text_tertiary),
                        ]
                        .spacing(10)
                        .align_y(Alignment::Center),
                    )
                    .width(Length::Fill)
                    .padding([4, 6])
                    .on_press(Message::PlayStatsTrack {
                        title: p.title.clone(),
                        artist: p.artist.clone(),
                        album: p.album.clone(),
                        artwork_url: p.artwork_url.clone(),
                        video_id: String::new(),
                    })
                    .style(ghost_button_style(c, false)),
                );
            }
        }

        let bottom_row = row![
            container(disc_col)
                .padding(16)
                .width(Length::FillPortion(1))
                .style(panel_style(c, c.surface_raised, 14.0)),
            container(recent_col)
                .padding(16)
                .width(Length::FillPortion(1))
                .style(panel_style(c, c.surface_raised, 14.0)),
        ]
        .spacing(12);

        column![
            kpi_row1,
            kpi_row2,
            personality_panel,
            activity_card,
            clock_row,
            year_card,
            spotlight_row,
            top_lists_row,
            genres_card,
            albums_card,
            bottom_row,
            self.view_stats_listenbrainz(c),
        ]
        .spacing(14)
        .into()
    }

    fn view_stats_spotlight_card<'a>(
        &'a self,
        c: UiColors,
        tag: &'a str,
        title: &'a str,
        sub: String,
        art_url: &'a str,
        circular: bool,
        on_press: Option<Message>,
    ) -> Element<'a, Message> {
        let art = if circular {
            self.circular_artwork_widget(c, art_url, 48.0)
        } else {
            self.artwork_widget(c, art_url, 48.0)
        };
        let inner = row![
            art,
            column![
                text(tag).size(9).color(c.accent),
                uni_text(title)
                    .size(14)
                    .color(c.text_primary)
                    .wrapping(Wrapping::None),
                uni_text(sub)
                    .size(11)
                    .color(c.text_secondary)
                    .wrapping(Wrapping::None),
            ]
            .spacing(3)
            .width(Length::Fill)
            .clip(true),
        ]
        .spacing(12)
        .align_y(Alignment::Center);

        if let Some(msg) = on_press {
            button(inner)
                .padding(12)
                .width(Length::FillPortion(1))
                .on_press(msg)
                .style(card_button_style(c))
                .into()
        } else {
            container(inner)
                .padding(12)
                .width(Length::FillPortion(1))
                .style(panel_style(c, c.surface_raised, 12.0))
                .into()
        }
    }

    fn view_stats_clock_grid(&self, c: UiColors) -> Element<'_, Message> {
        let grid = &self.stats.clock_grid;
        let max_cell = grid
            .iter()
            .flat_map(|row| row.iter().copied())
            .max()
            .unwrap_or(1)
            .max(1);
        let day_names = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

        let mut col = Column::new().spacing(8).push(
            row![
                text("Listening clock").size(15).color(c.text_primary),
                text("when you listen")
                    .size(11)
                    .color(c.text_tertiary),
                horizontal_space(),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );

        let mut hdr = Row::new().spacing(2).push(Space::new(Length::Fixed(30.0), Length::Fixed(12.0)));
        for h in 0..24 {
            let lbl = if h % 4 == 0 {
                format!("{h}")
            } else {
                String::new()
            };
            hdr = hdr.push(
                container(text(lbl).size(9).color(c.text_tertiary))
                    .width(Length::FillPortion(1))
                    .align_x(Alignment::Center),
            );
        }
        col = col.push(hdr);

        for (d_idx, day) in day_names.iter().enumerate() {
            let mut r = Row::new().spacing(2).align_y(Alignment::Center);
            r = r.push(
                container(text(*day).size(10).color(c.text_secondary))
                    .width(Length::Fixed(30.0)),
            );
            for h in 0..24 {
                let cnt = grid[d_idx][h];
                let cell_bg = if cnt == 0 {
                    Color {
                        a: 0.14,
                        ..c.outline_soft
                    }
                } else {
                    let t = (cnt as f32 / max_cell as f32).clamp(0.18, 1.0);
                    Color {
                        a: 0.25 + 0.72 * t,
                        ..c.accent
                    }
                };
                let tip = format!("{day} {hr}: {cnt} plays", hr = format_hour_12(h as u8));
                let cell = tooltip(
                    container(Space::new(Length::Fill, Length::Fixed(16.0)))
                        .width(Length::FillPortion(1))
                        .style(move |_| box_style(cell_bg, Color::TRANSPARENT, 3.0)),
                    container(text(tip).size(11).color(c.text_primary)).padding([4, 8]),
                    tooltip::Position::Top,
                )
                .style(modal_style(c, 8.0));
                r = r.push(container(cell).width(Length::FillPortion(1)));
            }
            col = col.push(r);
        }
        col.into()
    }

    fn view_stats_time_of_day(&self, c: UiColors, peak_label: &str) -> Element<'_, Message> {
        let hourly = &self.stats.hourly;
        let max_hr = hourly.iter().map(|(_, v)| *v).max().unwrap_or(1).max(1);
        let mut col = Column::new().spacing(10).push(
            row![
                text("Time of day").size(15).color(c.text_primary),
                horizontal_space(),
                text(format!("peaks at {peak_label}"))
                    .size(11)
                    .color(c.text_tertiary),
            ]
            .align_y(Alignment::Center),
        );

        let buckets = [
            ("Morning (6a–12p)", 6usize..12),
            ("Afternoon (12p–5p)", 12..17),
            ("Evening (5p–10p)", 17..22),
            ("Night (10p–6a)", 0..6),
        ];
        let mut bars = Column::new().spacing(8);
        for (idx, (label, range)) in buckets.iter().enumerate() {
            let sum: usize = if idx == 3 {
                hourly[22..24].iter().chain(hourly[0..6].iter()).map(|(_, v)| *v).sum()
            } else {
                hourly[range.clone()].iter().map(|(_, v)| *v).sum()
            };
            let _ = max_hr;
            let total = self.stats.total_plays.max(1);
            let ratio = sum as f32 / total as f32;
            bars = bars.push(
                column![
                    row![
                        text(*label).size(11).color(c.text_secondary),
                        horizontal_space(),
                        text(format!("{sum} plays")).size(11).color(c.text_tertiary),
                    ],
                    self.view_stats_progress_bar(c, ratio, 7.0),
                ]
                .spacing(4),
            );
        }
        col = col.push(bars);
        col.into()
    }

    fn view_stats_year_grid(&self, c: UiColors) -> Element<'_, Message> {
        let s = &self.stats;
        let max_day = s.year_max_day.max(1);
        let mut weeks_row = Row::new().spacing(2);
        for week in s.year_grid.chunks(7) {
            let mut week_col = Column::new().spacing(2).width(Length::FillPortion(1));
            for (date_str, cnt) in week {
                let bg = if *cnt == 0 {
                    Color {
                        a: 0.14,
                        ..c.outline_soft
                    }
                } else {
                    let ratio = (*cnt as f32 / max_day as f32).clamp(0.18, 1.0);
                    Color {
                        a: 0.25 + 0.72 * ratio,
                        ..c.accent
                    }
                };
                let tip = format!("{date_str}: {cnt} plays");
                let cell = tooltip(
                    container(Space::new(Length::Fill, Length::Fixed(10.0)))
                        .width(Length::Fill)
                        .style(move |_| box_style(bg, Color::TRANSPARENT, 2.0)),
                    container(text(tip).size(11).color(c.text_primary)).padding([4, 8]),
                    tooltip::Position::Top,
                )
                .style(modal_style(c, 8.0));
                week_col = week_col.push(cell);
            }
            weeks_row = weeks_row.push(week_col);
        }

        column![
            row![
                text("Past year").size(15).color(c.text_primary),
                text(format!(
                    "{} plays on {} days · max {} in a day",
                    s.year_total_plays, s.year_active_days, s.year_max_day
                ))
                .size(11)
                .color(c.text_tertiary),
                horizontal_space(),
                text("Less").size(10).color(c.text_tertiary),
                container(Space::new(Length::Fixed(10.0), Length::Fixed(10.0)))
                    .style(move |_| box_style(Color { a: 0.14, ..c.outline_soft }, Color::TRANSPARENT, 2.0)),
                container(Space::new(Length::Fixed(10.0), Length::Fixed(10.0)))
                    .style(move |_| box_style(Color { a: 0.50, ..c.accent }, Color::TRANSPARENT, 2.0)),
                container(Space::new(Length::Fixed(10.0), Length::Fixed(10.0)))
                    .style(move |_| box_style(c.accent, Color::TRANSPARENT, 2.0)),
                text("More").size(10).color(c.text_tertiary),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
            weeks_row,
        ]
        .spacing(10)
        .into()
    }

    fn view_stats_toolbar<'a>(&'a self, c: UiColors, placeholder: &'a str) -> Element<'a, Message> {
        let mut r = row![
            text_input(placeholder, &self.stats_search)
                .on_input(Message::StatsSearchChanged)
                .padding(9)
                .width(Length::Fixed(260.0))
                .style(input_style(c)),
            horizontal_space(),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        for sort in StatsSort::ALL {
            r = r.push(
                button(text(sort.label()).size(11))
                    .padding([5, 11])
                    .on_press(Message::SetStatsSort(sort))
                    .style(chip_button_style(c, self.stats_sort == sort)),
            );
        }
        r.into()
    }

    fn view_stats_tracks_tab(&self, c: UiColors) -> Element<'_, Message> {
        let q = self.stats_search.trim().to_lowercase();
        let mut rows: Vec<&TrackStatRow> = self
            .stats
            .rich_tracks
            .iter()
            .filter(|t| {
                q.is_empty()
                    || t.title.to_lowercase().contains(&q)
                    || t.artist.to_lowercase().contains(&q)
                    || t.album.to_lowercase().contains(&q)
            })
            .collect();
        match self.stats_sort {
            StatsSort::Plays => rows.sort_by(|a, b| b.plays.cmp(&a.plays)),
            StatsSort::Time => rows.sort_by(|a, b| b.duration_ms.cmp(&a.duration_ms)),
            StatsSort::Recent => rows.sort_by(|a, b| b.last_played_millis.cmp(&a.last_played_millis)),
            StatsSort::AZ => rows.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase())),
        }

        let max_plays = rows.iter().map(|r| r.plays).max().unwrap_or(1).max(1);
        let mut col = Column::new().spacing(10).push(self.view_stats_toolbar(c, "Filter tracks..."));
        if rows.is_empty() {
            col = col.push(
                text("No matching tracks in this time window.")
                    .size(13)
                    .color(c.text_secondary),
            );
        } else {
            for (idx, t) in rows.iter().take(60).enumerate() {
                let ratio = t.plays as f32 / max_plays as f32;
                col = col.push(
                    button(
                        row![
                            container(text(format!("{}", idx + 1)).size(12).color(c.text_secondary))
                                .width(Length::Fixed(26.0)),
                            self.artwork_widget(c, &t.artwork_url, 40.0),
                            column![
                                uni_text(&t.title)
                                    .size(13)
                                    .color(c.text_primary)
                                    .wrapping(Wrapping::None),
                                uni_text(if t.album.is_empty() {
                                    t.artist.clone()
                                } else {
                                    format!("{} · {}", t.artist, t.album)
                                })
                                .size(11)
                                .color(c.text_secondary)
                                .wrapping(Wrapping::None),
                            ]
                            .spacing(2)
                            .width(Length::Fill)
                            .clip(true),
                            container(
                                text(format_relative_ms(t.last_played_millis))
                                    .size(11)
                                    .color(c.text_tertiary),
                            )
                            .width(Length::Fixed(72.0))
                            .align_x(Alignment::End),
                            container(
                                text(format_stats_duration(t.duration_ms))
                                    .size(11)
                                    .color(c.text_secondary),
                            )
                            .width(Length::Fixed(64.0))
                            .align_x(Alignment::End),
                            container(self.view_stats_progress_bar(c, ratio, 5.0))
                                .width(Length::Fixed(86.0)),
                            container(
                                text(format!("{} plays", t.plays))
                                    .size(12)
                                    .color(c.text_primary),
                            )
                            .width(Length::Fixed(68.0))
                            .align_x(Alignment::End),
                        ]
                        .spacing(12)
                        .align_y(Alignment::Center),
                    )
                    .width(Length::Fill)
                    .padding([7, 10])
                    .on_press(Message::PlayStatsTrack {
                        title: t.title.clone(),
                        artist: t.artist.clone(),
                        album: t.album.clone(),
                        artwork_url: t.artwork_url.clone(),
                        video_id: t.video_id.clone(),
                    })
                    .style(track_row_button_style(c, false)),
                );
            }
        }
        container(col)
            .padding(16)
            .width(Length::Fill)
            .style(panel_style(c, c.surface_raised, 14.0))
            .into()
    }

    fn view_stats_artists_tab(&self, c: UiColors) -> Element<'_, Message> {
        let q = self.stats_search.trim().to_lowercase();
        let mut rows: Vec<&ArtistStatRow> = self
            .stats
            .rich_artists
            .iter()
            .filter(|a| q.is_empty() || a.name.to_lowercase().contains(&q))
            .collect();
        match self.stats_sort {
            StatsSort::Plays => rows.sort_by(|a, b| b.plays.cmp(&a.plays)),
            StatsSort::Time => rows.sort_by(|a, b| b.duration_ms.cmp(&a.duration_ms)),
            StatsSort::Recent => rows.sort_by(|a, b| b.last_played_millis.cmp(&a.last_played_millis)),
            StatsSort::AZ => rows.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
        }

        let max_plays = rows.iter().map(|r| r.plays).max().unwrap_or(1).max(1);
        let mut col = Column::new().spacing(10).push(self.view_stats_toolbar(c, "Filter artists..."));
        if rows.is_empty() {
            col = col.push(
                text("No matching artists in this time window.")
                    .size(13)
                    .color(c.text_secondary),
            );
        } else {
            for (idx, a) in rows.iter().take(60).enumerate() {
                let ratio = a.plays as f32 / max_plays as f32;
                col = col.push(
                    button(
                        row![
                            container(text(format!("{}", idx + 1)).size(12).color(c.text_secondary))
                                .width(Length::Fixed(26.0)),
                            self.circular_artwork_widget(c, &a.artwork_url, 40.0),
                            column![
                                uni_text(&a.name)
                                    .size(13)
                                    .color(c.text_primary)
                                    .wrapping(Wrapping::None),
                                text(format!("{} unique tracks", a.track_count))
                                    .size(11)
                                    .color(c.text_secondary),
                            ]
                            .spacing(2)
                            .width(Length::Fill)
                            .clip(true),
                            container(
                                text(format_relative_ms(a.last_played_millis))
                                    .size(11)
                                    .color(c.text_tertiary),
                            )
                            .width(Length::Fixed(72.0))
                            .align_x(Alignment::End),
                            container(
                                text(format_stats_duration(a.duration_ms))
                                    .size(11)
                                    .color(c.text_secondary),
                            )
                            .width(Length::Fixed(64.0))
                            .align_x(Alignment::End),
                            container(self.view_stats_progress_bar(c, ratio, 5.0))
                                .width(Length::Fixed(86.0)),
                            container(
                                text(format!("{} plays", a.plays))
                                    .size(12)
                                    .color(c.text_primary),
                            )
                            .width(Length::Fixed(68.0))
                            .align_x(Alignment::End),
                        ]
                        .spacing(12)
                        .align_y(Alignment::Center),
                    )
                    .width(Length::Fill)
                    .padding([7, 10])
                    .on_press(Message::OpenStatsArtist(a.name.clone()))
                    .style(track_row_button_style(c, false)),
                );
            }
        }
        container(col)
            .padding(16)
            .width(Length::Fill)
            .style(panel_style(c, c.surface_raised, 14.0))
            .into()
    }

    fn view_stats_albums_tab(&self, c: UiColors) -> Element<'_, Message> {
        let q = self.stats_search.trim().to_lowercase();
        let mut rows: Vec<&AlbumStatRow> = self
            .stats
            .rich_albums
            .iter()
            .filter(|a| {
                q.is_empty()
                    || a.name.to_lowercase().contains(&q)
                    || a.artist.to_lowercase().contains(&q)
            })
            .collect();
        match self.stats_sort {
            StatsSort::Plays => rows.sort_by(|a, b| b.plays.cmp(&a.plays)),
            StatsSort::Time => rows.sort_by(|a, b| b.duration_ms.cmp(&a.duration_ms)),
            StatsSort::Recent => rows.sort_by(|a, b| b.last_played_millis.cmp(&a.last_played_millis)),
            StatsSort::AZ => rows.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
        }

        let max_plays = rows.iter().map(|r| r.plays).max().unwrap_or(1).max(1);
        let mut col = Column::new().spacing(10).push(self.view_stats_toolbar(c, "Filter albums..."));
        if rows.is_empty() {
            col = col.push(
                text("No matching albums in this time window.")
                    .size(13)
                    .color(c.text_secondary),
            );
        } else {
            for (idx, al) in rows.iter().take(60).enumerate() {
                let ratio = al.plays as f32 / max_plays as f32;
                col = col.push(
                    button(
                        row![
                            container(text(format!("{}", idx + 1)).size(12).color(c.text_secondary))
                                .width(Length::Fixed(26.0)),
                            self.artwork_widget(c, &al.artwork_url, 40.0),
                            column![
                                uni_text(&al.name)
                                    .size(13)
                                    .color(c.text_primary)
                                    .wrapping(Wrapping::None),
                                uni_text(&al.artist)
                                    .size(11)
                                    .color(c.text_secondary)
                                    .wrapping(Wrapping::None),
                            ]
                            .spacing(2)
                            .width(Length::Fill)
                            .clip(true),
                            container(
                                text(format_relative_ms(al.last_played_millis))
                                    .size(11)
                                    .color(c.text_tertiary),
                            )
                            .width(Length::Fixed(72.0))
                            .align_x(Alignment::End),
                            container(
                                text(format_stats_duration(al.duration_ms))
                                    .size(11)
                                    .color(c.text_secondary),
                            )
                            .width(Length::Fixed(64.0))
                            .align_x(Alignment::End),
                            container(self.view_stats_progress_bar(c, ratio, 5.0))
                                .width(Length::Fixed(86.0)),
                            container(
                                text(format!("{} plays", al.plays))
                                    .size(12)
                                    .color(c.text_primary),
                            )
                            .width(Length::Fixed(68.0))
                            .align_x(Alignment::End),
                        ]
                        .spacing(12)
                        .align_y(Alignment::Center),
                    )
                    .width(Length::Fill)
                    .padding([7, 10])
                    .on_press(Message::OpenStatsAlbum {
                        album: al.name.clone(),
                        artist: al.artist.clone(),
                    })
                    .style(track_row_button_style(c, false)),
                );
            }
        }
        container(col)
            .padding(16)
            .width(Length::Fill)
            .style(panel_style(c, c.surface_raised, 14.0))
            .into()
    }

    fn view_stats_genres_tab(&self, c: UiColors) -> Element<'_, Message> {
        let genres = &self.stats.rich_genres;
        if genres.is_empty() {
            return container(
                text("No genre data recorded yet for this window.")
                    .size(13)
                    .color(c.text_secondary),
            )
            .padding(20)
            .width(Length::Fill)
            .style(panel_style(c, c.surface_raised, 14.0))
            .into();
        }
        let top = &genres[0];
        let hero_art = self
            .stats
            .rich_tracks
            .first()
            .map(|t| t.artwork_url.as_str())
            .unwrap_or("");
        let runner_up = genres
            .get(1)
            .map(|g| format!("{} · {}%", g.name, g.share_pct))
            .unwrap_or_else(|| "—".to_string());

        let spotlight = container(
            row![
                self.artwork_widget(c, hero_art, 104.0),
                column![
                    text(format!("#1 GENRE · {}", self.stats.range_label.to_uppercase()))
                        .size(10)
                        .color(c.accent),
                    uni_text(&top.name).size(26).color(c.text_primary),
                    uni_text(format!(
                        "{}% of your plays · {} · {} songs",
                        top.share_pct,
                        format_stats_duration(top.duration_ms),
                        top.song_count
                    ))
                    .size(12)
                    .color(c.text_secondary),
                    uni_text(format!("Top artists: {}", top.artists.join(", ")))
                        .size(12)
                        .color(c.text_tertiary),
                    button(icon_label(
                        IconKind::Play,
                        &format!("Play {}", top.name),
                        12.0,
                        12.0,
                        on_accent(c),
                    ))
                    .padding([7, 14])
                    .on_press(Message::PlayStatsGenre(top.name.clone()))
                    .style(pill_button_style(c, true)),
                ]
                .spacing(6)
                .width(Length::Fill),
                column![
                    text("GENRES").size(9).color(c.text_tertiary),
                    text(format!("{}", genres.len())).size(18).color(c.text_primary),
                    text("RUNNER-UP").size(9).color(c.text_tertiary),
                    uni_text(runner_up).size(12).color(c.text_secondary),
                ]
                .spacing(4)
                .align_x(Alignment::End),
            ]
            .spacing(18)
            .align_y(Alignment::Center),
        )
        .padding(18)
        .width(Length::Fill)
        .style(panel_style(c, c.surface_raised, 14.0));

        let max_g = top.plays.max(1);
        let mut all_col = Column::new().spacing(8).push(
            row![
                text("All genres").size(16).color(c.text_primary),
                horizontal_space(),
                text(format!("{} genres", genres.len()))
                    .size(12)
                    .color(c.text_tertiary),
            ]
            .align_y(Alignment::Center),
        );
        for (idx, g) in genres.iter().enumerate() {
            let ratio = g.plays as f32 / max_g as f32;
            all_col = all_col.push(
                button(
                    row![
                        container(text(format!("{}", idx + 1)).size(12).color(c.text_secondary))
                            .width(Length::Fixed(24.0)),
                        column![
                            uni_text(&g.name).size(13).color(c.text_primary),
                            uni_text(g.artists.join(", "))
                                .size(11)
                                .color(c.text_secondary)
                                .wrapping(Wrapping::None),
                        ]
                        .spacing(2)
                        .width(Length::FillPortion(3))
                        .clip(true),
                        text(format!("{} songs", g.song_count))
                            .size(11)
                            .color(c.text_tertiary),
                        text(format_stats_duration(g.duration_ms))
                            .size(11)
                            .color(c.text_secondary),
                        container(self.view_stats_progress_bar(c, ratio, 5.0))
                            .width(Length::FillPortion(2)),
                        container(text(format!("{}%", g.share_pct)).size(12).color(c.text_primary))
                            .width(Length::Fixed(40.0))
                            .align_x(Alignment::End),
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .padding([7, 10])
                .on_press(Message::PlayStatsGenre(g.name.clone()))
                .style(track_row_button_style(c, false)),
            );
        }

        column![
            spotlight,
            container(all_col)
                .padding(16)
                .width(Length::Fill)
                .style(panel_style(c, c.surface_raised, 14.0)),
        ]
        .spacing(14)
        .into()
    }

    fn view_stats_history_tab(&self, c: UiColors) -> Element<'_, Message> {
        let q = self.stats_search.trim().to_lowercase();
        let filtered: Vec<&LocalPlayEntry> = self
            .stats
            .recent_plays
            .iter()
            .filter(|p| {
                q.is_empty()
                    || p.title.to_lowercase().contains(&q)
                    || p.artist.to_lowercase().contains(&q)
                    || p.album.to_lowercase().contains(&q)
            })
            .collect();

        let mut col = Column::new().spacing(12).push(
            row![
                text_input("Search history...", &self.stats_search)
                    .on_input(Message::StatsSearchChanged)
                    .padding(9)
                    .width(Length::Fixed(280.0))
                    .style(input_style(c)),
                horizontal_space(),
                text(format!("{} plays · {}", filtered.len(), self.stats.range_label))
                    .size(12)
                    .color(c.text_tertiary),
            ]
            .align_y(Alignment::Center),
        );

        if filtered.is_empty() {
            col = col.push(
                text("No listening history entries for this filter.")
                    .size(13)
                    .color(c.text_secondary),
            );
        } else {
            let mut cur_date = String::new();
            let mut group_rows: Vec<(String, Vec<&LocalPlayEntry>)> = Vec::new();
            for p in filtered {
                if p.date_label != cur_date {
                    cur_date = p.date_label.clone();
                    group_rows.push((cur_date.clone(), vec![p]));
                } else if let Some(last) = group_rows.last_mut() {
                    last.1.push(p);
                }
            }

            let today_str = self
                .stats
                .year_grid
                .last()
                .map(|(d, _)| d.as_str())
                .unwrap_or("");
            let yest_str = self
                .stats
                .year_grid
                .len()
                .checked_sub(2)
                .and_then(|i| self.stats.year_grid.get(i))
                .map(|(d, _)| d.as_str())
                .unwrap_or("");

            for (day, entries) in group_rows {
                let day_dur: i64 = entries.iter().map(|e| e.duration_ms).sum();
                let heading = if day == today_str {
                    "Today".to_string()
                } else if day == yest_str {
                    "Yesterday".to_string()
                } else {
                    day.clone()
                };
                let mut gcol = Column::new().spacing(4).push(
                    row![
                        text(heading).size(14).color(c.text_primary),
                        text(format!(
                            "{} plays · {}",
                            entries.len(),
                            format_stats_duration(day_dur)
                        ))
                        .size(11)
                        .color(c.text_tertiary),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                );
                for p in entries {
                    gcol = gcol.push(
                        button(
                            row![
                                self.artwork_widget(c, &p.artwork_url, 38.0),
                                column![
                                    uni_text(&p.title)
                                        .size(13)
                                        .color(c.text_primary)
                                        .wrapping(Wrapping::None),
                                    uni_text(if p.album.is_empty() {
                                        p.artist.clone()
                                    } else {
                                        format!("{} · {}", p.artist, p.album)
                                    })
                                    .size(11)
                                    .color(c.text_secondary)
                                    .wrapping(Wrapping::None),
                                ]
                                .spacing(2)
                                .width(Length::Fill)
                                .clip(true),
                                text(format_clock_12(&p.time_label))
                                    .size(11)
                                    .color(c.text_tertiary),
                            ]
                            .spacing(12)
                            .align_y(Alignment::Center),
                        )
                        .width(Length::Fill)
                        .padding([6, 8])
                        .on_press(Message::PlayStatsTrack {
                            title: p.title.clone(),
                            artist: p.artist.clone(),
                            album: p.album.clone(),
                            artwork_url: p.artwork_url.clone(),
                            video_id: String::new(),
                        })
                        .style(track_row_button_style(c, false)),
                    );
                }
                col = col.push(
                    container(gcol)
                        .padding(14)
                        .width(Length::Fill)
                        .style(panel_style(c, c.surface_raised, 12.0)),
                );
            }
        }
        col.into()
    }

    fn view_stats_listenbrainz(&self, c: UiColors) -> Element<'_, Message> {
        let stat_card = |label: &'static str, val: String| {
            container(
                column![
                    text(val).size(22).color(c.text_primary),
                    text(label).size(11).color(c.text_secondary),
                ]
                .spacing(4),
            )
            .padding(14)
            .width(Length::FillPortion(1))
            .style(panel_style(c, c.surface_raised, 12.0))
        };

        if !self.prefs.is_listenbrainz_connected() {
            return container(
                row![
                    column![
                        text("ListenBrainz Cloud Sync").size(15).color(c.text_primary),
                        text("Connect your ListenBrainz token in Settings -> Integrations to mirror scrobbles and fetch cloud stats.")
                            .size(12)
                            .color(c.text_secondary),
                    ]
                    .spacing(3)
                    .width(Length::Fill),
                    button(text("Connect ListenBrainz").size(12))
                        .padding([8, 14])
                        .on_press(Message::OpenSettingsSection(SettingsSection::Integrations))
                        .style(pill_button_style(c, true)),
                ]
                .spacing(12)
                .align_y(Alignment::Center),
            )
            .padding(16)
            .style(panel_style(c, c.surface_raised, 14.0))
            .into();
        }

        let lb_sub = format!(
            "@{} · {}",
            if self.prefs.lw_lb_user.is_empty() {
                "connected"
            } else {
                self.prefs.lw_lb_user.as_str()
            },
            normalize_lb_server(&self.prefs.lw_lb_server)
        );
        let mut range_row = Row::new().spacing(6).align_y(Alignment::Center);
        for r in ListenBrainzRange::ALL {
            range_row = range_row.push(
                button(text(r.label()).size(11))
                    .padding([6, 11])
                    .on_press(Message::SelectListenBrainzRange(r))
                    .style(pill_button_style(c, self.lb_range == r)),
            );
        }
        if self.lb_pending_count > 0 {
            range_row = range_row.push(
                button(text(format!("Sync {} Queued", self.lb_pending_count)).size(11))
                    .padding([6, 11])
                    .on_press(Message::FlushListenBrainzQueue)
                    .style(pill_button_style(c, false)),
            );
        }
        range_row = range_row.push(horizontal_space());
        range_row = range_row.push(
            button(
                text(if self.lb_stats_loading {
                    "Refreshing..."
                } else {
                    "Refresh"
                })
                .size(11),
            )
            .padding([6, 12])
            .on_press(Message::LoadListenBrainzStats)
            .style(pill_button_style(c, false)),
        );

        let mut lb_section = Column::new().spacing(12).push(
            column![
                text("ListenBrainz Cloud Profile").size(18).color(c.text_primary),
                uni_text(lb_sub).size(12).color(c.text_secondary),
            ]
            .spacing(2),
        );
        lb_section = lb_section.push(range_row);
        if let Some(ref err) = self.lb_stats_error {
            lb_section = lb_section.push(text(err).size(12).color(c.danger));
        }
        if let Some(ref lb) = self.lb_stats {
            lb_section = lb_section.push(
                row![
                    stat_card("Cloud Listens", lb.total_listens.to_string()),
                    stat_card("Artists", lb.total_artists.to_string()),
                    stat_card("Releases", lb.total_releases.to_string()),
                    stat_card("Recordings", lb.total_tracks.to_string()),
                ]
                .spacing(12),
            );
            if !lb.top_tracks.is_empty() {
                let mut lb_tracks = Column::new().spacing(4).push(
                    text("ListenBrainz Top Recordings (Click to Play)")
                        .size(13)
                        .color(c.text_primary),
                );
                for (i, t) in lb.top_tracks.iter().take(6).enumerate() {
                    lb_tracks = lb_tracks.push(
                        button(
                            row![
                                uni_text(format!("{}. {} — {}", i + 1, t.title, t.artist))
                                    .size(12)
                                    .color(c.text_primary)
                                    .wrapping(Wrapping::None),
                                horizontal_space(),
                                text(format!("{}", t.listen_count))
                                    .size(11)
                                    .color(c.text_secondary),
                            ]
                            .spacing(8)
                            .align_y(Alignment::Center),
                        )
                        .width(Length::Fill)
                        .padding([4, 6])
                        .on_press(Message::PlayTrackDirect(t.to_playable_track()))
                        .style(ghost_button_style(c, false)),
                    );
                }
                lb_section = lb_section.push(lb_tracks);
            }
        } else if self.lb_stats_loading {
            lb_section = lb_section.push(
                text("Loading ListenBrainz profile & stats...")
                    .size(13)
                    .color(c.text_secondary),
            );
        }
        container(lb_section)
            .padding(16)
            .width(Length::Fill)
            .style(panel_style(c, c.surface_raised, 14.0))
            .into()
    }

    fn view_podcasts(&self, c: UiColors) -> Element<'_, Message> {
        let mut col = Column::new().spacing(14);
        col = col.push(text("Podcasts").size(26).color(c.text_primary));
        col = col.push(
            row![
                text_input("Paste podcast RSS feed URL...", &self.podcast_url_input)
                    .on_input(Message::PodcastUrlChanged)
                    .on_submit(Message::FetchPodcast)
                    .padding(10)
                    .style(input_style(c))
                    .width(Length::Fill),
                button(text("Subscribe").size(13))
                    .padding([10, 16])
                    .on_press(Message::FetchPodcast)
                    .style(pill_button_style(c, true)),
            ]
            .spacing(10),
        );
        if self.podcast_loading {
            col = col.push(text("Fetching RSS feed...").size(13).color(c.text_secondary));
        }
        for (feed_idx, feed) in self.podcast_feeds.iter().enumerate() {
            col = col.push(uni_text(&feed.title).size(18).color(c.text_primary));
            if let Some(q) = self.podcast_queues.get(feed_idx) {
                for (idx, t) in q.iter().enumerate() {
                    col = col.push(self.view_track_row(c, t, q, idx));
                }
            }
        }
        scrollable(col)
            .id(self.track_scroll_id.clone())
            .on_scroll(Message::TrackListScrolled)
            .style(scrollable_style(c))
            .into()
    }

    fn view_playlists(&self, c: UiColors) -> Element<'_, Message> {
        let mut col = Column::new().spacing(14);
        col = col.push(text("Playlists").size(26).color(c.text_primary));

        col = col.push(
            container(
                column![
                    text("Import Playlist from Link (Spotify / Apple Music / YouTube)")
                        .size(14)
                        .color(c.text_primary),
                    text("Public playlist URLs are parsed and matched against YouTube Music automatically.")
                        .size(12)
                        .color(c.text_secondary),
                    row![
                        text_input(
                            "https://open.spotify.com/playlist/... or Apple/YouTube URL",
                            &self.playlist_import_url
                        )
                        .on_input(Message::PlaylistImportUrlChanged)
                        .on_submit(Message::ImportPlaylistFromLink)
                        .padding(10)
                        .style(input_style(c))
                        .width(Length::Fill),
                        button(
                            text(if self.playlist_importing {
                                "Importing..."
                            } else {
                                "Import Playlist"
                            })
                            .size(13),
                        )
                        .padding([10, 16])
                        .on_press(Message::ImportPlaylistFromLink)
                        .style(pill_button_style(c, true)),
                    ]
                    .spacing(10),
                ]
                .spacing(8),
            )
            .padding(16)
            .style(panel_style(c, c.surface_raised, 14.0)),
        );

        if self.prefs.is_spotify_connected() {
            let mut sp_box = Column::new().spacing(8);
            sp_box = sp_box.push(
                row![
                    column![
                        text("Spotify Account Library (sp_dc)").size(14).color(c.text_primary),
                        text("Import private playlists and Liked Songs directly into RustWave.")
                            .size(12)
                            .color(c.text_secondary),
                    ]
                    .spacing(2)
                    .width(Length::Fill),
                    button(
                        text(if self.spotify_loading_playlists {
                            "Loading..."
                        } else {
                            "Refresh"
                        })
                        .size(12),
                    )
                    .padding([8, 12])
                    .on_press(Message::LoadSpotifyPlaylists)
                    .style(pill_button_style(c, false)),
                ]
                .align_y(Alignment::Center),
            );
            if self.spotify_playlists.is_empty() && !self.spotify_loading_playlists {
                sp_box = sp_box.push(
                    text("Click Refresh to load your Spotify playlists and Liked Songs.")
                        .size(12)
                        .color(c.text_tertiary),
                );
            } else {
                for sp in &self.spotify_playlists {
                    let subtitle = if sp.owner.is_empty() {
                        format!("{} tracks", sp.track_count)
                    } else {
                        format!("{} · {} tracks", sp.owner, sp.track_count)
                    };
                    sp_box = sp_box.push(
                        row![
                            column![
                                uni_text(&sp.name).size(13).color(c.text_primary),
                                uni_text(subtitle).size(11).color(c.text_secondary),
                            ]
                            .spacing(2)
                            .width(Length::Fill),
                            button(text("Import").size(12))
                                .padding([6, 12])
                                .on_press(Message::ImportSpotifyPlaylist(
                                    sp.id.clone(),
                                    sp.name.clone(),
                                ))
                                .style(pill_button_style(c, true)),
                        ]
                        .padding([4, 0])
                        .align_y(Alignment::Center),
                    );
                }
            }
            col = col.push(
                container(sp_box)
                    .padding(14)
                    .style(move |_| box_style(c.surface, c.outline, 8.0)),
            );
        } else {
            col = col.push(
                container(
                    row![
                        column![
                            text("Want private Spotify playlists & Liked Songs?").size(13).color(c.text_primary),
                            text("Connect your Spotify web sp_dc cookie in Settings -> Integrations.")
                                .size(11)
                                .color(c.text_secondary),
                        ]
                        .spacing(2)
                        .width(Length::Fill),
                        button(text("Connect Spotify (sp_dc)").size(12))
                            .padding([8, 12])
                            .on_press(Message::OpenSettingsSection(SettingsSection::Integrations))
                            .style(pill_button_style(c, false)),
                    ]
                    .align_y(Alignment::Center),
                )
                .padding(12)
                .style(move |_| box_style(c.surface, c.outline_soft, 8.0)),
            );
        }

        if self.prefs.is_listenbrainz_connected() {
            let mut lb_box = Column::new().spacing(8);
            lb_box = lb_box.push(
                row![
                    column![
                        text("ListenBrainz Playlists & Weekly Mixes")
                            .size(14)
                            .color(c.text_primary),
                        text("Import your Weekly Exploration, Weekly Jams, and personal ListenBrainz playlists.")
                            .size(12)
                            .color(c.text_secondary),
                    ]
                    .spacing(2)
                    .width(Length::Fill),
                    button(
                        text(if self.lb_loading_playlists {
                            "Loading..."
                        } else {
                            "Refresh"
                        })
                        .size(12),
                    )
                    .padding([8, 12])
                    .on_press(Message::LoadListenBrainzPlaylists)
                    .style(pill_button_style(c, false)),
                ]
                .align_y(Alignment::Center),
            );
            if self.lb_playlists.is_empty() && !self.lb_loading_playlists {
                lb_box = lb_box.push(
                    text("Click Refresh to load your ListenBrainz Created-For & saved playlists.")
                        .size(12)
                        .color(c.text_tertiary),
                );
            } else {
                for lp in &self.lb_playlists {
                    let sub = if !lp.annotation.is_empty() {
                        lp.annotation.clone()
                    } else if !lp.creator.is_empty() {
                        format!("{} · {} tracks", lp.creator, lp.track_count)
                    } else {
                        format!("{} tracks", lp.track_count)
                    };
                    lb_box = lb_box.push(
                        row![
                            column![
                                uni_text(&lp.title).size(13).color(c.text_primary),
                                uni_text(sub).size(11).color(c.text_secondary),
                            ]
                            .spacing(2)
                            .width(Length::Fill),
                            button(text("Import").size(12))
                                .padding([6, 12])
                                .on_press(Message::ImportListenBrainzPlaylist(
                                    lp.mbid.clone(),
                                    lp.title.clone(),
                                ))
                                .style(pill_button_style(c, true)),
                        ]
                        .padding([4, 0])
                        .align_y(Alignment::Center),
                    );
                }
            }
            col = col.push(
                container(lb_box)
                    .padding(14)
                    .style(move |_| box_style(c.surface, c.outline, 8.0)),
            );
        }

        col = col.push(
            row![
                text_input("New playlist name...", &self.new_playlist_title)
                    .on_input(Message::NewPlaylistTitleChanged)
                    .on_submit(Message::CreatePlaylist)
                    .padding(10)
                    .style(input_style(c))
                    .width(Length::Fill),
                button(text("Create Playlist").size(13))
                    .padding([10, 16])
                    .on_press(Message::CreatePlaylist)
                    .style(pill_button_style(c, true)),
            ]
            .spacing(10),
        );
        for pl in &self.playlists {
            let thumb = {
                let c = self.resolved_playlist_cover(pl);
                if !c.is_empty() {
                    c
                } else {
                    pl.tracks
                        .iter()
                        .map(|t| self.resolved_track_artwork(t))
                        .find(|u| !u.is_empty())
                        .unwrap_or("")
                }
            };
            col = col.push(
                row![
                    button(
                        row![
                            self.artwork_widget(c, thumb, 44.0),
                            column![
                                uni_text(&pl.title)
                                    .size(15)
                                    .font(FONT_MEDIUM)
                                    .color(c.text_primary),
                                uni_text(format!("{} · {} tracks", pl.subtitle, pl.tracks.len()))
                                    .size(12)
                                    .color(c.text_secondary),
                            ]
                            .spacing(3),
                            horizontal_space(),
                            row![
                                text("Open").size(12).color(c.text_tertiary),
                                ui_icon(IconKind::Forward, 13.0, c.text_tertiary),
                            ]
                            .spacing(4)
                            .align_y(Alignment::Center),
                        ]
                        .spacing(12)
                        .align_y(Alignment::Center),
                    )
                    .width(Length::Fill)
                    .padding(10)
                    .on_press(Message::OpenSavedPlaylist(pl.id))
                    .style(card_button_style(c)),
                    button(text("Photo").size(12))
                        .padding([10, 12])
                        .on_press(Message::PickPlaylistCover(pl.id))
                        .style(pill_button_style(c, false)),
                    button(text("Delete").size(12))
                        .padding([10, 12])
                        .on_press(Message::DeletePlaylist(pl.id))
                        .style(pill_button_style(c, false)),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );
        }
        scrollable(col)
            .id(self.track_scroll_id.clone())
            .on_scroll(Message::TrackListScrolled)
            .style(scrollable_style(c))
            .into()
    }

    fn view_library(&self, c: UiColors) -> Element<'_, Message> {
        let mut col = Column::new().spacing(14);
        col = col.push(
            row![
                column![
                    text("Library").size(28).font(FONT_BOLD).color(c.text_primary),
                    text("Downloaded playlists, saved collections & local music folders")
                        .size(12)
                        .color(c.text_secondary),
                ]
                .spacing(2),
                horizontal_space(),
                button(icon_label(
                    IconKind::Refresh,
                    "Rescan Folders",
                    13.0,
                    12.0,
                    c.text_primary,
                ))
                .padding([8, 14])
                .on_press(Message::ScanLocalLibrary)
                .style(pill_button_style(c, false)),
            ]
            .align_y(Alignment::Center),
        );

        let folder_card = |filter: LibraryFolderFilter,
                           title: &'static str,
                           sub: String,
                           icon: IconKind|
         -> Element<'_, Message> {
            let active = self.library_filter == filter;
            button(
                row![
                    container(ui_icon(icon, 18.0, if active { c.accent } else { c.text_secondary }))
                        .width(Length::Fixed(38.0))
                        .height(Length::Fixed(38.0))
                        .align_x(Alignment::Center)
                        .align_y(Alignment::Center)
                        .style(move |_| box_style(
                            if active {
                                Color { a: 0.16, ..c.accent }
                            } else {
                                c.surface_overlay
                            },
                            Color::TRANSPARENT,
                            10.0,
                        )),
                    column![
                        text(title)
                            .size(13)
                            .font(FONT_MEDIUM)
                            .color(if active { c.accent } else { c.text_primary }),
                        text(sub).size(11).color(c.text_secondary),
                    ]
                    .spacing(2),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            )
            .width(Length::FillPortion(1))
            .padding(12)
            .on_press(Message::SelectLibraryFilter(filter))
            .style(nav_button_style(c, active))
            .into()
        };

        col = col.push(
            row![
                folder_card(
                    LibraryFolderFilter::All,
                    "All Library",
                    format!(
                        "{} downloads · {} playlists",
                        self.downloaded_tracks.len(),
                        self.playlists.len()
                    ),
                    IconKind::Disc,
                ),
                folder_card(
                    LibraryFolderFilter::Downloaded,
                    "Downloaded Playlist",
                    format!("{} offline tracks", self.downloaded_queue.len()),
                    IconKind::Download,
                ),
                folder_card(
                    LibraryFolderFilter::ImportedPlaylists,
                    "Imported Playlists",
                    format!("{} collections", self.playlists.len()),
                    IconKind::QueueList,
                ),
                folder_card(
                    LibraryFolderFilter::LocalFiles,
                    "Local Folders",
                    format!("{} tracks", self.local_queue.len()),
                    IconKind::Folder,
                ),
            ]
            .spacing(10),
        );

        let show_playlists = matches!(
            self.library_filter,
            LibraryFolderFilter::All | LibraryFolderFilter::ImportedPlaylists
        );
        let show_downloads = matches!(
            self.library_filter,
            LibraryFolderFilter::All | LibraryFolderFilter::Downloaded
        );
        let show_local = matches!(
            self.library_filter,
            LibraryFolderFilter::All | LibraryFolderFilter::LocalFiles
        );

        if show_playlists {
            let mut pl_row = Row::new().spacing(12);
            if self.playlists.is_empty() {
                col = col.push(
                    container(
                        row![
                            text("No imported playlists yet.").size(13).color(c.text_secondary),
                            horizontal_space(),
                            button(text("Import Playlist").size(12))
                                .padding([6, 12])
                                .on_press(Message::Navigate(NavDestination::Playlists))
                                .style(pill_button_style(c, true)),
                        ]
                        .align_y(Alignment::Center),
                    )
                    .padding(12)
                    .style(panel_style(c, c.surface_raised, 12.0)),
                );
            } else {
                col = col.push(
                    row![
                        text("Imported & Saved Playlists")
                            .size(16)
                            .font(FONT_BOLD)
                            .color(c.text_primary),
                        horizontal_space(),
                        button(text("Import Link +").size(11))
                            .padding([5, 11])
                            .on_press(Message::Navigate(NavDestination::Playlists))
                            .style(chip_button_style(c, false)),
                    ]
                    .align_y(Alignment::Center),
                );
                for pl in &self.playlists {
                    let art = self.view_collection_mosaic(c, "", &pl.tracks, 124.0);
                    pl_row = pl_row.push(
                        button(
                            column![
                                art,
                                uni_text(&pl.title)
                                    .size(13)
                                    .font(FONT_MEDIUM)
                                    .color(c.text_primary)
                                    .wrapping(Wrapping::None),
                                uni_text(format!("{} tracks", pl.tracks.len()))
                                    .size(11)
                                    .color(c.text_secondary)
                                    .wrapping(Wrapping::None),
                            ]
                            .spacing(6)
                            .width(Length::Fixed(132.0))
                            .clip(true),
                        )
                        .padding(10)
                        .on_press(Message::OpenSavedPlaylist(pl.id))
                        .style(card_button_style(c)),
                    );
                }
                col = col.push(
                    scrollable(pl_row)
                        .direction(scrollable::Direction::Horizontal(Default::default()))
                        .style(scrollable_style(c)),
                );
            }
        }

        if show_local {
            col = col.push(
                row![
                    text_input(
                        "Add local music folder path (e.g. /home/user/Music)...",
                        &self.local_folder_input
                    )
                    .on_input(Message::LocalFolderInputChanged)
                    .on_submit(Message::AddLocalFolder)
                    .padding(10)
                    .style(input_style(c))
                    .width(Length::Fill),
                    button(text("Add Folder").size(13))
                        .padding([10, 16])
                        .on_press(Message::AddLocalFolder)
                        .style(pill_button_style(c, true)),
                ]
                .spacing(10),
            );
        }

        let active_queue = match self.library_filter {
            LibraryFolderFilter::Downloaded => &self.downloaded_queue,
            LibraryFolderFilter::LocalFiles => &self.local_queue,
            LibraryFolderFilter::ImportedPlaylists => {
                return col.height(Length::Fill).into();
            }
            LibraryFolderFilter::All => {
                if !self.downloaded_queue.is_empty() && self.local_queue.is_empty() {
                    &self.downloaded_queue
                } else {
                    &self.local_queue
                }
            }
        };

        if show_downloads && self.library_filter == LibraryFolderFilter::All && !self.downloaded_queue.is_empty() {
            col = col.push(
                row![
                    text(format!("Downloaded Playlist ({})", self.downloaded_queue.len()))
                        .size(16)
                        .font(FONT_BOLD)
                        .color(c.text_primary),
                    horizontal_space(),
                    button(icon_label(IconKind::Play, "Play Downloads", 12.0, 11.0, on_accent(c)))
                        .padding([6, 12])
                        .on_press(Message::PlayTrack(Arc::clone(&self.downloaded_queue), 0))
                        .style(pill_button_style(c, true)),
                ]
                .align_y(Alignment::Center),
            );
            for (idx, t) in self.downloaded_queue.iter().take(8).enumerate() {
                col = col.push(self.view_track_row(c, t, &self.downloaded_queue, idx));
            }
        }

        let section_title = match self.library_filter {
            LibraryFolderFilter::Downloaded => format!("Downloaded Playlist ({})", active_queue.len()),
            _ => format!("Local Files ({})", active_queue.len()),
        };
        if show_local || self.library_filter == LibraryFolderFilter::Downloaded {
            col = col.push(
                text(section_title)
                    .size(16)
                    .font(FONT_BOLD)
                    .color(c.text_primary),
            );
            col = col.push(self.view_track_list_scrollable(c, active_queue));
        }

        col.height(Length::Fill).into()
    }

    fn view_jam(&self, c: UiColors) -> Element<'_, Message> {
        let jam = &self.jam_snap;
        let active = jam.phase == JamPhase::Active;
        let busy = jam.phase == JamPhase::Connecting;

        let mut header_row = row![
            text("Jam · Listen Together").size(26).color(c.text_primary),
        ]
        .spacing(12)
        .align_y(Alignment::Center);
        if active {
            header_row = header_row.push(
                container(icon_label(IconKind::Dot, "LIVE SYNC", 9.0, 10.0, c.success))
                    .padding([4, 9])
                    .style(move |_| box_style(c.surface_raised, c.success, 6.0)),
            );
        } else if busy {
            header_row = header_row.push(
                container(text("CONNECTING...").size(10).color(c.warn))
                    .padding([4, 9])
                    .style(move |_| box_style(c.surface_raised, c.warn, 6.0)),
            );
            header_row = header_row.push(
                button(text("Cancel").size(11).color(c.text_secondary))
                    .padding([4, 10])
                    .on_press(Message::JamLeaveRoom)
                    .style(pill_button_style(c, false)),
            );
        }

        let subtitle = if active {
            "Playback, track switches, and seeks stay synchronized with everyone in the room."
        } else {
            "Listen together over live WebSocket rooms (wss://jam.clashgram.org/ws) or join an always-on station."
        };

        if !active {
            let mut entry = Column::new().spacing(14).width(Length::Fill).max_width(680.0);
            if jam.phase == JamPhase::Error && !jam.error.is_empty() {
                entry = entry.push(
                    container(
                        text(format!("Connection error: {}", jam.error))
                            .size(12)
                            .color(c.danger),
                    )
                    .padding(12)
                    .width(Length::Fill)
                    .style(move |_| box_style(c.surface_raised, c.danger, 8.0)),
                );
            }

            // Identity & Server Card
            entry = entry.push(
                container(
                    column![
                        text("Your Display Name & Relay Server").size(14).color(c.text_primary),
                        row![
                            text_input("Display name (required for public stations)...", &self.jam_name_input)
                                .on_input(Message::JamNameChanged)
                                .padding(9)
                                .style(input_style(c))
                                .width(Length::FillPortion(1)),
                            text_input("wss://jam.clashgram.org/ws", &self.jam_server_input)
                                .on_input(Message::JamServerChanged)
                                .padding(9)
                                .style(input_style(c))
                                .width(Length::FillPortion(1)),
                        ]
                        .spacing(10),
                    ]
                    .spacing(10),
                )
                .padding(16)
                .width(Length::Fill)
                .style(move |_| box_style(c.surface_raised, c.outline_soft, 10.0)),
            );

            // Always-on Radio Stations
            let mut st_col = Column::new().spacing(8);
            st_col = st_col.push(
                row![
                    column![
                        text("Always-On Stations").size(15).color(c.text_primary),
                        text("Open 24/7. First listener in becomes the station admin.")
                            .size(11)
                            .color(c.text_tertiary),
                    ]
                    .spacing(2)
                    .width(Length::Fill),
                    button(text("Refresh counts").size(11))
                        .padding([5, 10])
                        .on_press(Message::JamRefreshCounts)
                        .style(pill_button_style(c, false)),
                ]
                .align_y(Alignment::Center),
            );
            for st in JAM_STATIONS {
                let count = self.jam_room_counts.get(st.code).copied();
                let meta = match count {
                    Some(n) => format!("{n} listening · Code: {}", st.code),
                    None => format!("{} · Code: {}", st.blurb, st.code),
                };
                st_col = st_col.push(
                    container(
                        row![
                            column![
                                text(st.title).size(14).color(c.text_primary),
                                text(meta).size(12).color(c.text_secondary),
                            ]
                            .spacing(2)
                            .width(Length::Fill),
                            button(text(if busy { "..." } else { "Join Station" }).size(12))
                                .padding([7, 14])
                                .on_press(Message::JamJoinRoom(st.code.to_string()))
                                .style(pill_button_style(c, true)),
                        ]
                        .align_y(Alignment::Center)
                        .spacing(10),
                    )
                    .padding(10)
                    .width(Length::Fill)
                    .style(move |_| box_style(c.surface, c.outline_soft, 8.0)),
                );
            }
            entry = entry.push(
                container(st_col)
                    .padding(16)
                    .width(Length::Fill)
                    .style(move |_| box_style(c.surface_raised, c.outline_soft, 10.0)),
            );

            // Start a Private Room + Join by Code Row
            let create_card = container(
                column![
                    text("Start a Jam Room").size(15).color(c.text_primary),
                    text("Create a synced room and share the code with friends.")
                        .size(11)
                        .color(c.text_tertiary),
                    button(icon_label(
                        if self.jam_collaborative {
                            IconKind::CheckOn
                        } else {
                            IconKind::CheckOff
                        },
                        if self.jam_collaborative {
                            "Everyone controls playback (Collaborative)"
                        } else {
                            "Only host controls playback"
                        },
                        15.0,
                        12.0,
                        nav_fg(c, self.jam_collaborative),
                    ))
                    .padding([6, 10])
                    .on_press(Message::JamToggleCollaborative)
                    .style(nav_button_style(c, self.jam_collaborative)),
                    button(icon_label(
                        if self.jam_allow_browser {
                            IconKind::CheckOn
                        } else {
                            IconKind::CheckOff
                        },
                        if self.jam_allow_browser {
                            "Allow browser guests"
                        } else {
                            "App clients only"
                        },
                        15.0,
                        12.0,
                        nav_fg(c, self.jam_allow_browser),
                    ))
                    .padding([6, 10])
                    .on_press(Message::JamToggleAllowBrowser)
                    .style(nav_button_style(c, self.jam_allow_browser)),
                    button(text(if busy { "Connecting..." } else { "Create Room" }).size(13))
                        .padding([9, 16])
                        .on_press(Message::JamCreateRoom)
                        .style(pill_button_style(c, true)),
                ]
                .spacing(10),
            )
            .padding(16)
            .width(Length::FillPortion(1))
            .style(move |_| box_style(c.surface_raised, c.outline_soft, 10.0));

            let join_card = container(
                column![
                    text("Join a Room").size(15).color(c.text_primary),
                    text("Enter a room code or paste a Jam invite URL.")
                        .size(11)
                        .color(c.text_tertiary),
                    text_input("Room code (e.g. ABC123) or invite link...", &self.jam_room_code)
                        .on_input(Message::JamRoomInputChanged)
                        .on_submit(Message::JamJoinRoom(String::new()))
                        .padding(10)
                        .style(input_style(c))
                        .width(Length::Fill),
                    button(text(if busy { "Connecting..." } else { "Join Room" }).size(13))
                        .padding([9, 16])
                        .on_press(Message::JamJoinRoom(String::new()))
                        .style(pill_button_style(c, false)),
                ]
                .spacing(10),
            )
            .padding(16)
            .width(Length::FillPortion(1))
            .style(move |_| box_style(c.surface_raised, c.outline_soft, 10.0));

            entry = entry.push(row![create_card, join_card].spacing(14));

            return scrollable(
                column![
                    header_row,
                    text(subtitle).size(13).color(c.text_secondary),
                    entry,
                ]
                .spacing(12)
                .width(Length::Fill),
            )
            .style(scrollable_style(c))
            .into();
        }

        // ---- Active Room Two-Pane Workspace ----
        let mode_label = if jam.radio {
            if jam.station_auto {
                "Auto Radio Station"
            } else {
                "Admin Station Control"
            }
        } else if jam.room_mode == JAM_MODE_HOST_ONLY {
            "Host Controls Playback"
        } else {
            "Everyone Controls Playback"
        };

        let room_title = if !jam.room_name.is_empty() {
            format!("{} · {}", jam.room_name, jam.room_code)
        } else {
            format!("Room {}", jam.room_code)
        };

        let mut room_hdr_actions = row![
            button(text("Copy Invite Link").size(12))
                .padding([7, 14])
                .on_press(Message::JamCopyInvite)
                .style(pill_button_style(c, true)),
            button(text("Leave Room").size(12))
                .padding([7, 14])
                .on_press(Message::JamLeaveRoom)
                .style(pill_button_style(c, false)),
        ]
        .spacing(8);

        if jam.is_main_host() && !jam.radio {
            room_hdr_actions = room_hdr_actions.push(
                button(
                    text(if jam.web_guests {
                        "Browser Guests: ON"
                    } else {
                        "Browser Guests: OFF"
                    })
                    .size(11),
                )
                .padding([7, 12])
                .on_press(Message::JamToggleWebGuests)
                .style(pill_button_style(c, jam.web_guests)),
            );
        }

        let room_card = container(
            column![
                row![
                    column![
                        uni_text(room_title).size(18).color(c.text_primary),
                        uni_text(format!("{} · You: {}", mode_label, jam.display_name))
                            .size(12)
                            .color(c.text_secondary),
                    ]
                    .spacing(3)
                    .width(Length::Fill),
                    container(text(jam.room_code.as_str()).size(13).color(c.accent))
                        .padding([5, 10])
                        .style(move |_| box_style(c.surface, c.accent, 6.0)),
                ]
                .align_y(Alignment::Center),
                room_hdr_actions,
            ]
            .spacing(12),
        )
        .padding(14)
        .width(Length::Fill)
        .style(move |_| box_style(c.surface_raised, c.outline_soft, 10.0));

        // Room Now Playing
        let np_body: Element<'_, Message> = if let Some(tr) = &jam.track {
            row![
                self.artwork_widget(
                    c,
                    tr.artwork_url.as_deref().unwrap_or(""),
                    56.0,
                ),
                column![
                    uni_text(&tr.title).size(14).color(c.text_primary),
                    uni_text(&tr.artist).size(12).color(c.text_secondary),
                    text(if jam.is_playing { "Playing live" } else { "Paused" })
                        .size(11)
                        .color(if jam.is_playing { c.success } else { c.text_tertiary }),
                ]
                .spacing(2)
                .width(Length::Fill),
            ]
            .spacing(12)
            .align_y(Alignment::Center)
            .into()
        } else {
            text("Nothing playing yet — play any song to start syncing everyone.")
                .size(12)
                .color(c.text_tertiary)
                .into()
        };
        let np_card = container(
            column![
                text("ROOM NOW PLAYING").size(10).color(c.text_tertiary),
                np_body,
            ]
            .spacing(8),
        )
        .padding(14)
        .width(Length::Fill)
        .style(move |_| box_style(c.surface_raised, c.outline_soft, 10.0));

        // Shared Queue
        let mut q_col = Column::new().spacing(6);
        if jam.queue.is_empty() {
            q_col = q_col.push(text("No upcoming tracks shared.").size(12).color(c.text_tertiary));
        } else {
            for (idx, qt) in jam.queue.iter().take(5).enumerate() {
                q_col = q_col.push(
                    uni_text(format!("{}. {} — {}", idx + 1, qt.title, qt.artist))
                        .size(12)
                        .color(c.text_secondary),
                );
            }
        }
        let queue_card = container(
            column![
                text(if jam.is_main_host() {
                    "UP NEXT · YOUR QUEUE IS SHARED"
                } else {
                    "UP NEXT IN ROOM"
                })
                .size(10)
                .color(c.text_tertiary),
                q_col,
            ]
            .spacing(8),
        )
        .padding(14)
        .width(Length::Fill)
        .style(move |_| box_style(c.surface_raised, c.outline_soft, 10.0));

        // Participants Roster
        let mut ppl_col = Column::new().spacing(6);
        for p in &jam.people {
            let is_me = p.user_id == jam.user_id;
            let role_tag = if p.is_host && !p.is_co_host {
                "HOST"
            } else if p.is_co_host {
                "CO-HOST"
            } else if p.is_web {
                "WEB"
            } else {
                ""
            };
            let mut prow = row![
                text(if is_me {
                    format!("{} (You)", p.name)
                } else {
                    p.name.clone()
                })
                .size(12)
                .color(c.text_primary)
                .width(Length::Fill),
            ]
            .spacing(6)
            .align_y(Alignment::Center);

            if !role_tag.is_empty() {
                prow = prow.push(
                    container(text(role_tag).size(9).color(c.accent))
                        .padding([2, 6])
                        .style(move |_| box_style(c.surface, c.accent, 4.0)),
                );
            }
            if jam.is_main_host() && !is_me && !p.is_web {
                if jam.radio {
                    prow = prow.push(
                        button(text("Make Admin").size(10))
                            .padding([3, 7])
                            .on_press(Message::JamTransferAdmin(p.user_id.clone()))
                            .style(pill_button_style(c, false)),
                    );
                } else if p.is_co_host {
                    prow = prow.push(
                        button(text("Revoke Co-Host").size(10))
                            .padding([3, 7])
                            .on_press(Message::JamRevokeHost(p.user_id.clone()))
                            .style(pill_button_style(c, false)),
                    );
                } else {
                    prow = prow.push(
                        button(text("Co-Host").size(10))
                            .padding([3, 7])
                            .on_press(Message::JamGrantHost(p.user_id.clone()))
                            .style(pill_button_style(c, false)),
                    );
                }
            }
            ppl_col = ppl_col.push(prow);
        }
        let people_card = container(
            column![
                text(format!("PARTICIPANTS ({})", jam.people.len()))
                    .size(10)
                    .color(c.text_tertiary),
                ppl_col,
            ]
            .spacing(8),
        )
        .padding(14)
        .width(Length::Fill)
        .style(move |_| box_style(c.surface_raised, c.outline_soft, 10.0));

        let left_col = scrollable(
            column![room_card, np_card, queue_card, people_card].spacing(12),
        )
        .style(scrollable_style(c));

        // Right Column: Live Room Chat
        let mut chat_list = Column::new().spacing(8).width(Length::Fill);
        if jam.chat.is_empty() {
            chat_list = chat_list.push(
                text("No messages yet. Say hi!")
                    .size(12)
                    .color(c.text_tertiary),
            );
        } else {
            for msg in &jam.chat {
                let mine = msg.user_id == jam.user_id;
                let mut msg_col = Column::new().spacing(3);
                msg_col = msg_col.push(
                    row![
                        uni_text(&msg.user_name)
                            .size(11)
                            .color(if mine || msg.is_host { c.accent } else { c.text_secondary }),
                        if msg.is_host {
                            text(" · Host").size(10).color(c.success)
                        } else {
                            text("").size(10)
                        },
                        horizontal_space(),
                        button(text("Reply").size(10))
                            .padding([2, 6])
                            .on_press(Message::JamSetReply(Some((
                                msg.id.clone(),
                                msg.user_name.clone(),
                                msg.text.clone(),
                            ))))
                            .style(nav_button_style(c, false)),
                    ]
                    .align_y(Alignment::Center),
                );
                if let Some(rep) = &msg.reply_to {
                    msg_col = msg_col.push(
                        container(icon_label(
                            IconKind::Forward,
                            format!("{}: {}", rep.user_name, rep.text),
                            11.0,
                            11.0,
                            c.text_tertiary,
                        ))
                        .padding([3, 7])
                        .style(move |_| box_style(c.surface, c.outline_soft, 5.0)),
                    );
                }
                msg_col = msg_col.push(uni_text(&msg.text).size(13).color(c.text_primary));
                chat_list = chat_list.push(
                    container(msg_col)
                        .padding(9)
                        .width(Length::Fill)
                        .style(move |_| box_style(c.surface, c.outline_soft, 8.0)),
                );
            }
        }

        let mut chat_card_col = column![
            row![
                text("ROOM CHAT").size(10).color(c.text_tertiary),
                horizontal_space(),
                text(format!("{} messages", jam.chat.len()))
                    .size(10)
                    .color(c.text_tertiary),
            ],
            container(scrollable(chat_list).style(scrollable_style(c)))
                .height(Length::Fill)
                .width(Length::Fill),
        ]
        .spacing(8)
        .height(Length::Fill);

        if let Some((_, ref ruser, ref rtext)) = self.jam_reply_to {
            chat_card_col = chat_card_col.push(
                container(
                    row![
                        text(format!("Replying to {ruser}: {rtext}"))
                            .size(11)
                            .color(c.text_secondary)
                            .width(Length::Fill),
                        button(ui_icon(IconKind::Close, 11.0, c.text_primary))
                            .padding([3, 7])
                            .on_press(Message::JamSetReply(None))
                            .style(pill_button_style(c, false)),
                    ]
                    .align_y(Alignment::Center),
                )
                .padding([5, 8])
                .width(Length::Fill)
                .style(move |_| box_style(c.surface, c.accent, 6.0)),
            );
        }

        chat_card_col = chat_card_col.push(
            row![
                text_input("Message the room...", &self.jam_chat_input)
                    .on_input(Message::JamChatInputChanged)
                    .on_submit(Message::JamSendChat)
                    .padding(9)
                    .style(input_style(c))
                    .width(Length::Fill),
                button(text("Send").size(12))
                    .padding([9, 14])
                    .on_press(Message::JamSendChat)
                    .style(pill_button_style(c, true)),
            ]
            .spacing(8),
        );

        let right_chat = container(chat_card_col)
            .padding(14)
            .width(Length::FillPortion(1))
            .height(Length::Fill)
            .style(move |_| box_style(c.surface_raised, c.outline_soft, 10.0));

        let mut main_col = column![
            header_row,
            text(subtitle).size(13).color(c.text_secondary),
        ]
        .spacing(10)
        .height(Length::Fill);

        if !jam.notice.is_empty() {
            main_col = main_col.push(
                container(
                    row![
                        text(&jam.notice).size(12).color(c.warn).width(Length::Fill),
                        button(ui_icon(IconKind::Close, 11.0, c.text_primary))
                            .padding([3, 7])
                            .on_press(Message::JamClearNotice)
                            .style(pill_button_style(c, false)),
                    ]
                    .align_y(Alignment::Center),
                )
                .padding([6, 10])
                .width(Length::Fill)
                .style(move |_| box_style(c.surface_raised, c.warn, 8.0)),
            );
        }

        main_col = main_col.push(
            row![
                container(left_col).width(Length::FillPortion(1)).height(Length::Fill),
                right_chat,
            ]
            .spacing(14)
            .height(Length::Fill),
        );

        main_col.into()
    }

    fn view_liked_songs(&self, c: UiColors) -> Element<'_, Message> {
        let mut col = Column::new().spacing(14);
        let header_card = container(
            row![
                container(
                    ui_icon(IconKind::HeartFilled, 34.0, on_accent(c)),
                )
                .width(Length::Fixed(76.0))
                .height(Length::Fixed(76.0))
                .align_x(Alignment::Center)
                .align_y(Alignment::Center)
                .style(move |_| box_style(c.accent, Color::TRANSPARENT, 14.0)),
                column![
                    text("COLLECTION").size(10).color(c.text_tertiary),
                    text("Liked Songs").size(28).color(c.text_primary),
                    text(format!("{} saved track(s)", self.liked_tracks.len()))
                        .size(13)
                        .color(c.text_secondary),
                ]
                .spacing(4)
                .width(Length::Fill),
                if !self.liked_queue.is_empty() {
                    row![
                        button(icon_label(
                            IconKind::Play,
                            "Play All",
                            14.0,
                            13.0,
                            pill_fg(c, true),
                        ))
                            .padding([10, 18])
                            .style(pill_button_style(c, true))
                            .on_press(Message::PlayTrack(
                                Arc::clone(&self.liked_queue),
                                0,
                            )),
                    ]
                } else {
                    row![]
                },
            ]
            .spacing(16)
            .align_y(Alignment::Center),
        )
        .padding(18)
        .width(Length::Fill)
        .style(panel_style(c, c.surface_raised, 14.0));

        col = col.push(header_card);
        if self.liked_queue.is_empty() {
            col = col.push(
                container(
                    column![
                        text("No liked songs yet").size(16).color(c.text_primary),
                        text("Click the heart icon on any song, in the player dock, or in the right-click menu to save tracks here.")
                            .size(13)
                            .color(c.text_secondary),
                    ]
                    .spacing(6),
                )
                .padding(18)
                .width(Length::Fill)
                .style(panel_style(c, c.surface_raised, 12.0)),
            );
            return scrollable(col).style(scrollable_style(c)).into();
        }
        col = col.push(self.view_track_list_scrollable(c, &self.liked_queue));
        col.height(Length::Fill).into()
    }

    fn view_now_playing(&self, c: UiColors) -> Element<'_, Message> {
        let Some(track) = &self.snap.current else {
            return container(
                column![
                    ui_icon(IconKind::MusicNote, 36.0, c.text_tertiary),
                    text("Nothing Playing").size(24).font(FONT_BOLD).color(c.text_primary),
                    text("Pick a song from Home, Search, or your Liked Songs.")
                        .size(14)
                        .color(c.text_secondary),
                ]
                .spacing(10)
                .align_x(Alignment::Center),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::Center)
            .align_y(Alignment::Center)
            .into();
        };

        let split = self.prefs.lw_now_playing_split.clamp(0.28, 0.72);
        let left_pct = (split * 100.0).round() as u16;
        let right_pct = (100u16).saturating_sub(left_pct).max(20);
        let liked = self.is_liked(track);
        let show_lyrics = self.prefs.lw_now_playing_lyrics_visible;
        let track_art = self.resolved_track_artwork(track);
        let cover_tint = self.tint_for_url(c, track_art);
        let stage_tint = if c.is_light {
            cover_tint
        } else {
            Color::from_rgb(
                cover_tint.r.min(0.56),
                cover_tint.g.min(0.56),
                cover_tint.b.min(0.56),
            )
        };
        let stage_bg = lerp_color(
            c.bg_deep,
            stage_tint,
            if c.is_light { 0.14 } else { 0.24 },
        );

        let top_controls: Element<'_, Message> = if self.window_fullscreen {
            row![
                with_shortcut_tip(
                    c,
                    button(ui_icon(IconKind::Back, 16.0, c.text_primary))
                        .width(Length::Fixed(34.0))
                        .height(Length::Fixed(34.0))
                        .on_press(Message::ToggleWindowFullscreen)
                        .style(chip_button_style(c, false)),
                    "Exit Fullscreen (F11 / Esc)",
                    tooltip::Position::Bottom,
                ),
                horizontal_space(),
                with_shortcut_tip(
                    c,
                    button(ui_icon(
                        IconKind::MoreDots,
                        15.0,
                        if self.now_playing_menu_open { c.accent } else { c.text_primary },
                    ))
                    .padding([7, 9])
                    .on_press(Message::ToggleNowPlayingMenu)
                    .style(chip_button_style(c, self.now_playing_menu_open)),
                    "Now Playing Options",
                    tooltip::Position::Bottom,
                ),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .into()
        } else {
            row![
                with_shortcut_tip(
                    c,
                    button(icon_label(IconKind::Back, "Back", 13.0, 12.0, c.text_primary))
                        .padding([6, 12])
                        .on_press(Message::NavBack)
                        .style(ghost_button_style(c, false)),
                    "Back (Esc / Alt+Left)",
                    tooltip::Position::Bottom,
                ),
                container(
                    text(format!(
                        "{} · {}",
                        self.snap.quality_badge,
                        self.snap.bit_perfect_status.label()
                    ))
                    .size(11)
                    .color(c.text_secondary),
                )
                .padding([4, 10])
                .style(panel_style(c, c.surface_raised, 999.0)),
                horizontal_space(),
                with_shortcut_tip(
                    c,
                    button(ui_icon(
                        IconKind::Expand,
                        15.0,
                        if self.window_fullscreen { c.accent } else { c.text_primary },
                    ))
                    .padding([7, 9])
                    .on_press(Message::ToggleWindowFullscreen)
                    .style(chip_button_style(c, self.window_fullscreen)),
                    "Fullscreen Window",
                    tooltip::Position::Bottom,
                ),
                with_shortcut_tip(
                    c,
                    button(ui_icon(
                        IconKind::MoreDots,
                        15.0,
                        if self.now_playing_menu_open { c.accent } else { c.text_primary },
                    ))
                    .padding([7, 9])
                    .on_press(Message::ToggleNowPlayingMenu)
                    .style(chip_button_style(c, self.now_playing_menu_open)),
                    "Now Playing Options",
                    tooltip::Position::Bottom,
                ),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .into()
        };

        let mut meta_left = column![
            uni_text(&track.title)
                .size(25)
                .font(FONT_BOLD)
                .color(c.text_primary),
            with_shortcut_tip(
                c,
                button(
                    uni_text(&track.artist)
                        .size(15)
                        .font(FONT_MEDIUM)
                        .color(c.text_secondary),
                )
                .padding([2, 0])
                .on_press(Message::GoToArtistOfTrack(track.clone()))
                .style(ghost_button_style(c, false)),
                "Open Artist Page",
                tooltip::Position::Top,
            ),
        ]
        .spacing(4)
        .width(Length::Fill);
        if !track.album.is_empty() {
            meta_left = meta_left.push(with_shortcut_tip(
                c,
                button(uni_text(&track.album).size(12).color(c.text_tertiary))
                    .padding([1, 0])
                    .on_press(Message::GoToAlbumOfTrack(track.clone()))
                    .style(ghost_button_style(c, false)),
                "Open Album Page",
                tooltip::Position::Bottom,
            ));
        }

        let like_btn = with_shortcut_tip(
            c,
            button(ui_icon(
                if liked {
                    IconKind::HeartFilled
                } else {
                    IconKind::HeartOutline
                },
                22.0,
                if liked { c.accent } else { c.text_secondary },
            ))
            .padding([8, 10])
            .on_press(Message::ToggleLike(track.clone()))
            .style(ghost_button_style(c, liked)),
            "Like / Unlike (L)",
            tooltip::Position::Top,
        );

        let stage_body: Element<'_, Message> = match self.prefs.lw_now_playing_style {
            NowPlayingStyle::FullBleed => {
                let hero_handle = self.resolved_artwork_handle(track_art, 512.0);
                let bleed_art: Element<'_, Message> = if let Some(handle) = hero_handle {
                    iced_image(handle.clone())
                        .content_fit(iced::ContentFit::Cover)
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .into()
                } else {
                    container(ui_icon(IconKind::MusicNote, 64.0, c.text_tertiary))
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .align_x(Alignment::Center)
                        .align_y(Alignment::Center)
                        .style(move |_| box_style(stage_bg, Color::TRANSPARENT, 0.0))
                        .into()
                };

                let edge_fade = Canvas::new(FullBleedEdgeFadeCanvas {
                    bg: stage_bg,
                    fade_right: show_lyrics,
                })
                .width(Length::Fill)
                .height(Length::Fill);

                let cover_layer: Element<'_, Message> = if show_lyrics {
                    row![
                        container(stack![bleed_art, edge_fade])
                            .width(Length::FillPortion(46))
                            .height(Length::Fill),
                        Space::with_width(Length::FillPortion(54)),
                    ]
                    .height(Length::Fill)
                    .into()
                } else {
                    container(stack![bleed_art, edge_fade])
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .into()
                };

                let floating_meta = container(
                    column![
                        vertical_space(),
                        row![meta_left, like_btn]
                            .spacing(12)
                            .align_y(Alignment::Center),
                        row![
                            button(
                                text(format!("{} · {}", self.snap.stream_codec, self.snap.quality_badge))
                                    .size(11)
                                    .color(c.text_secondary),
                            )
                            .padding([4, 10])
                            .on_press(Message::ToggleFormatDetails)
                            .style(chip_button_style(c, self.right_panel == RightPanelKind::FormatDetails)),
                            button(text("Equalizer").size(11))
                                .padding([4, 10])
                                .on_press(Message::ToggleEqualizer)
                                .style(chip_button_style(c, self.right_panel == RightPanelKind::Equalizer)),
                        ]
                        .spacing(8),
                    ]
                    .spacing(10),
                )
                .width(Length::Fill)
                .height(Length::Fill)
                .padding([24, 28]);

                let content_row: Element<'_, Message> = if show_lyrics {
                    row![
                        container(floating_meta)
                            .width(Length::FillPortion(44))
                            .height(Length::Fill),
                        container(self.view_fullscreen_lyrics_stage(c, true, true, stage_bg))
                            .width(Length::FillPortion(56))
                            .height(Length::Fill)
                            .padding(Padding {
                                top: if self.window_fullscreen { 44.0 } else { 54.0 },
                                right: 32.0,
                                bottom: 18.0,
                                left: 16.0,
                            }),
                    ]
                    .spacing(0)
                    .height(Length::Fill)
                    .into()
                } else {
                    container(floating_meta)
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .into()
                };

                let floating_top = container(top_controls)
                    .width(Length::Fill)
                    .padding([14, 18]);

                let backdrop = container(Space::new(Length::Fill, Length::Fill))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(move |_| box_style(stage_bg, Color::TRANSPARENT, 0.0));

                container(stack![backdrop, cover_layer, content_row, floating_top])
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(move |_| box_style(stage_bg, Color::TRANSPARENT, 0.0))
                    .into()
            }
            NowPlayingStyle::Minimal => {
                let art_box = container(
                    button(
                        container(self.artwork_widget(c, track_art, 250.0))
                            .padding(4)
                            .style(art_frame_style(c, 16.0)),
                    )
                    .padding(0)
                    .on_press(Message::GoToAlbumOfTrack(track.clone()))
                    .style(ghost_button_style(c, false)),
                )
                .align_x(Alignment::Center)
                .align_y(Alignment::Center);

                let minimal_left = column![
                    vertical_space(),
                    art_box,
                    row![meta_left, like_btn]
                        .spacing(10)
                        .align_y(Alignment::Center)
                        .width(Length::Fixed(300.0)),
                    vertical_space(),
                ]
                .spacing(16)
                .align_x(Alignment::Center)
                .height(Length::Fill);

                let main_row = if show_lyrics {
                    row![
                        container(minimal_left)
                            .width(Length::FillPortion(44))
                            .height(Length::Fill)
                            .align_x(Alignment::Center),
                        container(self.view_fullscreen_lyrics_stage(c, true, true, c.bg))
                            .width(Length::FillPortion(56))
                            .height(Length::Fill)
                            .padding([10, 20]),
                    ]
                    .spacing(18)
                    .height(Length::Fill)
                } else {
                    row![
                        container(minimal_left)
                            .width(Length::Fill)
                            .height(Length::Fill)
                            .align_x(Alignment::Center),
                    ]
                    .height(Length::Fill)
                };

                container(
                    column![top_controls, main_row]
                        .spacing(12)
                        .height(Length::Fill),
                )
                .width(Length::Fill)
                .height(Length::Fill)
                .padding([14, 18])
                .into()
            }
            NowPlayingStyle::Immersive => {
                let art_card = container(
                    button(
                        container(self.artwork_widget(c, track_art, 320.0))
                            .padding(6)
                            .style(art_frame_style(c, 16.0)),
                    )
                    .padding(0)
                    .on_press(Message::GoToAlbumOfTrack(track.clone()))
                    .style(ghost_button_style(c, false)),
                )
                .align_x(Alignment::Center)
                .align_y(Alignment::Center);

                let left = column![
                    vertical_space(),
                    art_card,
                    row![meta_left, like_btn]
                        .spacing(10)
                        .align_y(Alignment::Center)
                        .width(Length::Fixed(332.0)),
                    row![
                        button(
                            text(format!("{} · {}", self.snap.stream_codec, self.snap.quality_badge))
                                .size(11)
                                .color(if self.right_panel == RightPanelKind::FormatDetails {
                                    c.accent
                                } else {
                                    c.text_secondary
                                }),
                        )
                        .padding([5, 11])
                        .on_press(Message::ToggleFormatDetails)
                        .style(chip_button_style(c, self.right_panel == RightPanelKind::FormatDetails)),
                        with_shortcut_tip(
                            c,
                            button(text("Equalizer").size(11))
                                .padding([5, 11])
                                .on_press(Message::ToggleEqualizer)
                                .style(chip_button_style(c, self.right_panel == RightPanelKind::Equalizer)),
                            "Toggle Equalizer (E)",
                            tooltip::Position::Top,
                        ),
                    ]
                    .spacing(8)
                    .width(Length::Fixed(332.0)),
                    container(
                        Canvas::new(AudioVisualizerCanvas {
                            vu_level: self.snap.vu_level,
                            phase: self.anim_phase,
                            is_playing: self.snap.is_playing,
                            accent: c.accent,
                            accent_dim: c.surface_overlay,
                        })
                        .width(Length::Fixed(320.0))
                        .height(Length::Fixed(42.0)),
                    )
                    .padding([6, 6])
                    .style(panel_style(c, c.surface_raised, 12.0)),
                    vertical_space(),
                ]
                .spacing(12)
                .align_x(Alignment::Center)
                .width(if show_lyrics {
                    Length::FillPortion(left_pct)
                } else {
                    Length::Fill
                })
                .height(Length::Fill);

                let body = if show_lyrics {
                    let resizing_np = self.resizing == Some(ResizeTarget::NowPlayingSplit);
                    let split_handle = mouse_area(
                        container(Space::new(Length::Fill, Length::Fill))
                            .width(Length::Fixed(5.0))
                            .height(Length::Fill)
                            .style(resize_handle_style(c, resizing_np)),
                    )
                    .on_press(Message::StartResize(ResizeTarget::NowPlayingSplit))
                    .interaction(iced::mouse::Interaction::ResizingHorizontally);

                    let right = container(self.view_fullscreen_lyrics_stage(c, false, false, c.surface))
                        .width(Length::FillPortion(right_pct))
                        .height(Length::Fill)
                        .padding([14, 18])
                        .style(panel_style(c, c.surface, 16.0));

                    row![left, split_handle, right]
                        .spacing(14)
                        .height(Length::Fill)
                } else {
                    row![left].height(Length::Fill)
                };

                container(
                    column![top_controls, body]
                        .spacing(12)
                        .height(Length::Fill),
                )
                .width(Length::Fill)
                .height(Length::Fill)
                .padding([14, 18])
                .style(ambient_stage_style(c))
                .into()
            }
        };

        if self.now_playing_menu_open {
            stack![stage_body, self.view_now_playing_menu(c)].into()
        } else {
            stage_body
        }
    }

    fn view_now_playing_menu(&self, c: UiColors) -> Element<'_, Message> {
        let offset_secs = self.prefs.lw_lyrics_offset_ms as f32 / 1000.0;
        let text_size_label = if self.prefs.lw_lyrics_font_scale < 0.92 {
            "Compact"
        } else if self.prefs.lw_lyrics_font_scale > 1.10 {
            "Large"
        } else {
            "Medium"
        };
        let source_label = self
            .lyrics
            .as_ref()
            .filter(|l| !l.source.is_empty())
            .map(|l| l.source.as_str())
            .unwrap_or("Auto Race");

        let menu_toggle_row = |label: &'static str, active: bool, val: &'static str, msg: Message| -> Element<'_, Message> {
            button(
                row![
                    text(label).size(12).color(c.text_primary),
                    horizontal_space(),
                    text(val)
                        .size(12)
                        .color(if active { c.accent } else { c.text_tertiary }),
                ]
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([7, 10])
            .on_press(msg)
            .style(ghost_button_style(c, false))
            .into()
        };

        let mut style_pills = row![].spacing(6);
        for (st, lbl) in [
            (NowPlayingStyle::FullBleed, "Full Bleed"),
            (NowPlayingStyle::Minimal, "Minimal"),
            (NowPlayingStyle::Immersive, "Immersive"),
        ] {
            let active = self.prefs.lw_now_playing_style == st;
            style_pills = style_pills.push(
                button(text(lbl).size(11))
                    .width(Length::FillPortion(1))
                    .padding([6, 8])
                    .on_press(Message::SelectNowPlayingStyle(st))
                    .style(pill_button_style(c, active)),
            );
        }

        let card = container(
            column![
                row![
                    text("Lyrics offset").size(12).color(c.text_primary),
                    horizontal_space(),
                    button(text("-").size(12))
                        .padding([2, 8])
                        .on_press(Message::AdjustLyricsOffsetMs(-200))
                        .style(chip_button_style(c, false)),
                    text(format!("{offset_secs:+.1}s"))
                        .size(11)
                        .color(c.text_secondary),
                    button(text("+").size(12))
                        .padding([2, 8])
                        .on_press(Message::AdjustLyricsOffsetMs(200))
                        .style(chip_button_style(c, false)),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
                row![
                    text("Lyrics source").size(12).color(c.text_primary),
                    horizontal_space(),
                    pick_list(
                        LyricsProviderId::ALL,
                        Some(self.lyrics_preferred),
                        Message::SelectLyricsProvider,
                    )
                    .width(Length::Fixed(135.0))
                    .padding([4, 8])
                    .text_size(11)
                    .style(pick_list_style(c))
                    .menu_style(menu_style(c)),
                ]
                .align_y(Alignment::Center),
                text(format!("Active: {source_label}"))
                    .size(10)
                    .color(c.text_tertiary),
                menu_toggle_row(
                    "Romanisation",
                    self.prefs.lw_romanize_lyrics,
                    if self.prefs.lw_romanize_lyrics { "On" } else { "Off" },
                    Message::ToggleRomanizeLyrics,
                ),
                menu_toggle_row(
                    "Active char glow",
                    self.prefs.lw_lyrics_glow,
                    if self.prefs.lw_lyrics_glow { "On" } else { "Off" },
                    Message::ToggleLyricsGlow,
                ),
                menu_toggle_row(
                    "Text size",
                    true,
                    text_size_label,
                    Message::CycleLyricsTextSize,
                ),
                menu_toggle_row(
                    "Lyrics",
                    self.prefs.lw_now_playing_lyrics_visible,
                    if self.prefs.lw_now_playing_lyrics_visible { "Visible" } else { "Hidden" },
                    Message::ToggleNowPlayingLyricsVisible,
                ),
                menu_toggle_row(
                    "UI animations",
                    self.prefs.lw_animations_enabled,
                    if self.prefs.lw_animations_enabled { "On" } else { "Off" },
                    Message::ToggleAnimationsEnabled,
                ),
                menu_toggle_row(
                    "Fullscreen",
                    self.window_fullscreen,
                    if self.window_fullscreen { "On" } else { "Off" },
                    Message::ToggleWindowFullscreen,
                ),
                container(Space::with_height(1))
                    .width(Length::Fill)
                    .style(move |_| box_style(Color { a: 0.22, ..c.outline_soft }, Color::TRANSPARENT, 0.0)),
                text("NOW PLAYING STYLE").size(10).font(FONT_BOLD).color(c.text_tertiary),
                style_pills,
            ]
            .spacing(8),
        )
        .width(Length::Fixed(278.0))
        .padding(14)
        .style(modal_style(c, 14.0));

        let backdrop = mouse_area(
            container(
                column![
                    row![horizontal_space(), card],
                    vertical_space(),
                ],
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(Padding {
                top: 52.0,
                right: 18.0,
                bottom: 0.0,
                left: 0.0,
            }),
        )
        .on_press(Message::CloseNowPlayingMenu);

        backdrop.into()
    }

    fn view_fullscreen_lyrics_stage(
        &self,
        c: UiColors,
        minimal_chrome: bool,
        left_aligned: bool,
        fade_surface: Color,
    ) -> Element<'_, Message> {
        let source_label = self
            .lyrics
            .as_ref()
            .filter(|l| !l.source.is_empty())
            .map(|l| l.source.as_str())
            .unwrap_or("Auto Race");

        let sync_tag = match &self.lyrics {
            Some(l)
                if l.is_word_synced
                    && self.prefs.lw_word_by_word_lyrics
                    && self.prefs.lw_char_by_char_lyrics =>
            {
                "CHAR-SYNC"
            }
            Some(l) if l.is_word_synced && self.prefs.lw_word_by_word_lyrics => "WORD-SYNC",
            Some(l) if l.is_synced => "LINE-SYNC",
            Some(_) => "PLAIN",
            None => "RACE",
        };

        let provider_picker = pick_list(
            LyricsProviderId::ALL,
            Some(self.lyrics_preferred),
            Message::SelectLyricsProvider,
        )
        .width(Length::Fixed(155.0))
        .padding([5, 10])
        .text_size(12)
        .style(pick_list_style(c))
        .menu_style(menu_style(c));

        let is_synced = self.lyrics.as_ref().map(|l| l.is_synced).unwrap_or(false);
        let mut hdr = row![
            text("Synced Lyrics").size(16).font(FONT_BOLD).color(c.text_primary),
            container(text(sync_tag).size(9).font(FONT_BOLD).color(c.accent))
                .padding([3, 8])
                .style(move |_| box_style(
                    Color { a: 0.14, ..c.accent },
                    Color::TRANSPARENT,
                    999.0,
                )),
            provider_picker,
            container(text(source_label).size(10).color(c.success))
                .padding([4, 9])
                .style(panel_style(c, c.surface_raised, 999.0)),
            horizontal_space(),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        if is_synced && !self.lyrics_auto_follow {
            hdr = hdr.push(
                button(icon_label(
                    IconKind::Refresh,
                    "Return to current",
                    13.0,
                    11.0,
                    pill_fg(c, true),
                ))
                    .padding([5, 12])
                    .on_press(Message::ResyncLyrics)
                    .style(pill_button_style(c, true)),
            );
        }
        hdr = hdr.push(
            button(text("Try another").size(11))
                .padding([5, 10])
                .on_press(Message::RetryLyricsAnotherSource)
                .style(pill_button_style(c, false)),
        );

        let col_align = if left_aligned {
            Alignment::Start
        } else {
            Alignment::Center
        };
        let text_align = if left_aligned {
            iced::alignment::Horizontal::Left
        } else {
            iced::alignment::Horizontal::Center
        };

        let body: Element<'_, Message> = if self.lyrics_loading {
            container(
                column![
                    text("Finding synced lyrics...")
                        .size(20)
                        .font(FONT_BOLD)
                        .color(c.text_primary),
                    text("Racing 15 providers (LastWave, Apple Music, LRCLIB, lrc.red, BetterLyrics, LyricsPlus)")
                        .size(12)
                        .color(c.text_tertiary),
                ]
                .spacing(8)
                .align_x(Alignment::Center),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::Center)
            .align_y(Alignment::Center)
            .into()
        } else if let Some(lyr) = &self.lyrics {
            if lyr.is_instrumental {
                container(
                    column![
                        icon_label(IconKind::Lyrics, "Instrumental", 26.0, 26.0, c.text_primary),
                        text("Pure instrumental break — enjoy the mix")
                            .size(13)
                            .color(c.text_tertiary),
                    ]
                    .spacing(8)
                    .align_x(Alignment::Center),
                )
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Alignment::Center)
                .align_y(Alignment::Center)
                .into()
            } else if lyr.is_synced {
                let pos_ms = self.effective_lyrics_pos_ms();
                let active_line_idx = lyr.active_line_index(pos_ms);
                let active_time = active_line_idx
                    .and_then(|i| lyr.lines.get(i))
                    .map(|l| l.time_ms);
                let stanzas = &self.lyrics_stanzas;

                let mut active_group_idx: usize = 0;
                if let Some(at) = active_time {
                    let mut g_idx = 0usize;
                    for st in stanzas {
                        for grp in &st.groups {
                            if grp.lead_line.time_ms <= at {
                                active_group_idx = g_idx;
                            }
                            g_idx += 1;
                        }
                    }
                }

                let mut col = Column::new()
                    .spacing(12)
                    .width(Length::Fill)
                    .align_x(col_align);
                col = col.push(Space::with_height(self.lyrics_top_pad()));

                let mut flat_idx = 0usize;
                let mut prev_end_ms = 0_i64;
                let following = self.lyrics_auto_follow;

                for stanza in stanzas {
                    for group in &stanza.groups {
                        let line = &group.lead_line;
                        let is_break = flat_idx > 0 && (line.time_ms - prev_end_ms) > 4500;
                        if is_break {
                            let w0 = ((self.anim_phase * 1.4).sin() * 0.5 + 0.5).clamp(0.25, 0.90);
                            let w1 = ((self.anim_phase * 1.4 + 0.9).sin() * 0.5 + 0.5).clamp(0.25, 0.90);
                            let w2 = ((self.anim_phase * 1.4 + 1.8).sin() * 0.5 + 0.5).clamp(0.25, 0.90);
                            col = col.push(
                                container(
                                    row![
                                        text("♪").size(15).color(Color { a: 0.72, ..c.text_primary }),
                                        ui_icon(IconKind::Dot, 8.0, Color { a: w0, ..c.text_primary }),
                                        ui_icon(IconKind::Dot, 8.0, Color { a: w1, ..c.text_primary }),
                                        ui_icon(IconKind::Dot, 8.0, Color { a: w2, ..c.text_primary }),
                                    ]
                                    .spacing(7)
                                    .align_y(Alignment::Center),
                                )
                                .padding([6, 12])
                                .width(Length::Fill)
                                .align_x(col_align),
                            );
                        }

                        let has_active = active_line_idx.is_some();
                        let is_active = has_active && flat_idx == active_group_idx;
                        let is_past = has_active && flat_idx < active_group_idx;
                        let dist = if has_active {
                            (flat_idx as isize - active_group_idx as isize).unsigned_abs()
                        } else {
                            flat_idx
                        };

                        let scale = self.prefs.lw_lyrics_font_scale.clamp(0.8, 1.35);
                        let (base_px, alpha) = if is_active {
                            (29.0_f32, 1.0_f32)
                        } else if !following {
                            (21.0_f32, if is_past { 0.62 } else { 0.76 })
                        } else {
                            match dist {
                                1 => (23.0_f32, if is_past { 0.44 } else { 0.54 }),
                                2 => (20.5_f32, if is_past { 0.27 } else { 0.35 }),
                                3 => (19.0_f32, if is_past { 0.16 } else { 0.22 }),
                                _ => (17.5_f32, 0.10_f32),
                            }
                        };
                        let font_px = base_px * scale;

                        let base_col = if is_active {
                            lerp_color(c.text_primary, Color::WHITE, 0.25)
                        } else if is_past && !following {
                            Color {
                                a: alpha,
                                ..c.text_secondary
                            }
                        } else {
                            Color {
                                a: alpha,
                                ..c.text_primary
                            }
                        };

                        let main_line = self.view_karaoke_line_text(
                            c,
                            line,
                            is_active,
                            pos_ms,
                            font_px,
                            base_col,
                            !left_aligned,
                        );

                        let mut block = Column::new()
                            .spacing(4)
                            .width(Length::Fill)
                            .align_x(col_align);
                        block = block.push(main_line);
                        if self.prefs.lw_romanize_lyrics && !line.transliteration.is_empty() {
                            block = block.push(
                                uni_text(line.transliteration.clone())
                                    .size((font_px * 0.56).max(11.0))
                                    .color(Color {
                                        a: (alpha * 0.80).max(0.22),
                                        ..c.text_secondary
                                    })
                                    .align_x(text_align),
                            );
                        }
                        for bg in &group.background_sublines {
                            block = block.push(
                                uni_text(bg.text.clone())
                                    .size((font_px * 0.62).max(12.0))
                                    .color(Color {
                                        a: (alpha * 0.72).max(0.18),
                                        ..c.text_secondary
                                    })
                                    .align_x(text_align),
                            );
                        }

                        let target_ms = line.time_ms.max(0) as f32;
                        col = col.push(
                            container(
                                button(block)
                                    .width(Length::Fill)
                                    .padding([6, 12])
                                    .on_press(Message::SeekLyricLine(target_ms))
                                    .style(lyric_card_style(c, is_active)),
                            )
                            .max_width(660.0)
                            .width(Length::Fill),
                        );

                        prev_end_ms = line.time_ms + line.duration_ms.max(800);
                        flat_idx += 1;
                    }
                    col = col.push(Space::with_height(8));
                }

                col = col.push(Space::with_height(self.lyrics_bottom_pad()));

                let scroll_box = scrollable(col)
                    .id(self.lyrics_scroll_id.clone())
                    .on_scroll(Message::NowPlayingLyricsScrolled)
                    .height(Length::Fill)
                    .width(Length::Fill)
                    .style(scrollable_style(c));

                let top_fade = Canvas::new(LyricsFadeCanvas {
                    top: true,
                    surface: fade_surface,
                    cache: &self.top_fade_cache,
                })
                .width(Length::Fill)
                .height(Length::Fixed(64.0));

                let bottom_fade = column![
                    vertical_space(),
                    Canvas::new(LyricsFadeCanvas {
                        top: false,
                        surface: fade_surface,
                        cache: &self.bottom_fade_cache,
                    })
                    .width(Length::Fill)
                    .height(Length::Fixed(72.0)),
                ]
                .height(Length::Fill)
                .width(Length::Fill);

                let layered = stack![scroll_box, top_fade, bottom_fade];
                mouse_area(layered)
                    .interaction(if self.lyrics_drag.is_some() {
                        iced::mouse::Interaction::Grabbing
                    } else {
                        iced::mouse::Interaction::Grab
                    })
                    .into()
            } else if !lyr.plain_lyrics.is_empty() {
                let plain = container(
                    column![
                        Space::with_height(36),
                        uni_text(&lyr.plain_lyrics)
                            .size(19)
                            .line_height(1.58)
                            .color(c.text_primary)
                            .align_x(text_align),
                        Space::with_height(48),
                    ]
                    .width(Length::Fill)
                    .align_x(col_align),
                )
                .max_width(640.0);
                mouse_area(
                    scrollable(container(plain).width(Length::Fill).align_x(col_align))
                        .id(self.lyrics_scroll_id.clone())
                        .on_scroll(Message::NowPlayingLyricsScrolled)
                        .height(Length::Fill)
                        .style(scrollable_style(c)),
                )
                .interaction(if self.lyrics_drag.is_some() {
                    iced::mouse::Interaction::Grabbing
                } else {
                    iced::mouse::Interaction::Grab
                })
                .into()
            } else {
                container(text("No lyrics found for this track.").size(16).color(c.text_tertiary))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(Alignment::Center)
                    .align_y(Alignment::Center)
                    .into()
            }
        } else {
            container(text("Loading lyrics...").size(16).color(c.text_tertiary))
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Alignment::Center)
                .align_y(Alignment::Center)
                .into()
        };

        let footer_hint = if !self.lyrics_auto_follow && is_synced {
            "Browsing full lyrics — drag/scroll freely or click Return to current"
        } else {
            "Drag or scroll to browse full lyrics · Click any line to jump"
        };

        if minimal_chrome {
            if is_synced && !self.lyrics_auto_follow {
                let return_pill = container(
                    column![
                        vertical_space(),
                        row![
                            horizontal_space(),
                            button(icon_label(
                                IconKind::Refresh,
                                "Return to current",
                                13.0,
                                12.0,
                                pill_fg(c, true),
                            ))
                            .padding([7, 14])
                            .on_press(Message::ResyncLyrics)
                            .style(pill_button_style(c, true)),
                        ],
                    ]
                    .height(Length::Fill),
                )
                .width(Length::Fill)
                .height(Length::Fill)
                .padding([10, 12]);
                return stack![container(body).width(Length::Fill).height(Length::Fill), return_pill]
                    .into();
            }
            return container(body).width(Length::Fill).height(Length::Fill).into();
        }

        column![
            hdr,
            container(body).width(Length::Fill).height(Length::Fill),
            container(text(footer_hint).size(11).color(c.text_tertiary))
                .width(Length::Fill)
                .align_x(Alignment::Center),
        ]
        .spacing(10)
        .height(Length::Fill)
        .into()
    }

    fn view_karaoke_line_text<'a>(
        &'a self,
        c: UiColors,
        line: &LyricLine,
        is_active: bool,
        pos_ms: i64,
        font_px: f32,
        base_col: Color,
        centered: bool,
    ) -> Element<'a, Message> {
        let h_align = if centered {
            iced::alignment::Horizontal::Center
        } else {
            iced::alignment::Horizontal::Left
        };
        if is_active && self.prefs.lw_word_by_word_lyrics && !line.syllables.is_empty() {
            let unlit = Color {
                a: 0.42,
                ..c.text_primary
            };
            let glow = self.prefs.lw_lyrics_glow;
            let lit_col = if glow {
                lerp_color(Color::WHITE, c.accent, 0.36)
            } else {
                c.text_primary
            };
            let active_char_col = if glow {
                lerp_color(Color::WHITE, c.accent, 0.72)
            } else {
                c.text_primary
            };
            let mut spans: Vec<Span<'_, Message, Font>> = Vec::new();
            let n_syl = line.syllables.len();
            for (s_idx, syl) in line.syllables.iter().enumerate() {
                let p = line.syllable_progress(s_idx, pos_ms);
                if self.prefs.lw_char_by_char_lyrics {
                    let (done, cur, rest, frac) = split_syllable_chars(&syl.text, p);
                    if !done.is_empty() {
                        spans.push(
                            span(done.to_string())
                                .font(FONT_BOLD)
                                .color(lit_col)
                                .size(font_px),
                        );
                    }
                    if !cur.is_empty() {
                        spans.push(
                            span(cur.to_string())
                                .font(FONT_BOLD)
                                .color(lerp_color(unlit, active_char_col, frac))
                                .size(if glow { font_px + 2.0 } else { font_px }),
                        );
                    }
                    if !rest.is_empty() {
                        spans.push(
                            span(rest.to_string())
                                .font(FONT_BOLD)
                                .color(unlit)
                                .size(font_px),
                        );
                    }
                } else {
                    let col_word = if p >= 0.99 {
                        lit_col
                    } else if p > 0.01 {
                        lerp_color(unlit, active_char_col, 0.80)
                    } else {
                        unlit
                    };
                    spans.push(
                        span(syl.text.clone())
                            .font(FONT_BOLD)
                            .color(col_word)
                            .size(font_px),
                    );
                }

                let needs_space = s_idx + 1 < n_syl
                    && !syl.text.ends_with(char::is_whitespace)
                    && !line.syllables[s_idx + 1]
                        .text
                        .starts_with(char::is_whitespace);
                if needs_space {
                    spans.push(span(" ").font(FONT_BOLD).size(font_px).color(unlit));
                }
            }
            rich_text::<Message, _, _>(spans).align_x(h_align).into()
        } else {
            let line_col = if is_active && self.prefs.lw_lyrics_glow {
                lerp_color(Color::WHITE, c.accent, 0.30)
            } else {
                base_col
            };
            uni_text(line.text.clone())
                .size(font_px)
                .font(if is_active || font_px >= 20.0 {
                    FONT_BOLD
                } else {
                    FONT_MEDIUM
                })
                .color(line_col)
                .align_x(h_align)
                .into()
        }
    }

    fn view_format_details_panel(&self, c: UiColors) -> Element<'_, Message> {
        let panel_w = self.prefs.lw_right_panel_width.clamp(280.0, 620.0);
        let fmt_str = self
            .snap
            .output_format
            .map(|f| format!("{} Hz · {}-bit · {}ch", f.sample_rate_hz, f.bit_depth, f.channels))
            .unwrap_or_else(|| "Idle (awaiting playback)".into());
        let bitrate_str = if self.snap.stream_bitrate_kbps > 0 {
            format!("{} kbps", self.snap.stream_bitrate_kbps)
        } else {
            "Adaptive".into()
        };
        let bp_color = if self.snap.bit_perfect_status.is_bit_perfect() {
            c.success
        } else {
            c.text_secondary
        };

        let col = column![
            row![
                text("Song Format & Signal Path").size(16).color(c.text_primary),
                horizontal_space(),
                close_icon_btn(c, Message::ToggleFormatDetails),
            ]
            .align_y(Alignment::Center),
            container(
                column![
                    text("STREAM CONTAINER").size(10).color(c.text_tertiary),
                    row![
                        container(text(&self.snap.quality_badge).size(12).color(c.accent))
                            .padding([4, 10])
                            .style(move |_| box_style(
                                Color { a: 0.14, ..c.accent },
                                Color::TRANSPARENT,
                                999.0,
                            )),
                        text(if self.snap.is_lossless {
                            "Lossless Master Stream"
                        } else {
                            "Adaptive Lossy Stream"
                        })
                        .size(13)
                        .color(c.text_primary),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                    text(format!("Codec: {} · Bitrate: {}", self.snap.stream_codec, bitrate_str))
                        .size(12)
                        .color(c.text_secondary),
                    text(format!("Playback Speed: {:.2}x", self.snap.speed))
                        .size(12)
                        .color(c.text_secondary),
                ]
                .spacing(8),
            )
            .padding(14)
            .width(Length::Fill)
            .style(panel_style(c, c.surface_raised, 12.0)),
            container(
                column![
                    text("OUTPUT DEVICE & DSP").size(10).color(c.text_tertiary),
                    text(format!("Device: {}", self.snap.output_device_name))
                        .size(13)
                        .color(c.text_primary),
                    text(format!("Hardware Format: {fmt_str}"))
                        .size(12)
                        .color(c.text_secondary),
                    text(format!(
                        "10-Band EQ: {}",
                        if self.snap.bit_perfect_status.is_bit_perfect() {
                            "Bypassed (Bit-Perfect)".into()
                        } else if self.snap.eq_enabled {
                            format!("Active ({})", self.snap.eq_preset)
                        } else {
                            "Flat / Off".into()
                        }
                    ))
                    .size(12)
                    .color(c.text_secondary),
                    text(self.snap.bit_perfect_status.label())
                        .size(12)
                        .color(bp_color),
                ]
                .spacing(8),
            )
            .padding(14)
            .width(Length::Fill)
            .style(panel_style(c, c.surface_raised, 12.0)),
            row![
                button(text("Bit-Perfect Mode").size(12))
                    .padding([8, 12])
                    .on_press(Message::ToggleBitPerfect)
                    .style(pill_button_style(c, self.prefs.lw_bit_perfect)),
                button(text("Audio Settings").size(12))
                    .padding([8, 12])
                    .on_press(Message::Navigate(NavDestination::Settings))
                    .style(pill_button_style(c, false)),
            ]
            .spacing(8),
        ]
        .spacing(12);

        container(scrollable(col).style(scrollable_style(c)))
            .width(Length::Fixed(panel_w))
            .height(Length::Fill)
            .padding(14)
            .style(panel_style(c, c.surface, 14.0))
            .into()
    }

    fn view_canvas_panel(&self, c: UiColors) -> Element<'_, Message> {
        let panel_w = self.prefs.lw_right_panel_width.clamp(280.0, 620.0);
        let mut col = Column::new().spacing(14);
        col = col.push(
            row![
                text("Audio Canvas").size(16).color(c.text_primary),
                horizontal_space(),
                close_icon_btn(c, Message::ToggleCanvas),
            ]
            .align_y(Alignment::Center),
        );

        if let Some(track) = &self.snap.current {
            col = col.push(
                container(
                    column![
                        self.artwork_widget(c, self.resolved_track_artwork(track), 220.0),
                        uni_text(&track.title).size(16).color(c.text_primary),
                        uni_text(&track.artist).size(13).color(c.text_secondary),
                    ]
                    .spacing(8)
                    .align_x(Alignment::Center),
                )
                .width(Length::Fill)
                .padding(14)
                .align_x(Alignment::Center)
                .style(panel_style(c, c.surface_raised, 12.0)),
            );
        }

        col = col.push(
            container(
                column![
                    row![
                        text("REACTIVE SPECTRUM").size(10).color(c.text_tertiary),
                        horizontal_space(),
                        text(format!("VU {:.0}%", (self.snap.vu_level * 100.0).min(100.0)))
                            .size(10)
                            .color(c.accent),
                    ],
                    Canvas::new(AudioVisualizerCanvas {
                        vu_level: self.snap.vu_level,
                        phase: self.anim_phase,
                        is_playing: self.snap.is_playing,
                        accent: c.accent,
                        accent_dim: c.surface_overlay,
                    })
                    .width(Length::Fill)
                    .height(Length::Fixed(130.0)),
                ]
                .spacing(8),
            )
            .padding(12)
            .width(Length::Fill)
            .style(panel_style(c, c.surface_raised, 12.0)),
        );

        col = col.push(
            container(
                row![
                    text(format!("{} · {}", self.snap.quality_badge, self.snap.stream_codec))
                        .size(11)
                        .color(c.text_secondary),
                    horizontal_space(),
                    button(text("Open EQ").size(11))
                        .padding([4, 10])
                        .on_press(Message::ToggleEqualizer)
                        .style(chip_button_style(c, false)),
                ]
                .align_y(Alignment::Center),
            )
            .padding(10)
            .width(Length::Fill)
            .style(panel_style(c, c.surface_raised, 12.0)),
        );

        container(scrollable(col).style(scrollable_style(c)))
            .width(Length::Fixed(panel_w))
            .height(Length::Fill)
            .padding(14)
            .style(panel_style(c, c.surface, 14.0))
            .into()
    }

    fn view_eq_panel(&self, c: UiColors) -> Element<'_, Message> {
        let panel_w = self.prefs.lw_right_panel_width.clamp(280.0, 620.0);
        let mut col = Column::new().spacing(12);
        col = col.push(
            row![
                text("10-Band Parametric EQ").size(16).color(c.text_primary),
                horizontal_space(),
                button(
                    text(if self.prefs.lw_eq_enabled { "ON" } else { "OFF" }).size(11),
                )
                .padding([4, 10])
                .on_press(Message::ToggleEqEnabled)
                .style(chip_button_style(c, self.prefs.lw_eq_enabled)),
                close_icon_btn(c, Message::ToggleEqualizer),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        );

        col = col.push(
            container(
                Canvas::new(EqCurveCanvas {
                    gains: self.prefs.lw_eq_bands_db,
                    enabled: self.prefs.lw_eq_enabled,
                    accent: c.success,
                    grid: c.outline,
                    cache: &self.eq_curve_cache,
                })
                .width(Length::Fill)
                .height(Length::Fixed(90.0)),
            )
            .padding(6)
            .style(panel_style(c, c.surface_raised, 12.0)),
        );

        for (i, &hz) in EQ_BAND_FREQS_HZ.iter().enumerate() {
            let val = self.prefs.lw_eq_bands_db[i];
            col = col.push(
                row![
                    text(eq_band_label(hz))
                        .size(11)
                        .color(c.text_secondary)
                        .width(Length::Fixed(34.0)),
                    slider(-EQ_MAX_GAIN_DB..=EQ_MAX_GAIN_DB, val, move |v| {
                        Message::EqBandChanged(i, v)
                    })
                    .step(0.1_f32)
                    .style(slider_style(c))
                    .width(Length::Fill),
                    text(format!("{val:+.1}"))
                        .size(11)
                        .color(c.text_tertiary)
                        .width(Length::Fixed(40.0)),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );
        }

        col = col.push(text("Presets").size(13).color(c.text_secondary));
        let mut preset_row = Row::new().spacing(6);
        for preset in EqualizerPresets::ALL.iter().take(6) {
            let active = self.prefs.lw_eq_preset == preset.name;
            preset_row = preset_row.push(
                button(text(preset.name).size(11))
                    .padding([5, 9])
                    .on_press(Message::SelectEqPreset(preset.name.to_string()))
                    .style(chip_button_style(c, active)),
            );
        }
        col = col.push(
            scrollable(preset_row)
                .direction(scrollable::Direction::Horizontal(Default::default()))
                .style(scrollable_style(c)),
        );

        col = col.push(text("Headphone AutoEQ").size(13).color(c.text_secondary));
        for hp in HeadphoneProfiles::ALL {
            let active = self.prefs.lw_headphone_profile_id == hp.id;
            col = col.push(
                button(text(hp.name).size(12))
                    .width(Length::Fill)
                    .padding([6, 10])
                    .on_press(Message::SelectHeadphoneProfile(hp.id.to_string()))
                    .style(nav_button_style(c, active)),
            );
        }

        container(scrollable(col).style(scrollable_style(c)))
            .width(Length::Fixed(panel_w))
            .height(Length::Fill)
            .padding(14)
            .style(panel_style(c, c.surface, 14.0))
            .into()
    }

    fn view_queue_panel(&self, c: UiColors) -> Element<'_, Message> {
        let panel_w = self.prefs.lw_right_panel_width.clamp(280.0, 620.0);
        let mut col = Column::new().spacing(10);
        col = col.push(
            row![
                text("Queue").size(18).font(FONT_BOLD).color(c.text_primary),
                horizontal_space(),
                button(text("+ Save").size(11).font(FONT_MEDIUM))
                    .padding([4, 9])
                    .on_press_maybe((!self.snap.queue.is_empty()).then_some(Message::SaveQueueAsPlaylist))
                    .style(chip_button_style(c, false)),
                close_icon_btn(c, Message::ToggleQueue),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        );

        if let Some((cleared, at)) = &self.queue_undo_cleared {
            let rem = 8usize.saturating_sub(at.elapsed().as_secs() as usize);
            col = col.push(
                container(
                    row![
                        text(format!("Cleared {} tracks", cleared.len()))
                            .size(11)
                            .font(FONT_MEDIUM)
                            .color(c.text_primary),
                        horizontal_space(),
                        button(text(format!("Undo ({rem}s)")).size(11).font(FONT_BOLD))
                            .padding([4, 10])
                            .on_press(Message::UndoClearQueue)
                            .style(pill_button_style(c, true)),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .padding([7, 10])
                .width(Length::Fill)
                .style(move |_| box_style(
                    Color { a: 0.14, ..c.accent },
                    Color { a: 0.35, ..c.accent },
                    10.0,
                )),
            );
        }

        if self.snap.queue.is_empty() {
            col = col.push(
                container(
                    column![
                        ui_icon(IconKind::QueueList, 28.0, c.text_tertiary),
                        text("Your queue is empty")
                            .size(14)
                            .font(FONT_BOLD)
                            .color(c.text_primary),
                        text("Play a track or pick Play Next / Add to Queue.")
                            .size(12)
                            .color(c.text_secondary),
                        button(text("Browse Home").size(12))
                            .padding([7, 14])
                            .on_press(Message::Navigate(NavDestination::Home))
                            .style(pill_button_style(c, true)),
                    ]
                    .spacing(10)
                    .align_x(Alignment::Center),
                )
                .padding([36, 12])
                .width(Length::Fill)
                .align_x(Alignment::Center),
            );
            return container(col)
                .width(Length::Fixed(panel_w))
                .height(Length::Fill)
                .padding(14)
                .style(panel_style(c, c.surface, 14.0))
                .into();
        }

        if let Some(cur) = &self.snap.current {
            col = col.push(text("NOW PLAYING").size(10).font(FONT_BOLD).color(c.text_tertiary));
            let active_ind: Element<'_, Message> = if self.snap.is_playing && self.prefs.lw_animations_enabled {
                Canvas::new(PlayingBarsCanvas {
                    phase: self.anim_phase,
                    vu_level: self.snap.vu_level,
                    color: c.accent,
                })
                .width(Length::Fixed(16.0))
                .height(Length::Fixed(13.0))
                .into()
            } else {
                ui_icon(IconKind::MusicNote, 13.0, c.accent)
            };
            col = col.push(
                container(
                    row![
                        self.artwork_widget(c, self.resolved_track_artwork(cur), 40.0),
                        column![
                            uni_text(&cur.title)
                                .size(13)
                                .font(FONT_BOLD)
                                .color(c.accent)
                                .wrapping(Wrapping::None),
                            uni_text(&cur.artist)
                                .size(11)
                                .color(c.text_secondary)
                                .wrapping(Wrapping::None),
                        ]
                        .spacing(2)
                        .width(Length::Fill)
                        .clip(true),
                        active_ind,
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                )
                .padding([7, 9])
                .width(Length::Fill)
                .style(panel_style(c, c.surface_raised, 10.0)),
            );
            col = col.push(
                container(Space::with_height(1))
                    .width(Length::Fill)
                    .style(move |_| {
                        box_style(Color { a: 0.25, ..c.outline_soft }, Color::TRANSPARENT, 0.0)
                    }),
            );
        }

        let upcoming = self.audio.upcoming_indices();
        let locked = self.queue_locked;
        let filter_q = self.queue_filter.trim().to_ascii_lowercase();

        let filtered_upcoming: Vec<(usize, usize)> = upcoming
            .iter()
            .enumerate()
            .filter_map(|(up_pos, &idx)| {
                let t = self.snap.queue.get(idx)?;
                if filter_q.is_empty()
                    || t.title.to_ascii_lowercase().contains(&filter_q)
                    || t.artist.to_ascii_lowercase().contains(&filter_q)
                    || t.album.to_ascii_lowercase().contains(&filter_q)
                {
                    Some((up_pos, idx))
                } else {
                    None
                }
            })
            .collect();

        col = col.push(
            row![
                text(format!("UP NEXT · {}", upcoming.len()))
                    .size(10)
                    .font(FONT_BOLD)
                    .color(c.text_tertiary),
                horizontal_space(),
                button(
                    text(if self.prefs.lw_autoplay_similar {
                        "Autoplay: On"
                    } else {
                        "Autoplay: Off"
                    })
                    .size(10),
                )
                .padding([4, 8])
                .on_press(Message::ToggleAutoplay)
                .style(chip_button_style(c, self.prefs.lw_autoplay_similar)),
                button(text(if locked { "Unlock" } else { "Lock" }).size(11))
                    .padding([4, 9])
                    .on_press(Message::ToggleQueueLock)
                    .style(chip_button_style(c, locked)),
                button(text("Clear").size(11).color(if locked || upcoming.is_empty() {
                    c.text_tertiary
                } else {
                    c.text_secondary
                }))
                .padding([4, 9])
                .on_press_maybe((!locked && !upcoming.is_empty()).then_some(Message::ClearQueue))
                .style(ghost_button_style(c, false)),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        );

        if upcoming.len() > 2 || !self.queue_filter.is_empty() {
            col = col.push(
                text_input("Filter queue...", &self.queue_filter)
                    .on_input(Message::QueueFilterChanged)
                    .padding([6, 10])
                    .size(12)
                    .style(input_style(c))
                    .width(Length::Fill),
            );
        }

        let flash_alpha = self.queue_flash_alpha();
        let drag_state = if !locked && filter_q.is_empty() {
            self.queue_drag
        } else {
            None
        };
        let mut list_col = Column::new().spacing(4);

        if upcoming.is_empty() {
            let empty_msg = if self.prefs.lw_autoplay_similar {
                "No songs queued — a relevant track will autoplay when the current song ends."
            } else {
                "Queue ends after this track — add songs with Play Next or Add to Queue."
            };
            list_col = list_col.push(
                container(text(empty_msg).size(11).color(c.text_tertiary))
                    .padding([18, 8])
                    .width(Length::Fill)
                    .align_x(Alignment::Center),
            );
        } else if filtered_upcoming.is_empty() {
            list_col = list_col.push(
                container(
                    text("No queued tracks match your filter.")
                        .size(12)
                        .color(c.text_tertiary),
                )
                .padding([16, 8])
                .width(Length::Fill)
                .align_x(Alignment::Center),
            );
        } else {
            let can_drag = !locked && filter_q.is_empty();
            for (rank, &(up_pos, idx)) in filtered_upcoming.iter().take(100).enumerate() {
                let Some(t) = self.snap.queue.get(idx) else {
                    continue;
                };
                let is_drag_source = drag_state.is_some_and(|(from, _)| from == up_pos);
                let is_drop_above =
                    drag_state.is_some_and(|(from, to)| from != to && to == up_pos && to < from);
                let is_drop_below =
                    drag_state.is_some_and(|(from, to)| from != to && to == up_pos && to > from);

                if is_drop_above {
                    list_col = list_col.push(
                        container(Space::with_height(2))
                            .width(Length::Fill)
                            .style(move |_| box_style(c.accent, Color::TRANSPARENT, 2.0)),
                    );
                }

                let mut body_row = Row::new().spacing(8).align_y(Alignment::Center);
                if can_drag {
                    body_row = body_row.push(
                        text("⋮⋮")
                            .size(12)
                            .color(if is_drag_source {
                                c.accent
                            } else {
                                c.text_tertiary
                            }),
                    );
                }
                body_row = body_row.push(self.artwork_widget(c, self.resolved_track_artwork(t), 36.0));
                body_row = body_row.push(
                    column![
                        uni_text(&t.title)
                            .size(12)
                            .font(FONT_MEDIUM)
                            .color(if is_drag_source {
                                c.accent
                            } else {
                                c.text_primary
                            })
                            .wrapping(Wrapping::None),
                        uni_text(&t.artist)
                            .size(11)
                            .color(c.text_secondary)
                            .wrapping(Wrapping::None),
                    ]
                    .spacing(1)
                    .width(Length::Fill)
                    .clip(true),
                );

                let clickable_area: Element<'_, Message> = if can_drag {
                    mouse_area(
                        container(body_row)
                            .width(Length::Fill)
                            .padding([5, 6])
                            .style(move |_| {
                                if is_drag_source {
                                    box_style(
                                        Color {
                                            a: 0.16,
                                            ..c.accent
                                        },
                                        Color {
                                            a: 0.55,
                                            ..c.accent
                                        },
                                        8.0,
                                    )
                                } else {
                                    box_style(Color::TRANSPARENT, Color::TRANSPARENT, 8.0)
                                }
                            }),
                    )
                    .on_press(Message::QueueRowPressed(up_pos, idx))
                    .on_right_press(Message::OpenTrackMenu(Arc::clone(&self.snap_queue), idx))
                    .into()
                } else {
                    mouse_area(
                        button(body_row)
                            .width(Length::Fill)
                            .padding([5, 6])
                            .on_press(Message::JumpQueue(idx))
                            .style(track_row_button_style(c, false)),
                    )
                    .on_right_press(Message::OpenTrackMenu(Arc::clone(&self.snap_queue), idx))
                    .into()
                };

                let mut row_el = Row::new()
                    .spacing(4)
                    .align_y(Alignment::Center)
                    .push(container(clickable_area).width(Length::Fill));

                if !locked {
                    row_el = row_el.push(
                        button(ui_icon(IconKind::Close, 11.0, c.text_tertiary))
                            .padding([6, 6])
                            .on_press(Message::RemoveQueue(idx))
                            .style(ghost_button_style(c, false)),
                    );
                }

                let row_node: Element<'_, Message> = if flash_alpha > 0.02 && rank == 0 {
                    container(row_el)
                        .width(Length::Fill)
                        .style(move |_| {
                            box_style(
                                Color {
                                    a: flash_alpha * 0.18,
                                    ..c.accent
                                },
                                Color {
                                    a: flash_alpha * 0.40,
                                    ..c.accent
                                },
                                8.0,
                            )
                        })
                        .into()
                } else {
                    row_el.into()
                };
                list_col = list_col.push(row_node);

                if is_drop_below {
                    list_col = list_col.push(
                        container(Space::with_height(2))
                            .width(Length::Fill)
                            .style(move |_| box_style(c.accent, Color::TRANSPARENT, 2.0)),
                    );
                }
            }
            if filtered_upcoming.len() > 100 {
                list_col = list_col.push(
                    text(format!("... +{} more queued tracks", filtered_upcoming.len() - 100))
                        .size(11)
                        .color(c.text_tertiary),
                );
            }
        }

        col = col.push(
            scrollable(list_col)
                .height(Length::Fill)
                .style(scrollable_style(c)),
        );

        container(col)
            .width(Length::Fixed(panel_w))
            .height(Length::Fill)
            .padding(14)
            .style(panel_style(c, c.surface, 14.0))
            .into()
    }

    fn view_lyrics_panel(&self, c: UiColors) -> Element<'_, Message> {
        let panel_w = self.prefs.lw_right_panel_width.clamp(280.0, 620.0);
        container(self.view_lyrics_content(c))
            .width(Length::Fixed(panel_w))
            .height(Length::Fill)
            .padding(14)
            .style(panel_style(c, c.surface, 14.0))
            .into()
    }

    fn view_lyrics_content(&self, c: UiColors) -> Element<'_, Message> {
        let mut col = Column::new().spacing(10);
        let source_label = self
            .lyrics
            .as_ref()
            .filter(|l| !l.source.is_empty())
            .map(|l| l.source.as_str())
            .unwrap_or("Auto Race");

        let sync_tag = match &self.lyrics {
            Some(l) if l.is_word_synced && self.prefs.lw_word_by_word_lyrics && self.prefs.lw_char_by_char_lyrics => "CHAR-SYNC",
            Some(l) if l.is_word_synced && self.prefs.lw_word_by_word_lyrics => "WORD-SYNC",
            Some(l) if l.is_synced => "LINE-SYNC",
            Some(_) => "PLAIN",
            None => "RACE",
        };

        col = col.push(
            row![
                text("Lyrics").size(16).color(c.text_primary),
                container(text(sync_tag).size(9).color(c.accent))
                    .padding([2, 7])
                    .style(move |_| box_style(
                        Color { a: 0.14, ..c.accent },
                        Color::TRANSPARENT,
                        999.0,
                    )),
                horizontal_space(),
                button(text("Try another").size(11))
                    .padding([4, 10])
                    .on_press(Message::RetryLyricsAnotherSource)
                    .style(chip_button_style(c, false)),
                close_icon_btn(c, Message::ToggleLyrics),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        );

        let provider_picker = pick_list(
            LyricsProviderId::ALL,
            Some(self.lyrics_preferred),
            Message::SelectLyricsProvider,
        )
        .width(Length::Fill)
        .padding([6, 10])
        .text_size(12)
        .style(pick_list_style(c))
        .menu_style(menu_style(c));

        col = col.push(
            row![
                container(text("Source:").size(11).color(c.text_tertiary))
                    .align_y(Alignment::Center),
                provider_picker,
                container(text(source_label).size(10).color(c.success))
                    .padding([4, 8])
                    .style(panel_style(c, c.surface_raised, 999.0)),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );

        if self.lyrics_loading {
            col = col.push(
                text("Racing 15 lyrics providers (LastWave, Apple Music, LRCLIB, lrc.red, BetterLyrics, LyricsPlus, Unison, Kugou)...")
                    .size(12)
                    .color(c.text_secondary),
            );
        } else if let Some(lyr) = &self.lyrics {
            if lyr.is_instrumental {
                col = col.push(text("Instrumental").size(16).color(c.text_secondary));
            } else if lyr.is_synced {
                let pos_ms = self.effective_lyrics_pos_ms();
                let active_idx = lyr.active_line_index(pos_ms);
                for stanza in &self.lyrics_stanzas {
                    for group in &stanza.groups {
                        let line = &group.lead_line;
                        let is_active = active_idx
                            .and_then(|ai| lyr.lines.get(ai))
                            .map(|al| al.time_ms == line.time_ms && al.text == line.text)
                            .unwrap_or(false);
                        let target_ms = line.time_ms.max(0) as f32;

                        let line_widget = self.view_karaoke_line_text(
                            c,
                            line,
                            is_active,
                            pos_ms,
                            if is_active { 17.0 } else { 14.0 },
                            if is_active { c.text_primary } else { c.text_tertiary },
                            false,
                        );

                        let mut line_block = Column::new().spacing(2);
                        line_block = line_block.push(line_widget);
                        if self.prefs.lw_romanize_lyrics && !line.transliteration.is_empty() {
                            line_block = line_block.push(
                                uni_text(line.transliteration.clone())
                                    .size(11)
                                    .color(c.text_tertiary),
                            );
                        }
                        for bg in &group.background_sublines {
                            line_block = line_block.push(
                                uni_text(bg.text.clone()).size(12).color(c.text_tertiary),
                            );
                        }

                        col = col.push(
                            button(line_block)
                                .width(Length::Fill)
                                .padding([5, 8])
                                .on_press(Message::SeekLyricLine(target_ms))
                                .style(lyric_card_style(c, is_active)),
                        );
                    }
                    col = col.push(Space::with_height(6));
                }
            } else if !lyr.plain_lyrics.is_empty() {
                col = col.push(uni_text(&lyr.plain_lyrics).size(14).color(c.text_secondary));
            } else {
                col = col.push(text("No lyrics found for this track.").size(13).color(c.text_tertiary));
            }
        } else {
            col = col.push(text("Play a track to view synced lyrics.").size(13).color(c.text_tertiary));
        }
        mouse_area(
            scrollable(col)
                .id(self.side_lyrics_scroll_id.clone())
                .on_scroll(Message::SideLyricsScrolled)
                .style(scrollable_style(c)),
        )
        .interaction(if self.lyrics_drag.is_some() {
            iced::mouse::Interaction::Grabbing
        } else {
            iced::mouse::Interaction::Grab
        })
        .into()
    }

    fn view_player_dock(&self, c: UiColors) -> Element<'_, Message> {
        let mini = self.prefs.lw_mini_style;
        let is_compact = mini == MiniPlayerStyle::Compact;
        let art_px = if is_compact { 38.0 } else { 50.0 };
        let play_circle_px = if is_compact { 32.0 } else { 38.0 };

        let active_lyric_snippet = if mini == MiniPlayerStyle::Lyrics {
            self.lyrics.as_ref().and_then(|lyr| {
                if !lyr.is_synced {
                    return None;
                }
                let pos_ms = self.effective_lyrics_pos_ms();
                let idx = lyr.active_line_index(pos_ms)?;
                lyr.lines
                    .get(idx)
                    .map(|l| l.text.trim().to_string())
                    .filter(|t| !t.is_empty())
            })
        } else {
            None
        };

        let left: Element<'_, Message> = if let Some(track) = &self.snap.current {
            let liked = self.is_liked(track);
            let menu_idx = if self.snap.queue.is_empty() {
                0
            } else {
                self.snap.queue_index
            };
            let toggle_np_msg = if self.nav == NavDestination::NowPlaying {
                Message::NavBack
            } else {
                Message::Navigate(NavDestination::NowPlaying)
            };
            let mut subtitle_links = Row::new().spacing(4).align_y(Alignment::Center);
            subtitle_links = subtitle_links.push(with_shortcut_tip(
                c,
                button(
                    uni_text(&track.artist)
                        .size(11)
                        .color(c.text_secondary)
                        .wrapping(Wrapping::None),
                )
                .padding([1, 2])
                .on_press(Message::GoToArtistOfTrack(track.clone()))
                .style(ghost_button_style(c, false)),
                "Open Artist Page",
                tooltip::Position::Top,
            ));
            if !track.album.is_empty() && active_lyric_snippet.is_none() {
                subtitle_links = subtitle_links.push(text("·").size(11).color(c.text_tertiary));
                subtitle_links = subtitle_links.push(with_shortcut_tip(
                    c,
                    button(
                        uni_text(&track.album)
                            .size(11)
                            .color(c.text_tertiary)
                            .wrapping(Wrapping::None),
                    )
                    .padding([1, 2])
                    .on_press(Message::GoToAlbumOfTrack(track.clone()))
                    .style(ghost_button_style(c, false)),
                    "Open Album Page",
                    tooltip::Position::Top,
                ));
            }

            let mut meta_col = column![
                button(
                    uni_text(&track.title)
                        .size(if is_compact { 12 } else { 13 })
                        .color(c.text_primary)
                        .wrapping(Wrapping::None),
                )
                .padding([1, 2])
                .on_press(toggle_np_msg.clone())
                .style(ghost_button_style(c, false)),
                subtitle_links,
            ]
            .spacing(1)
            .max_width(if mini == MiniPlayerStyle::Lyrics { 245.0 } else { 210.0 })
            .clip(true);
            if let Some(lyric_txt) = active_lyric_snippet {
                meta_col = meta_col.push(
                    uni_text(lyric_txt)
                        .size(11)
                        .color(c.accent)
                        .wrapping(Wrapping::None),
                );
            }

            let dock_bars: Element<'_, Message> =
                if self.snap.is_playing && self.prefs.lw_animations_enabled {
                    Canvas::new(PlayingBarsCanvas {
                        phase: self.anim_phase,
                        vu_level: self.snap.vu_level,
                        color: c.accent,
                    })
                    .width(Length::Fixed(16.0))
                    .height(Length::Fixed(12.0))
                    .into()
                } else {
                    Space::with_width(0).into()
                };

            row![
                with_shortcut_tip(
                    c,
                    button(self.artwork_widget(c, self.resolved_track_artwork(track), art_px))
                        .padding(0)
                        .on_press(toggle_np_msg)
                        .style(ghost_button_style(c, false)),
                    "Toggle Now Playing (F11)",
                    tooltip::Position::Top,
                ),
                meta_col,
                dock_bars,
                with_shortcut_tip(
                    c,
                    button(ui_icon(
                        if liked {
                            IconKind::HeartFilled
                        } else {
                            IconKind::HeartOutline
                        },
                        15.0,
                        if liked { c.accent } else { c.text_secondary },
                    ))
                    .padding([6, 8])
                    .on_press(Message::ToggleLike(track.clone()))
                    .style(ghost_button_style(c, liked)),
                    "Like / Unlike Current Track (L)",
                    tooltip::Position::Top,
                ),
                button(ui_icon(IconKind::MoreDots, 15.0, c.text_secondary))
                    .padding([6, 8])
                    .on_press(Message::OpenTrackMenu(
                        Arc::clone(&self.snap_queue),
                        menu_idx,
                    ))
                    .style(ghost_button_style(c, false)),
            ]
            .spacing(4)
            .align_y(Alignment::Center)
            .into()
        } else {
            row![
                ui_icon(IconKind::MusicNote, 16.0, c.text_tertiary),
                text("Ready to play").size(13).color(c.text_tertiary),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .into()
        };

        let dur = self.snap.duration_ms.max(1) as f32;
        let pos = self
            .seek_preview_ms
            .unwrap_or(self.snap.position_ms as f32)
            .min(dur);
        let ratio = (pos / dur).clamp(0.0, 1.0);

        let play_fg = on_accent(c);
        let play_icon = if self.snap.is_loading {
            IconKind::MoreDots
        } else if self.snap.is_playing {
            IconKind::Pause
        } else {
            IconKind::Play
        };
        let play_circle = with_shortcut_tip(
            c,
            button(
                container(ui_icon(play_icon, if is_compact { 14.0 } else { 16.0 }, play_fg))
                    .width(Length::Fixed(play_circle_px))
                    .height(Length::Fixed(play_circle_px))
                    .align_x(Alignment::Center)
                    .align_y(Alignment::Center),
            )
            .padding(0)
            .on_press(Message::TogglePlayPause)
            .style(primary_circle_button_style(c)),
            "Play / Pause (Space or Ctrl+Alt+P)",
            tooltip::Position::Top,
        );

        let repeat_active = self.snap.repeat_mode != RepeatMode::Off;
        let repeat_fg = if repeat_active { c.accent } else { c.text_secondary };
        let repeat_content: Element<'_, Message> = match self.snap.repeat_mode {
            RepeatMode::Off => ui_icon(IconKind::Repeat, 14.0, repeat_fg),
            RepeatMode::All => icon_label(IconKind::Repeat, "All", 14.0, 10.0, repeat_fg),
            RepeatMode::One => icon_label(IconKind::RepeatOne, "1", 14.0, 10.0, repeat_fg),
        };

        let transport = row![
            with_shortcut_tip(
                c,
                button(ui_icon(
                    IconKind::Shuffle,
                    14.0,
                    if self.snap.shuffle_enabled { c.accent } else { c.text_secondary },
                ))
                .padding([7, 8])
                .on_press(Message::ToggleShuffle)
                .style(ghost_button_style(c, self.snap.shuffle_enabled)),
                "Shuffle (S)",
                tooltip::Position::Top,
            ),
            with_shortcut_tip(
                c,
                button(ui_icon(IconKind::SkipPrev, 16.0, c.text_primary))
                    .padding([7, 10])
                    .on_press(Message::PrevTrack)
                    .style(ghost_button_style(c, false)),
                "Previous Track (P or Shift+Left)",
                tooltip::Position::Top,
            ),
            play_circle,
            with_shortcut_tip(
                c,
                button(ui_icon(IconKind::SkipNext, 16.0, c.text_primary))
                    .padding([7, 10])
                    .on_press(Message::NextTrack)
                    .style(ghost_button_style(c, false)),
                "Next Track (N or Shift+Right)",
                tooltip::Position::Top,
            ),
            with_shortcut_tip(
                c,
                button(repeat_content)
                    .padding([7, 8])
                    .on_press(Message::CycleRepeat)
                    .style(ghost_button_style(c, repeat_active)),
                "Cycle Repeat Mode (R)",
                tooltip::Position::Top,
            ),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let seek_bar: Element<'_, Message> = if self.prefs.lw_wavy_progress_bar {
            Canvas::new(WavyProgressCanvas {
                ratio,
                duration_ms: dur,
                phase: self.anim_phase,
                is_playing: self.snap.is_playing,
                accent: c.accent,
                track_bg: c.surface_overlay,
            })
            .width(Length::Fill)
            .height(Length::Fixed(18.0))
            .into()
        } else {
            slider(0.0..=dur, pos, Message::SeekChanged)
                .style(slider_style(c))
                .width(Length::Fill)
                .into()
        };

        let progress = row![
            with_shortcut_tip(
                c,
                text(format_ms(pos as u64)).size(11).color(c.text_tertiary),
                "Seek ±5s (Left / Right)",
                tooltip::Position::Top,
            ),
            seek_bar,
            with_shortcut_tip(
                c,
                text(format_ms(self.snap.duration_ms))
                    .size(11)
                    .color(c.text_tertiary),
                "Seek ±5s (Left / Right)",
                tooltip::Position::Top,
            ),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let center = column![transport, progress]
            .spacing(5)
            .align_x(Alignment::Center)
            .width(Length::FillPortion(2));

        let mute_kind = if self.snap.volume <= 0.01 {
            IconKind::VolumeMute
        } else if self.snap.volume < 0.5 {
            IconKind::VolumeLow
        } else {
            IconKind::VolumeHigh
        };
        let format_active = self.right_panel == RightPanelKind::FormatDetails;
        let dock_canvas_active = self.right_panel == RightPanelKind::Canvas;
        let queue_active = self.right_panel == RightPanelKind::Queue;
        let eq_active = self.right_panel == RightPanelKind::Equalizer;
        let lyrics_active = self.right_panel == RightPanelKind::Lyrics;
        let np_active = self.nav == NavDestination::NowPlaying;
        let dock_jam_active = self.jam_snap.phase == JamPhase::Active;
        let dock_jam_highlighted = self.nav == NavDestination::Jam || dock_jam_active;
        let dock_jam_fg = if dock_jam_highlighted {
            c.accent
        } else {
            c.text_secondary
        };
        let dock_jam_content: Element<'_, Message> = if dock_jam_active {
            icon_label(IconKind::Dot, "Jam", 8.0, 10.0, dock_jam_fg)
        } else {
            text("Jam").size(11).color(dock_jam_fg).into()
        };

        let right = row![
            with_shortcut_tip(
                c,
                button(
                    text(&self.snap.quality_badge)
                        .size(10)
                        .color(if format_active { c.accent } else { c.text_secondary }),
                )
                .padding([5, 9])
                .on_press(Message::ToggleFormatDetails)
                .style(chip_button_style(c, format_active)),
                "Audio Format & Signal Path",
                tooltip::Position::Top,
            ),
            with_shortcut_tip(
                c,
                button(ui_icon(
                    IconKind::Sparkles,
                    14.0,
                    if dock_canvas_active { c.accent } else { c.text_secondary },
                ))
                .padding([6, 8])
                .on_press(Message::ToggleCanvas)
                .style(ghost_button_style(c, dock_canvas_active)),
                "Toggle Visualizer Canvas (V)",
                tooltip::Position::Top,
            ),
            with_shortcut_tip(
                c,
                button(dock_jam_content)
                    .padding([5, 8])
                    .on_press(Message::Navigate(NavDestination::Jam))
                    .style(ghost_button_style(c, dock_jam_highlighted)),
                "Jam Session",
                tooltip::Position::Top,
            ),
            with_shortcut_tip(
                c,
                button(
                    text("Queue")
                        .size(11)
                        .color(if queue_active { c.accent } else { c.text_secondary }),
                )
                .padding([5, 8])
                .on_press(Message::ToggleQueue)
                .style(ghost_button_style(c, queue_active)),
                "Toggle Queue (Q)",
                tooltip::Position::Top,
            ),
            with_shortcut_tip(
                c,
                button(
                    text("EQ")
                        .size(11)
                        .color(if eq_active { c.accent } else { c.text_secondary }),
                )
                .padding([5, 8])
                .on_press(Message::ToggleEqualizer)
                .style(ghost_button_style(c, eq_active)),
                "Toggle Equalizer (E)",
                tooltip::Position::Top,
            ),
            with_shortcut_tip(
                c,
                button(
                    text("Lyrics")
                        .size(11)
                        .color(if lyrics_active { c.accent } else { c.text_secondary }),
                )
                .padding([5, 8])
                .on_press(Message::ToggleLyrics)
                .style(ghost_button_style(c, lyrics_active)),
                "Toggle Lyrics (Ctrl+L)",
                tooltip::Position::Top,
            ),
            with_shortcut_tip(
                c,
                button(ui_icon(mute_kind, 15.0, c.text_secondary))
                    .padding([6, 7])
                    .on_press(Message::ToggleMute)
                    .style(ghost_button_style(c, false)),
                "Mute / Unmute (M) · Vol (Ctrl+Up/Down)",
                tooltip::Position::Top,
            ),
            slider(0.0..=1.0, self.snap.volume, Message::VolumeChanged)
                .step(0.01_f32)
                .style(slider_style(c))
                .width(Length::Fixed(78.0)),
            with_shortcut_tip(
                c,
                button(ui_icon(
                    IconKind::Expand,
                    14.0,
                    if np_active { c.accent } else { c.text_secondary },
                ))
                .padding([6, 8])
                .on_press(if np_active {
                    Message::NavBack
                } else {
                    Message::Navigate(NavDestination::NowPlaying)
                })
                .style(ghost_button_style(c, np_active)),
                "Toggle Now Playing (F11)",
                tooltip::Position::Top,
            ),
        ]
        .spacing(4)
        .align_y(Alignment::Center);

        let dock_row = row![
            container(left).width(Length::FillPortion(1)),
            center,
            container(right)
                .width(Length::FillPortion(1))
                .align_x(Alignment::End),
        ]
        .spacing(12)
        .align_y(Alignment::Center);

        let (dock_h, dock_pad) = match mini {
            MiniPlayerStyle::Compact => (70.0, [6, 14]),
            MiniPlayerStyle::Card => (92.0, [12, 22]),
            _ => (86.0, [10, 18]),
        };

        let styled = container(dock_row)
            .width(Length::Fill)
            .height(Length::Fixed(dock_h))
            .padding(dock_pad);

        match mini {
            MiniPlayerStyle::Ambient => styled
                .style(move |_| {
                    let tint = lerp_color(c.dock_bg, c.accent, 0.14);
                    let border = Color { a: 0.42, ..c.accent };
                    box_style(tint, border, 16.0)
                })
                .into(),
            MiniPlayerStyle::Card => styled
                .style(move |_| {
                    let mut st = dock_style(c)(&iced::Theme::Dark);
                    st.border.radius = 18.0.into();
                    st.border.width = 1.2;
                    st
                })
                .into(),
            _ => styled.style(dock_style(c)).into(),
        }
    }

    fn view_command_palette(&self, c: UiColors) -> Element<'_, Message> {
        let q = self.command_query.to_lowercase();
        let mut list = Column::new().spacing(6);
        let destinations = [
            NavDestination::Home,
            NavDestination::Search,
            NavDestination::Stats,
            NavDestination::LikedSongs,
            NavDestination::Podcasts,
            NavDestination::Playlists,
            NavDestination::Library,
            NavDestination::Jam,
            NavDestination::Settings,
            NavDestination::NowPlaying,
        ];
        for dest in destinations {
            if q.is_empty() || dest.label().to_lowercase().contains(&q) {
                list = list.push(
                    button(text(format!("Go to {}", dest.label())).size(13))
                        .width(Length::Fill)
                        .padding([8, 12])
                        .on_press(Message::Navigate(dest))
                        .style(nav_button_style(c, false)),
                );
            }
        }

        let card = container(
            column![
                row![
                    text("Command Palette").size(14).color(c.text_primary),
                    horizontal_space(),
                    button(text("Esc").size(11))
                        .padding([3, 9])
                        .on_press(Message::ToggleCommandPalette)
                        .style(ghost_button_style(c, false)),
                ]
                .align_y(Alignment::Center),
                text_input("Type a destination...", &self.command_query)
                    .on_input(Message::CommandQueryChanged)
                    .padding(10)
                    .style(input_style(c)),
                scrollable(list).style(scrollable_style(c)),
            ]
            .spacing(10),
        )
        .width(Length::Fixed(460.0))
        .max_height(380.0)
        .padding(16)
        .style(modal_style(c, 14.0));

        container(card)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::Center)
            .padding(80)
            .style(move |_| container::Style {
                background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.55))),
                border: Border::default(),
                ..Default::default()
            })
            .into()
    }

    fn view_track_context_menu(
        &self,
        c: UiColors,
        menu: &crate::TrackContextMenu,
    ) -> Element<'_, Message> {
        let track = &menu.track;
        let mut items = Column::new().spacing(3);

        let menu_item = |icon: Option<(IconKind, f32, Color)>, label: String, msg: Message| {
            let content: Element<'_, Message> = if let Some((kind, sz, col)) = icon {
                row![ui_icon(kind, sz, col), uni_text(label).size(13)]
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .into()
            } else {
                uni_text(label).size(13).into()
            };
            button(content)
                .width(Length::Fill)
                .padding([7, 12])
                .on_press(msg)
                .style(nav_button_style(c, false))
        };

        items = items.push(menu_item(
            Some((IconKind::Play, 13.0, c.text_primary)),
            "Play Now".into(),
            Message::PlayTrack(Arc::clone(&menu.queue), menu.index),
        ));
        items = items.push(menu_item(
            Some((IconKind::SkipNext, 13.0, c.text_secondary)),
            "Play Next".into(),
            Message::PlayNext(track.clone()),
        ));
        items = items.push(menu_item(
            Some((IconKind::QueueList, 13.0, c.text_secondary)),
            "Add to Queue".into(),
            Message::QueueTrack(track.clone()),
        ));
        items = items.push(menu_item(
            Some((IconKind::Sparkles, 13.0, c.text_secondary)),
            "Start Station (30 songs)".into(),
            Message::StartSongStation(track.clone()),
        ));
        let is_liked_item = self.is_liked(track);
        items = items.push(menu_item(
            Some((
                if is_liked_item {
                    IconKind::HeartFilled
                } else {
                    IconKind::HeartOutline
                },
                13.0,
                if is_liked_item { c.accent } else { c.text_secondary },
            )),
            if is_liked_item {
                "Remove from Liked Songs".into()
            } else {
                "Save to Liked Songs".into()
            },
            Message::ToggleLike(track.clone()),
        ));
        items = items.push(
            container(Space::with_height(1))
                .width(Length::Fill)
                .style(move |_| box_style(Color { a: 0.25, ..c.outline_soft }, Color::TRANSPARENT, 0.0)),
        );
        items = items.push(menu_item(
            Some((
                if menu.playlist_sublist_open {
                    IconKind::ChevronDown
                } else {
                    IconKind::ChevronRight
                },
                13.0,
                c.text_secondary,
            )),
            "Add to Playlist".into(),
            Message::ToggleContextPlaylistSublist,
        ));

        if menu.playlist_sublist_open {
            if self.playlists.is_empty() {
                items = items.push(menu_item(
                    None,
                    "   + New Liked & Saved".into(),
                    Message::AddTrackToFirstPlaylist(track.clone()),
                ));
            } else {
                for pl in self.playlists.iter().take(6) {
                    items = items.push(menu_item(
                        Some((IconKind::Dot, 8.0, c.text_tertiary)),
                        pl.title.clone(),
                        Message::AddTrackToPlaylist(pl.id, track.clone()),
                    ));
                }
            }
        }

        if track.playback_url.is_empty() {
            items = items.push(menu_item(
                Some((IconKind::Download, 13.0, c.text_secondary)),
                "Download Track".into(),
                Message::DownloadTrack(track.clone()),
            ));
        }
        items = items.push(menu_item(
            Some((IconKind::Palette, 13.0, c.text_secondary)),
            "Set Custom Cover".into(),
            Message::PickTrackCover(track.clone()),
        ));
        if self.custom_track_covers.contains_key(&track.queue_key()) {
            items = items.push(menu_item(
                Some((IconKind::Refresh, 13.0, c.text_secondary)),
                "Reset Custom Cover".into(),
                Message::ClearTrackCover(track.clone()),
            ));
        }
        items = items.push(menu_item(
            Some((IconKind::Disc, 13.0, c.text_secondary)),
            "Go to Album".into(),
            Message::GoToAlbumOfTrack(track.clone()),
        ));
        items = items.push(menu_item(
            Some((IconKind::Lyrics, 13.0, c.text_secondary)),
            "Go to Artist".into(),
            Message::GoToArtistOfTrack(track.clone()),
        ));
        items = items.push(
            container(Space::with_height(1))
                .width(Length::Fill)
                .style(move |_| box_style(Color { a: 0.25, ..c.outline_soft }, Color::TRANSPARENT, 0.0)),
        );
        items = items.push(menu_item(
            Some((IconKind::Close, 13.0, c.text_secondary)),
            "Don't Recommend".into(),
            Message::ExcludeTrack(track.clone()),
        ));

        let panel = container(items)
            .width(Length::Fixed(230.0))
            .padding(6)
            .style(modal_style(c, 12.0));

        let max_x = (self.window_size.width - 248.0).max(200.0);
        let max_y = (self.window_size.height - 460.0).max(100.0);
        let x = menu.position.x.clamp(12.0, max_x);
        let y = menu.position.y.clamp(12.0, max_y);

        let positioned = container(panel)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(Padding {
                top: y,
                left: x,
                right: 0.0,
                bottom: 0.0,
            });

        mouse_area(positioned)
            .on_press(Message::CloseTrackMenu)
            .on_right_press(Message::CloseTrackMenu)
            .into()
    }
}

fn format_collection_duration(tracks: &[PlayableTrack]) -> String {
    let total_ms: u64 = tracks.iter().map(|t| t.duration_ms).sum();
    let total_min = total_ms / 60_000;
    if total_min == 0 {
        return String::new();
    }
    let hr = total_min / 60;
    let rem = total_min % 60;
    if hr > 0 && rem > 0 {
        format!("{hr} hr {rem} min")
    } else if hr > 0 {
        format!("{hr} hr")
    } else {
        format!("{rem} min")
    }
}

fn format_stats_duration(ms: i64) -> String {
    let mins = (ms.max(0) / 60_000) as u64;
    if mins < 60 {
        format!("{mins}m")
    } else {
        let h = mins / 60;
        let m = mins % 60;
        if m == 0 {
            format!("{h}h")
        } else {
            format!("{h}h {m}m")
        }
    }
}

fn format_hour_12(hr: u8) -> String {
    let h = hr % 24;
    let suffix = if h >= 12 { "PM" } else { "AM" };
    let h12 = match h % 12 {
        0 => 12,
        x => x,
    };
    format!("{h12}:00 {suffix}")
}

fn format_clock_12(time_24: &str) -> String {
    let mut parts = time_24.split(':');
    let Ok(h) = parts.next().unwrap_or("0").parse::<u8>() else {
        return time_24.to_string();
    };
    let m = parts.next().unwrap_or("00");
    let suffix = if h >= 12 { "PM" } else { "AM" };
    let h12 = match h % 12 {
        0 => 12,
        x => x,
    };
    format!("{h12}:{m} {suffix}")
}

fn format_relative_ms(played_at_ms: i64) -> String {
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let diff_sec = ((now_ms - played_at_ms).max(0)) / 1000;
    if diff_sec < 60 {
        "just now".to_string()
    } else if diff_sec < 3600 {
        format!("{}m ago", diff_sec / 60)
    } else if diff_sec < 86_400 {
        format!("{}h ago", diff_sec / 3600)
    } else {
        format!("{}d ago", diff_sec / 86_400)
    }
}
