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
    NavDestination, NowPlayingStyle, PlayableTrack, RepeatMode, SettingsSection, ThemeVariant,
};
use lastwave_innertube::YouTubeMusicEntity;
use lastwave_services::{
    JAM_MODE_HOST_ONLY, JAM_STATIONS, JamPhase, ListenBrainzRange, LyricLine, LyricsProviderId,
    normalize_lb_server, split_syllable_chars,
};

use crate::icons::{IconKind, icon_label, ui_icon};
use crate::theme::{
    UiColors, ambient_stage_style, art_frame_style, box_style, card_button_style,
    chip_button_style, dock_style, ghost_button_style, input_style, lerp_color, lyric_card_style,
    menu_style, modal_style, nav_button_style, on_accent, panel_style, pick_list_style,
    pill_button_style, primary_circle_button_style, resize_handle_style, scrollable_style,
    shell_style, slider_style, topbar_style, track_row_button_style,
};
use crate::{
    DetailView, LastWaveApp, Message, ResizeTarget, RightPanelKind, RowTrackAction, SearchFilter,
    TrackQueue, format_ms,
};

const TRACK_ROW_HEIGHT: f32 = 58.0;
const TRACK_ROW_SPACING: f32 = 6.0;
const TRACK_ROW_PITCH: f32 = TRACK_ROW_HEIGHT + TRACK_ROW_SPACING;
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

        let top_bar = self.view_top_bar(c);
        let rail = self.view_rail(c);
        let main_content = self.view_main_content(c);

        let mut center_row = row![].spacing(if is_glass { 4.0 } else { 0.0 });
        if self.rail_expanded {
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
            .padding(20);
        let main_pane = if is_glass {
            main_pane.style(panel_style(c, c.surface, 14.0))
        } else {
            main_pane.style(move |_| box_style(Color::TRANSPARENT, Color::TRANSPARENT, 0.0))
        };
        center_row = center_row.push(main_pane);

        if self.right_panel != RightPanelKind::None {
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
            let panel: Element<'_, Message> = match self.right_panel {
                RightPanelKind::Equalizer => self.view_eq_panel(c),
                RightPanelKind::Queue => self.view_queue_panel(c),
                RightPanelKind::Lyrics => self.view_lyrics_panel(c),
                RightPanelKind::FormatDetails => self.view_format_details_panel(c),
                RightPanelKind::Canvas => self.view_canvas_panel(c),
                RightPanelKind::None => Space::new(0, 0).into(),
            };
            center_row = center_row.push(panel);
        }

        let dock = container(self.view_player_dock(c))
            .padding(Padding {
                top: 0.0,
                right: if is_glass { 0.0 } else { 8.0 },
                bottom: if is_glass { 0.0 } else { 8.0 },
                left: if is_glass { 0.0 } else { 8.0 },
            });

        let base = column![
            top_bar,
            container(center_row).height(Length::Fill),
            dock,
        ]
        .spacing(if is_glass { 8.0 } else { 4.0 })
        .width(Length::Fill)
        .height(Length::Fill);

        let root = container(base)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(if is_glass { 8 } else { 0 })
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
            text("RustWave").size(16).color(c.text_primary),
            container(text("RUST").size(9).color(c.accent))
                .padding([2, 7])
                .style(move |_| box_style(
                    Color { a: 0.14, ..c.accent },
                    Color::TRANSPARENT,
                    999.0,
                )),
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
        let rail_w = self.prefs.lw_rail_width.clamp(160.0, 340.0);
        let is_glass = c.vibe == lastwave_core::UiVibe::Glass;
        let mut col = Column::new().spacing(3).width(Length::Fill);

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
                    text(label).size(13).color(nav_fg(c, active)),
                ]
                .spacing(9)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([8, 10])
            .on_press(Message::Navigate(dest))
            .style(nav_button_style(c, active))
            .into()
        };

        let sections: &[(&str, &[NavDestination])] = &[
            ("LISTEN", &NavDestination::RAIL_LISTEN),
            ("COLLECTIONS", &NavDestination::RAIL_COLLECTION),
            ("OFFLINE", &NavDestination::RAIL_OFFLINE),
        ];
        for (title, items) in sections {
            col = col.push(
                container(text(*title).size(10).color(c.text_tertiary)).padding([10, 12]),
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
        }
        col = col.push(vertical_space());
        col = col.push(
            container(text("SYSTEM").size(10).color(c.text_tertiary)).padding([8, 12]),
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

    fn artwork_widget(&self, c: UiColors, url: &str, size: f32) -> Element<'_, Message> {
        let radius = if size >= 80.0 { 10.0 } else { 7.0 };
        if let Some(handle) = self.artwork_cache.get(url) {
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

        let art = self.artwork_widget(c, &track.artwork_url, 42.0);
        let dur = if track.duration_ms > 0 {
            format_ms(track.duration_ms)
        } else {
            String::new()
        };

        let title_color = if is_current { c.accent } else { c.text_primary };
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

    fn view_home(&self, c: UiColors) -> Element<'_, Message> {
        let mut col = Column::new().spacing(22);
        col = col.push(
            row![
                column![
                    text("Home").size(28).color(c.text_primary),
                    text("YouTube Music discovery, audiophile lossless pipeline & local library")
                        .size(12)
                        .color(c.text_secondary),
                ]
                .spacing(4),
                horizontal_space(),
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
            .align_y(Alignment::Center),
        );

        if self.home_loading {
            col = col.push(text("Loading YouTube Music shelves...").size(14).color(c.text_secondary));
        } else if let Some(err) = &self.home_error {
            col = col.push(
                container(
                    column![
                        text("Could not reach YouTube Music Home feed").size(14).color(c.warn),
                        text(err).size(12).color(c.text_secondary),
                        text("You can still play local files in Library or search when online.")
                            .size(12)
                            .color(c.text_tertiary),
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
                        let art = self.artwork_widget(c, &t.artwork_url, 136.0);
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
        let header = column![
            back_pill_btn(c, Message::BackFromDetail),
            row![
                self.artwork_widget(c, &album.artwork_url, 120.0),
                column![
                    uni_text(&album.title).size(22).color(c.text_primary),
                    uni_text(&album.artist).size(14).color(c.text_secondary),
                    text(format!("{} tracks", album.tracks.len()))
                        .size(12)
                        .color(c.text_tertiary),
                ]
                .spacing(6),
            ]
            .spacing(16)
            .align_y(Alignment::Center),
        ]
        .spacing(12);
        column![header, self.view_track_list_scrollable(c, &self.detail_queue)]
            .spacing(14)
            .height(Length::Fill)
            .into()
    }

    fn view_artist_detail<'a>(
        &'a self,
        c: UiColors,
        artist: &'a lastwave_innertube::YtArtistPage,
    ) -> Element<'a, Message> {
        let header = column![
            back_pill_btn(c, Message::BackFromDetail),
            row![
                self.artwork_widget(c, &artist.artwork_url, 108.0),
                column![
                    uni_text(&artist.name).size(24).color(c.text_primary),
                    text("Top Songs").size(14).color(c.text_secondary),
                ]
                .spacing(4),
            ]
            .spacing(16)
            .align_y(Alignment::Center),
        ]
        .spacing(12);
        column![header, self.view_track_list_scrollable(c, &self.detail_queue)]
            .spacing(14)
            .height(Length::Fill)
            .into()
    }

    fn view_playlist_detail<'a>(
        &'a self,
        c: UiColors,
        pl: &'a lastwave_innertube::YouTubePlaylistResult,
    ) -> Element<'a, Message> {
        let play_all: Element<'a, Message> = if !self.detail_queue.is_empty() {
            button(icon_label(IconKind::Play, "Play All", 14.0, 13.0, pill_fg(c, true)))
                .padding([9, 16])
                .style(pill_button_style(c, true))
                .on_press(Message::PlayTrack(Arc::clone(&self.detail_queue), 0))
                .into()
        } else {
            Space::new(0, 0).into()
        };
        let header = column![
            back_pill_btn(c, Message::BackFromDetail),
            row![
                self.artwork_widget(c, &pl.artwork_url, 112.0),
                column![
                    uni_text(&pl.title).size(22).color(c.text_primary),
                    uni_text(&pl.author).size(14).color(c.text_secondary),
                    text(format!("{} tracks", pl.tracks.len()))
                        .size(12)
                        .color(c.text_tertiary),
                ]
                .spacing(4)
                .width(Length::Fill),
                play_all,
            ]
            .spacing(16)
            .align_y(Alignment::Center),
        ]
        .spacing(12);
        column![header, self.view_track_list_scrollable(c, &self.detail_queue)]
            .spacing(14)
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
        let play_all: Element<'_, Message> = if !queue.is_empty() {
            button(icon_label(IconKind::Play, "Play All", 14.0, 13.0, pill_fg(c, true)))
                .padding([9, 16])
                .style(pill_button_style(c, true))
                .on_press(Message::PlayTrack(Arc::clone(queue), 0))
                .into()
        } else {
            Space::new(0, 0).into()
        };
        let header = row![
            back_pill_btn(c, Message::BackFromDetail),
            column![
                uni_text(&pl.title).size(22).color(c.text_primary),
                uni_text(format!("{} · {} tracks", pl.subtitle, pl.tracks.len()))
                    .size(12)
                    .color(c.text_secondary),
            ]
            .spacing(2)
            .width(Length::Fill),
            play_all,
        ]
        .spacing(14)
        .align_y(Alignment::Center);

        column![header, self.view_track_list_scrollable(c, queue)]
            .spacing(14)
            .height(Length::Fill)
            .into()
    }

    fn view_stats(&self, c: UiColors) -> Element<'_, Message> {
        let total_mins = self.stats.total_duration_ms / 60_000;
        let stat_card = |label: &'static str, val: String| {
            container(
                column![
                    text(val).size(26).color(c.text_primary),
                    text(label).size(12).color(c.text_secondary),
                ]
                .spacing(4),
            )
            .padding(16)
            .width(Length::FillPortion(1))
            .style(panel_style(c, c.surface_raised, 14.0))
        };

        let summary_row = row![
            stat_card("Total Plays", self.stats.total_plays.to_string()),
            stat_card("Listening Time", format!("{total_mins} min")),
            stat_card("Unique Artists", self.stats.unique_artists.to_string()),
            stat_card("Unique Tracks", self.stats.unique_tracks.to_string()),
        ]
        .spacing(12);

        let mut top_artists_col = Column::new().spacing(6);
        top_artists_col = top_artists_col.push(text("Top Artists").size(16).color(c.text_primary));
        for (i, (artist, cnt)) in self.stats.top_artists.iter().take(10).enumerate() {
            top_artists_col = top_artists_col.push(
                row![
                    uni_text(format!("{}. {}", i + 1, artist)).size(13).color(c.text_primary),
                    horizontal_space(),
                    text(format!("{cnt} plays")).size(12).color(c.text_secondary),
                ]
            );
        }

        let mut top_tracks_col = Column::new().spacing(6);
        top_tracks_col = top_tracks_col.push(text("Top Tracks").size(16).color(c.text_primary));
        for (i, (title, artist, cnt)) in self.stats.top_tracks.iter().take(10).enumerate() {
            top_tracks_col = top_tracks_col.push(
                row![
                    uni_text(format!("{}. {} — {}", i + 1, title, artist))
                        .size(13)
                        .color(c.text_primary),
                    horizontal_space(),
                    text(format!("{cnt}")).size(12).color(c.text_secondary),
                ]
            );
        }

        let mut content = column![
            text("Listening Stats").size(26).color(c.text_primary),
            text("Tracked locally in SQLite (no external account required)")
                .size(13)
                .color(c.text_secondary),
            summary_row,
            row![
                container(top_artists_col)
                    .padding(16)
                    .width(Length::FillPortion(1))
                    .style(panel_style(c, c.surface_raised, 14.0)),
                container(top_tracks_col)
                    .padding(16)
                    .width(Length::FillPortion(1))
                    .style(panel_style(c, c.surface_raised, 14.0)),
            ]
            .spacing(12),
        ]
        .spacing(16);

        if !self.prefs.is_listenbrainz_connected() {
            content = content.push(
                container(
                    row![
                        column![
                            text("ListenBrainz Cloud Stats & History").size(15).color(c.text_primary),
                            text("Connect your ListenBrainz token in Settings -> Integrations to sync scrobbles, top artists/releases, and weekly playlists.")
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
                .style(panel_style(c, c.surface_raised, 14.0)),
            );
        } else {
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

            let mut lb_section = Column::new().spacing(12);
            lb_section = lb_section.push(
                column![
                    text("ListenBrainz Profile").size(20).color(c.text_primary),
                    uni_text(lb_sub).size(12).color(c.text_secondary),
                ]
                .spacing(2),
            );
            lb_section = lb_section.push(range_row);

            if let Some(ref err) = self.lb_stats_error {
                lb_section = lb_section.push(text(err).size(12).color(c.danger));
            }

            if let Some(ref lb) = self.lb_stats {
                let lb_summary = row![
                    stat_card("ListenBrainz Listens", lb.total_listens.to_string()),
                    stat_card("Artists", lb.total_artists.to_string()),
                    stat_card("Releases", lb.total_releases.to_string()),
                    stat_card("Recordings", lb.total_tracks.to_string()),
                ]
                .spacing(12);
                lb_section = lb_section.push(lb_summary);

                let mut lb_artists = Column::new().spacing(6);
                lb_artists = lb_artists.push(text("Top Artists").size(15).color(c.text_primary));
                if lb.top_artists.is_empty() {
                    lb_artists = lb_artists.push(
                        text("No artist stats for this range yet.")
                            .size(12)
                            .color(c.text_tertiary),
                    );
                } else {
                    for (i, a) in lb.top_artists.iter().take(10).enumerate() {
                        lb_artists = lb_artists.push(row![
                            uni_text(format!("{}. {}", i + 1, a.name))
                                .size(13)
                                .color(c.text_primary),
                            horizontal_space(),
                            text(format!("{} plays", a.listen_count))
                                .size(12)
                                .color(c.text_secondary),
                        ]);
                    }
                }

                let mut lb_releases = Column::new().spacing(6);
                lb_releases = lb_releases.push(text("Top Releases").size(15).color(c.text_primary));
                if lb.top_releases.is_empty() {
                    lb_releases = lb_releases.push(
                        text("No release stats for this range yet.")
                            .size(12)
                            .color(c.text_tertiary),
                    );
                } else {
                    for (i, r) in lb.top_releases.iter().take(10).enumerate() {
                        lb_releases = lb_releases.push(
                            row![
                                self.artwork_widget(c, &r.artwork_url, 28.0),
                                uni_text(format!("{}. {} — {}", i + 1, r.title, r.artist))
                                    .size(12)
                                    .color(c.text_primary)
                                    .wrapping(Wrapping::None),
                                horizontal_space(),
                                text(format!("{}", r.listen_count))
                                    .size(12)
                                    .color(c.text_secondary),
                            ]
                            .spacing(8)
                            .align_y(Alignment::Center),
                        );
                    }
                }

                lb_section = lb_section.push(
                    row![
                        container(lb_artists)
                            .padding(16)
                            .width(Length::FillPortion(1))
                            .style(panel_style(c, c.surface_raised, 14.0)),
                        container(lb_releases)
                            .padding(16)
                            .width(Length::FillPortion(1))
                            .style(panel_style(c, c.surface_raised, 14.0)),
                    ]
                    .spacing(12),
                );

                let mut lb_tracks = Column::new().spacing(6);
                lb_tracks = lb_tracks.push(
                    text("Top Recordings (Click to Play)").size(15).color(c.text_primary),
                );
                if lb.top_tracks.is_empty() {
                    lb_tracks = lb_tracks.push(
                        text("No recording stats for this range yet.")
                            .size(12)
                            .color(c.text_tertiary),
                    );
                } else {
                    for (i, t) in lb.top_tracks.iter().take(10).enumerate() {
                        lb_tracks = lb_tracks.push(
                            button(
                                row![
                                    self.artwork_widget(c, &t.artwork_url, 28.0),
                                    uni_text(format!("{}. {} — {}", i + 1, t.title, t.artist))
                                        .size(12)
                                        .color(c.text_primary)
                                        .wrapping(Wrapping::None),
                                    horizontal_space(),
                                    text(format!("{}", t.listen_count))
                                        .size(12)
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
                }

                let mut lb_recent = Column::new().spacing(6);
                lb_recent = lb_recent.push(
                    text("Recent Listens (Click to Play)").size(15).color(c.text_primary),
                );
                if lb.recent.is_empty() {
                    lb_recent = lb_recent.push(
                        text("No recent listens recorded yet.")
                            .size(12)
                            .color(c.text_tertiary),
                    );
                } else {
                    for item in lb.recent.iter().take(10) {
                        lb_recent = lb_recent.push(
                            button(
                                row![
                                    self.artwork_widget(c, &item.artwork_url, 28.0),
                                    column![
                                        uni_text(&item.title)
                                            .size(12)
                                            .color(c.text_primary)
                                            .wrapping(Wrapping::None),
                                        uni_text(if item.album.is_empty() {
                                            item.artist.clone()
                                        } else {
                                            format!("{} · {}", item.artist, item.album)
                                        })
                                        .size(11)
                                        .color(c.text_secondary)
                                        .wrapping(Wrapping::None),
                                    ]
                                    .spacing(1)
                                    .width(Length::Fill)
                                    .clip(true),
                                ]
                                .spacing(8)
                                .align_y(Alignment::Center),
                            )
                            .width(Length::Fill)
                            .padding([4, 6])
                            .on_press(Message::PlayTrackDirect(item.to_playable_track()))
                            .style(ghost_button_style(c, false)),
                        );
                    }
                }

                lb_section = lb_section.push(
                    row![
                        container(lb_tracks)
                            .padding(16)
                            .width(Length::FillPortion(1))
                            .style(panel_style(c, c.surface_raised, 14.0)),
                        container(lb_recent)
                            .padding(16)
                            .width(Length::FillPortion(1))
                            .style(panel_style(c, c.surface_raised, 14.0)),
                    ]
                    .spacing(12),
                );
            } else if self.lb_stats_loading {
                lb_section = lb_section.push(
                    text("Loading ListenBrainz profile & stats...")
                        .size(13)
                        .color(c.text_secondary),
                );
            }

            content = content.push(lb_section);
        }

        scrollable(content).style(scrollable_style(c)).into()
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
            col = col.push(
                row![
                    button(
                        row![
                            column![
                                uni_text(&pl.title).size(15).color(c.text_primary),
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
                        .align_y(Alignment::Center),
                    )
                    .width(Length::Fill)
                    .padding(12)
                    .on_press(Message::OpenSavedPlaylist(pl.id))
                    .style(card_button_style(c)),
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
                text("Local Library & Downloads").size(26).color(c.text_primary),
                horizontal_space(),
                button(text("Rescan Folders").size(12))
                    .padding([8, 14])
                    .on_press(Message::ScanLocalLibrary)
                    .style(pill_button_style(c, false)),
            ]
            .align_y(Alignment::Center),
        );

        col = col.push(
            row![
                text_input("Add local music folder path (e.g. /home/user/Music)...", &self.local_folder_input)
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

        if !self.downloaded_queue.is_empty() {
            col = col.push(text("Downloaded Tracks").size(18).color(c.text_primary));
            for (idx, t) in self.downloaded_queue.iter().take(12).enumerate() {
                col = col.push(self.view_track_row(c, t, &self.downloaded_queue, idx));
            }
        }

        col = col.push(
            text(format!("Local Files ({})", self.local_queue.len()))
                .size(18)
                .color(c.text_primary),
        );
        col = col.push(self.view_track_list_scrollable(c, &self.local_queue));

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
                    text("Nothing Playing").size(24).color(c.text_primary),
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

        let next_np_style = match self.prefs.lw_now_playing_style {
            NowPlayingStyle::FullBleed => NowPlayingStyle::Minimal,
            NowPlayingStyle::Minimal => NowPlayingStyle::Immersive,
            NowPlayingStyle::Immersive => NowPlayingStyle::FullBleed,
        };
        let np_style_label = match self.prefs.lw_now_playing_style {
            NowPlayingStyle::FullBleed => "Full-Bleed",
            NowPlayingStyle::Minimal => "Minimal",
            NowPlayingStyle::Immersive => "Immersive",
        };

        let header_bar = row![
            with_shortcut_tip(
                c,
                button(icon_label(IconKind::Back, "Back", 13.0, 12.0, c.text_primary))
                    .padding([6, 12])
                    .on_press(Message::NavBack)
                    .style(ghost_button_style(c, false)),
                "Back (Esc / Alt+Left)",
                tooltip::Position::Bottom,
            ),
            text("NOW PLAYING").size(11).color(c.text_tertiary),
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
            button(text(format!("Style: {np_style_label}")).size(11))
                .padding([5, 11])
                .on_press(Message::SelectNowPlayingStyle(next_np_style))
                .style(chip_button_style(c, false)),
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        let art_card = container(self.artwork_widget(c, &track.artwork_url, 320.0))
            .padding(6)
            .style(art_frame_style(c, 16.0));

        let mut meta_left = column![
            uni_text(&track.title).size(24).color(c.text_primary),
            uni_text(&track.artist).size(15).color(c.text_secondary),
        ]
        .spacing(4)
        .width(Length::Fill);
        if !track.album.is_empty() {
            meta_left = meta_left.push(uni_text(&track.album).size(12).color(c.text_tertiary));
        }

        let left = column![
            vertical_space(),
            art_card,
            row![
                meta_left,
                with_shortcut_tip(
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
                ),
            ]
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
        .spacing(14)
        .align_x(Alignment::Center)
        .width(Length::FillPortion(left_pct))
        .height(Length::Fill);

        let resizing_np = self.resizing == Some(ResizeTarget::NowPlayingSplit);
        let split_handle = mouse_area(
            container(Space::new(Length::Fill, Length::Fill))
                .width(Length::Fixed(5.0))
                .height(Length::Fill)
                .style(resize_handle_style(c, resizing_np)),
        )
        .on_press(Message::StartResize(ResizeTarget::NowPlayingSplit))
        .interaction(iced::mouse::Interaction::ResizingHorizontally);

        let right = container(self.view_fullscreen_lyrics_stage(c))
            .width(Length::FillPortion(right_pct))
            .height(Length::Fill)
            .padding([14, 18])
            .style(panel_style(c, c.surface, 16.0));

        container(
            column![
                header_bar,
                row![left, split_handle, right]
                    .spacing(14)
                    .height(Length::Fill),
            ]
            .spacing(12)
            .height(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .padding([14, 18])
        .style(ambient_stage_style(c))
        .into()
    }

    fn view_fullscreen_lyrics_stage(&self, c: UiColors) -> Element<'_, Message> {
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
            text("Synced Lyrics").size(16).color(c.text_primary),
            container(text(sync_tag).size(9).color(c.accent))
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
                    "Resync",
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

        let body: Element<'_, Message> = if self.lyrics_loading {
            container(
                column![
                    text("Finding synced lyrics...").size(20).color(c.text_primary),
                    text("Racing 15 providers (LastWave, Apple Music, LRCLIB, lrc.red, BetterLyrics, LyricsPlus, Unison, Kugou)")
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
                let pos_ms = self.snap.position_ms as i64;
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
                    .spacing(10)
                    .width(Length::Fill)
                    .align_x(Alignment::Center);
                col = col.push(Space::with_height(self.lyrics_top_pad()));

                let mut flat_idx = 0usize;
                let mut prev_end_ms = 0_i64;
                let following = self.lyrics_auto_follow;

                for stanza in stanzas {
                    for group in &stanza.groups {
                        let line = &group.lead_line;
                        let is_break = flat_idx > 0 && (line.time_ms - prev_end_ms) > 4500;
                        if is_break {
                            col = col.push(
                                container(
                                    row![
                                        ui_icon(IconKind::Dot, 10.0, c.accent),
                                        ui_icon(IconKind::Dot, 10.0, c.accent),
                                        ui_icon(IconKind::Dot, 10.0, c.accent),
                                    ]
                                    .spacing(8)
                                    .align_y(Alignment::Center),
                                )
                                .padding([6, 0])
                                .width(Length::Fill)
                                .align_x(Alignment::Center),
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

                        let (font_px, alpha) = if is_active {
                            (25.0_f32, 1.0_f32)
                        } else if !following {
                            (18.0_f32, if is_past { 0.72 } else { 0.85 })
                        } else {
                            match dist {
                                1 => (19.0_f32, if is_past { 0.56 } else { 0.66 }),
                                2 => (16.5_f32, if is_past { 0.35 } else { 0.44 }),
                                3 => (15.5_f32, if is_past { 0.21 } else { 0.28 }),
                                _ => (14.5_f32, 0.12_f32),
                            }
                        };

                        let base_col = if is_active {
                            c.text_primary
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
                            true,
                        );

                        let mut block = Column::new()
                            .spacing(4)
                            .width(Length::Fill)
                            .align_x(Alignment::Center);
                        block = block.push(main_line);
                        if self.prefs.lw_romanize_lyrics && !line.transliteration.is_empty() {
                            block = block.push(
                                uni_text(line.transliteration.clone())
                                    .size((font_px * 0.62).max(11.0))
                                    .color(Color {
                                        a: (alpha * 0.85).max(0.2),
                                        ..c.text_tertiary
                                    })
                                    .align_x(iced::alignment::Horizontal::Center),
                            );
                        }
                        for bg in &group.background_sublines {
                            block = block.push(
                                uni_text(bg.text.clone())
                                    .size((font_px * 0.68).max(12.0))
                                    .color(Color {
                                        a: (alpha * 0.75).max(0.18),
                                        ..c.text_secondary
                                    })
                                    .align_x(iced::alignment::Horizontal::Center),
                            );
                        }

                        let target_ms = line.time_ms.max(0) as f32;
                        col = col.push(
                            container(
                                button(block)
                                    .width(Length::Fill)
                                    .padding([11, 18])
                                    .on_press(Message::SeekLyricLine(target_ms))
                                    .style(lyric_card_style(c, is_active)),
                            )
                            .max_width(600.0)
                            .width(Length::Fill),
                        );

                        prev_end_ms = line.time_ms + line.duration_ms.max(800);
                        flat_idx += 1;
                    }
                    col = col.push(Space::with_height(12));
                }

                col = col.push(Space::with_height(self.lyrics_bottom_pad()));

                let scroll_box = scrollable(col)
                    .id(self.lyrics_scroll_id.clone())
                    .on_scroll(Message::NowPlayingLyricsScrolled)
                    .height(Length::Fill)
                    .width(Length::Fill)
                    .style(scrollable_style(c));

                let fade_surface = Color {
                    a: 1.0,
                    ..c.surface
                };
                let top_fade = Canvas::new(LyricsFadeCanvas {
                    top: true,
                    surface: fade_surface,
                    cache: &self.top_fade_cache,
                })
                .width(Length::Fill)
                .height(Length::Fixed(58.0));

                let bottom_fade = column![
                    vertical_space(),
                    Canvas::new(LyricsFadeCanvas {
                        top: false,
                        surface: fade_surface,
                        cache: &self.bottom_fade_cache,
                    })
                    .width(Length::Fill)
                    .height(Length::Fixed(64.0)),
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
                            .size(18)
                            .line_height(1.55)
                            .color(c.text_primary)
                            .align_x(iced::alignment::Horizontal::Center),
                        Space::with_height(48),
                    ]
                    .width(Length::Fill)
                    .align_x(Alignment::Center),
                )
                .max_width(580.0);
                mouse_area(
                    scrollable(container(plain).width(Length::Fill).align_x(Alignment::Center))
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
            "Browsing full lyrics — drag/scroll freely or click Resync to lock center"
        } else {
            "Drag or scroll to browse full lyrics · Click any line to jump"
        };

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
            let lit_col = c.accent;
            let mut spans: Vec<Span<'_, Message, Font>> = Vec::new();
            let n_syl = line.syllables.len();
            for (s_idx, syl) in line.syllables.iter().enumerate() {
                let p = line.syllable_progress(s_idx, pos_ms);
                if self.prefs.lw_char_by_char_lyrics {
                    let (done, cur, rest, frac) = split_syllable_chars(&syl.text, p);
                    if !done.is_empty() {
                        spans.push(span(done.to_string()).color(lit_col).size(font_px));
                    }
                    if !cur.is_empty() {
                        spans.push(
                            span(cur.to_string())
                                .color(lerp_color(unlit, lit_col, frac))
                                .size(font_px + 1.0),
                        );
                    }
                    if !rest.is_empty() {
                        spans.push(span(rest.to_string()).color(unlit).size(font_px));
                    }
                } else {
                    let col_word = if p >= 0.99 {
                        lit_col
                    } else if p > 0.01 {
                        lerp_color(c.text_primary, lit_col, 0.72)
                    } else {
                        unlit
                    };
                    spans.push(span(syl.text.clone()).color(col_word).size(font_px));
                }

                let needs_space = s_idx + 1 < n_syl
                    && !syl.text.ends_with(char::is_whitespace)
                    && !line.syllables[s_idx + 1]
                        .text
                        .starts_with(char::is_whitespace);
                if needs_space {
                    spans.push(span(" ").size(font_px).color(unlit));
                }
            }
            rich_text::<Message, _, _>(spans).align_x(h_align).into()
        } else {
            uni_text(line.text.clone())
                .size(font_px)
                .color(base_col)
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
                        self.artwork_widget(c, &track.artwork_url, 220.0),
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
        let mut col = Column::new().spacing(8);
        col = col.push(
            row![
                text(format!("Queue ({})", self.snap.queue.len()))
                    .size(16)
                    .color(c.text_primary),
                horizontal_space(),
                button(text("Clear").size(11))
                    .padding([4, 10])
                    .on_press(Message::ClearQueue)
                    .style(chip_button_style(c, false)),
                close_icon_btn(c, Message::ToggleQueue),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        );

        let q_len = self.snap.queue.len();
        let win_start = if q_len > 100 {
            self.snap.queue_index.saturating_sub(25)
        } else {
            0
        };
        let win_end = (win_start + 100).min(q_len);
        if win_start > 0 {
            col = col.push(
                text(format!("... {win_start} earlier tracks ..."))
                    .size(11)
                    .color(c.text_tertiary),
            );
        }
        for (idx, t) in self.snap.queue[win_start..win_end]
            .iter()
            .enumerate()
            .map(|(offset, t)| (win_start + offset, t))
        {
            let active = idx == self.snap.queue_index;
            col = col.push(
                row![
                    button(
                        column![
                            uni_text(&t.title)
                                .size(13)
                                .color(if active { c.accent } else { c.text_primary }),
                            uni_text(&t.artist).size(11).color(c.text_secondary),
                        ]
                        .spacing(2),
                    )
                    .width(Length::Fill)
                    .padding([6, 8])
                    .on_press(Message::JumpQueue(idx))
                    .style(track_row_button_style(c, active)),
                    button(ui_icon(IconKind::Close, 12.0, c.text_tertiary))
                        .padding([6, 7])
                        .on_press(Message::RemoveQueue(idx))
                        .style(ghost_button_style(c, false)),
                ]
                .spacing(4)
                .align_y(Alignment::Center),
            );
        }

        container(scrollable(col).style(scrollable_style(c)))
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
                let pos_ms = self.snap.position_ms as i64;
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
            row![
                with_shortcut_tip(
                    c,
                    button(
                        row![
                            self.artwork_widget(c, &track.artwork_url, 50.0),
                            column![
                                uni_text(&track.title).size(13).color(c.text_primary),
                                uni_text(&track.artist).size(11).color(c.text_secondary),
                            ]
                            .spacing(2),
                        ]
                        .spacing(10)
                        .align_y(Alignment::Center),
                    )
                    .padding([4, 8])
                    .on_press(toggle_np_msg)
                    .style(nav_button_style(c, self.nav == NavDestination::NowPlaying)),
                    "Toggle Now Playing (F11)",
                    tooltip::Position::Top,
                ),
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
            .spacing(2)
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
                container(ui_icon(play_icon, 16.0, play_fg))
                    .width(Length::Fixed(38.0))
                    .height(Length::Fixed(38.0))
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

        container(dock_row)
            .width(Length::Fill)
            .height(Length::Fixed(86.0))
            .padding([10, 18])
            .style(dock_style(c))
            .into()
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
        let max_y = (self.window_size.height - 380.0).max(100.0);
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
