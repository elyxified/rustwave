use iced::widget::{button, container, pick_list, scrollable, slider, text_input, toggler};
use iced::{Background, Border, Color, Shadow, Vector};
use lastwave_core::{UiVibe, WavePalette};

pub fn lerp_color(a: Color, b: Color, t: f32) -> Color {
    let f = t.clamp(0.0, 1.0);
    Color::from_rgba(
        a.r + (b.r - a.r) * f,
        a.g + (b.g - a.g) * f,
        a.b + (b.b - a.b) * f,
        a.a + (b.a - a.a) * f,
    )
}

pub fn color_from_hex(hex: u32, alpha: f32) -> Color {
    let r = ((hex >> 16) & 0xFF) as f32 / 255.0;
    let g = ((hex >> 8) & 0xFF) as f32 / 255.0;
    let b = (hex & 0xFF) as f32 / 255.0;
    Color::from_rgba(r, g, b, alpha)
}

/// High-contrast foreground color (charcoal or white) for elements filled with `c.accent`.
pub fn on_accent(c: UiColors) -> Color {
    let lum = 0.2126 * c.accent.r + 0.7152 * c.accent.g + 0.0722 * c.accent.b;
    if lum > 0.46 {
        Color::from_rgb(0.06, 0.06, 0.08)
    } else {
        Color::WHITE
    }
}

#[derive(Clone, Copy)]
pub struct UiColors {
    pub bg: Color,
    #[allow(dead_code)]
    pub bg_deep: Color,
    pub surface: Color,
    pub surface_raised: Color,
    pub surface_overlay: Color,
    pub rail_bg: Color,
    pub dock_bg: Color,
    pub outline: Color,
    pub outline_soft: Color,
    pub text_primary: Color,
    pub text_secondary: Color,
    pub text_tertiary: Color,
    pub accent: Color,
    pub success: Color,
    pub warn: Color,
    pub danger: Color,
    pub is_light: bool,
    pub vibe: UiVibe,
}

impl From<WavePalette> for UiColors {
    fn from(p: WavePalette) -> Self {
        Self {
            bg: color_from_hex(p.background, 1.0),
            bg_deep: color_from_hex(p.background_deep, 1.0),
            surface: color_from_hex(p.surface, 1.0),
            surface_raised: color_from_hex(p.surface_raised, 1.0),
            surface_overlay: color_from_hex(p.surface_overlay, 1.0),
            rail_bg: color_from_hex(p.rail_bg, 1.0),
            dock_bg: color_from_hex(p.dock_bg, 0.96),
            outline: color_from_hex(p.outline, 1.0),
            outline_soft: color_from_hex(p.outline_soft, 1.0),
            text_primary: color_from_hex(p.text_primary, 1.0),
            text_secondary: color_from_hex(p.text_secondary, 1.0),
            text_tertiary: color_from_hex(p.text_tertiary, 1.0),
            accent: color_from_hex(p.accent, 1.0),
            success: color_from_hex(p.success, 1.0),
            warn: color_from_hex(p.warn, 1.0),
            danger: color_from_hex(p.danger, 1.0),
            is_light: p.is_light,
            vibe: UiVibe::Sleek,
        }
    }
}

fn is_glass(c: UiColors) -> bool {
    c.vibe == UiVibe::Glass
}

fn hairline_color(c: UiColors, strength: f32) -> Color {
    if is_glass(c) {
        let tint = if c.is_light {
            Color::WHITE
        } else {
            lerp_color(Color::WHITE, c.accent, 0.22)
        };
        Color {
            a: if c.is_light {
                (strength * 1.45).min(0.65)
            } else {
                (strength * 0.68).min(0.30)
            },
            ..tint
        }
    } else {
        Color {
            a: if c.is_light {
                (strength * 1.25).min(0.85)
            } else {
                strength.min(0.55)
            },
            ..c.outline_soft
        }
    }
}

fn glass_surface(c: UiColors, base: Color, alpha: f32, accent_mix: f32) -> Color {
    let tinted = lerp_color(base, c.accent, if c.is_light { accent_mix * 0.65 } else { accent_mix });
    Color { a: alpha, ..tinted }
}

fn soft_shadow(c: UiColors, y: f32, blur: f32, alpha: f32) -> Shadow {
    Shadow {
        color: Color {
            a: if c.is_light { alpha * 0.45 } else { alpha },
            ..Color::BLACK
        },
        offset: Vector::new(0.0, y),
        blur_radius: blur,
    }
}

fn accent_glow(c: UiColors, alpha: f32, blur: f32) -> Shadow {
    Shadow {
        color: Color { a: alpha, ..c.accent },
        offset: Vector::new(0.0, 2.0),
        blur_radius: blur,
    }
}

pub fn box_style(bg: Color, border_color: Color, radius: f32) -> container::Style {
    let border_w = if border_color.a <= 0.001 { 0.0 } else { 1.0 };
    container::Style {
        background: Some(Background::Color(bg)),
        border: Border {
            color: border_color,
            width: border_w,
            radius: radius.into(),
        },
        text_color: None,
        shadow: Shadow::default(),
    }
}

/// Root window backdrop: flat dark/light canvas in Sleek Minimal, atmospheric
/// accent-infused gradient in Ambient Glass so translucent panels have depth.
pub fn shell_style(c: UiColors) -> impl Fn(&iced::Theme) -> container::Style {
    move |_| {
        if is_glass(c) {
            let top = lerp_color(c.bg_deep, c.accent, if c.is_light { 0.14 } else { 0.22 });
            let mid = lerp_color(c.bg, c.accent, if c.is_light { 0.06 } else { 0.08 });
            let bot = lerp_color(c.bg_deep, c.surface_raised, 0.35);
            let grad = iced::gradient::Linear::new(iced::Radians(2.2))
                .add_stop(0.0, top)
                .add_stop(0.42, mid)
                .add_stop(1.0, bot);
            container::Style {
                background: Some(Background::from(grad)),
                border: Border::default(),
                text_color: None,
                shadow: Shadow::default(),
            }
        } else {
            container::Style {
                background: Some(Background::Color(c.bg)),
                border: Border::default(),
                text_color: None,
                shadow: Shadow::default(),
            }
        }
    }
}

/// Top window chrome bar style.
pub fn topbar_style(c: UiColors) -> impl Fn(&iced::Theme) -> container::Style {
    move |_| {
        let (bg, border, radius, shadow) = if is_glass(c) {
            (
                glass_surface(c, c.rail_bg, 0.66, 0.07),
                hairline_color(c, 0.28),
                12.0,
                soft_shadow(c, 4.0, 14.0, 0.20),
            )
        } else {
            (
                c.rail_bg,
                hairline_color(c, 0.24),
                10.0,
                Shadow::default(),
            )
        };
        container::Style {
            background: Some(Background::Color(bg)),
            border: Border {
                color: border,
                width: 1.0,
                radius: radius.into(),
            },
            text_color: None,
            shadow,
        }
    }
}

/// Elevated container surface for side panels, cards, settings groups, and banners.
pub fn panel_style(
    c: UiColors,
    base: Color,
    radius: f32,
) -> impl Fn(&iced::Theme) -> container::Style {
    move |_| {
        let (bg, border, shadow) = if is_glass(c) {
            (
                glass_surface(c, base, 0.64, 0.06),
                hairline_color(c, 0.30),
                soft_shadow(c, 6.0, 18.0, 0.24),
            )
        } else {
            (
                base,
                hairline_color(c, 0.26),
                if radius >= 10.0 {
                    soft_shadow(c, 3.0, 12.0, 0.16)
                } else {
                    Shadow::default()
                },
            )
        };
        container::Style {
            background: Some(Background::Color(bg)),
            border: Border {
                color: border,
                width: 1.0,
                radius: radius.into(),
            },
            text_color: None,
            shadow,
        }
    }
}

/// Floating bottom player dock with refined glass sheen or sleek minimal elevation.
pub fn dock_style(c: UiColors) -> impl Fn(&iced::Theme) -> container::Style {
    move |_| {
        let (bg, border, shadow) = if is_glass(c) {
            (
                glass_surface(c, c.dock_bg, 0.76, 0.08),
                hairline_color(c, 0.34),
                soft_shadow(c, -2.0, 22.0, 0.34),
            )
        } else {
            (
                c.dock_bg,
                hairline_color(c, 0.28),
                soft_shadow(c, -2.0, 16.0, 0.24),
            )
        };
        container::Style {
            background: Some(Background::Color(bg)),
            border: Border {
                color: border,
                width: 1.0,
                radius: 14.0.into(),
            },
            text_color: None,
            shadow,
        }
    }
}

/// Modal / popover container style (command palette, track context menu).
pub fn modal_style(c: UiColors, radius: f32) -> impl Fn(&iced::Theme) -> container::Style {
    move |_| {
        let (bg, border, shadow) = if is_glass(c) {
            (
                glass_surface(c, c.surface, 0.88, 0.08),
                hairline_color(c, 0.38),
                soft_shadow(c, 12.0, 32.0, 0.44),
            )
        } else {
            (
                c.surface,
                hairline_color(c, 0.45),
                soft_shadow(c, 12.0, 28.0, 0.38),
            )
        };
        container::Style {
            background: Some(Background::Color(bg)),
            border: Border {
                color: border,
                width: 1.0,
                radius: radius.into(),
            },
            text_color: None,
            shadow,
        }
    }
}

/// Subtle container style for album art frames & empty placeholders.
pub fn art_frame_style(c: UiColors, radius: f32) -> impl Fn(&iced::Theme) -> container::Style {
    move |_| {
        let bg = if is_glass(c) {
            glass_surface(c, c.surface_overlay, 0.52, 0.10)
        } else {
            lerp_color(c.surface_raised, c.surface_overlay, 0.6)
        };
        container::Style {
            background: Some(Background::Color(bg)),
            border: Border {
                color: hairline_color(c, 0.20),
                width: 1.0,
                radius: radius.into(),
            },
            text_color: None,
            shadow: soft_shadow(c, 4.0, 10.0, 0.18),
        }
    }
}

pub fn ambient_stage_style(c: UiColors) -> impl Fn(&iced::Theme) -> container::Style {
    move |_| {
        let glow_amt = if is_glass(c) {
            if c.is_light { 0.12 } else { 0.22 }
        } else if c.is_light {
            0.08
        } else {
            0.14
        };
        let glow = lerp_color(c.bg, c.accent, glow_amt);
        let mid = lerp_color(c.bg, c.surface_raised, 0.55);
        let grad = iced::gradient::Linear::new(iced::Radians(2.35))
            .add_stop(0.0, glow)
            .add_stop(0.42, mid)
            .add_stop(1.0, c.bg);
        container::Style {
            background: Some(Background::from(grad)),
            border: Border {
                color: hairline_color(c, 0.24),
                width: 1.0,
                radius: 16.0.into(),
            },
            text_color: None,
            shadow: soft_shadow(c, 6.0, 20.0, 0.22),
        }
    }
}

pub fn lyric_card_style(
    c: UiColors,
    active: bool,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_, status| {
        let hovered = matches!(status, button::Status::Hovered);
        let bg = if hovered {
            if c.is_light {
                Color { a: 0.06, ..Color::BLACK }
            } else {
                Color { a: 0.08, ..Color::WHITE }
            }
        } else {
            Color::TRANSPARENT
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: if active { c.text_primary } else { c.text_secondary },
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 10.0.into(),
            },
            shadow: Shadow::default(),
        }
    }
}

/// Spotify-inspired hero banner wash tinted smoothly by the album/playlist artwork color.
pub fn spotify_hero_style(
    c: UiColors,
    tint: Color,
) -> impl Fn(&iced::Theme) -> container::Style {
    move |_| {
        let top = lerp_color(
            c.surface_raised,
            tint,
            if c.is_light { 0.26 } else { 0.44 },
        );
        let mid = lerp_color(c.surface, tint, if c.is_light { 0.12 } else { 0.20 });
        let grad = iced::gradient::Linear::new(iced::Radians(std::f32::consts::FRAC_PI_2))
            .add_stop(0.0, top)
            .add_stop(0.68, mid)
            .add_stop(1.0, c.surface);
        container::Style {
            background: Some(Background::from(grad)),
            border: Border {
                color: hairline_color(c, 0.22),
                width: 1.0,
                radius: 16.0.into(),
            },
            text_color: None,
            shadow: soft_shadow(c, 6.0, 18.0, 0.22),
        }
    }
}

pub fn nav_button_style(
    c: UiColors,
    active: bool,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_, status| {
        let hovered = matches!(status, button::Status::Hovered);
        let bg = if active {
            if is_glass(c) {
                Color {
                    a: if c.is_light { 0.16 } else { 0.18 },
                    ..c.accent
                }
            } else {
                lerp_color(c.surface_overlay, c.accent, 0.12)
            }
        } else if hovered {
            Color {
                a: if is_glass(c) { 0.38 } else { 0.65 },
                ..c.surface_raised
            }
        } else {
            Color::TRANSPARENT
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: if active { c.text_primary } else { c.text_secondary },
            border: Border {
                color: if active && is_glass(c) {
                    Color {
                        a: 0.28,
                        ..c.accent
                    }
                } else {
                    Color::TRANSPARENT
                },
                width: if active && is_glass(c) { 1.0 } else { 0.0 },
                radius: 10.0.into(),
            },
            shadow: Shadow::default(),
        }
    }
}

/// Borderless icon/action toggle button that lights up subtly on hover or active state.
pub fn ghost_button_style(
    c: UiColors,
    active: bool,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_, status| {
        let hovered = matches!(status, button::Status::Hovered);
        let bg = if active {
            Color {
                a: if hovered { 0.24 } else { 0.16 },
                ..c.accent
            }
        } else if hovered {
            Color {
                a: if is_glass(c) { 0.42 } else { 0.68 },
                ..c.surface_overlay
            }
        } else {
            Color::TRANSPARENT
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: if active { c.accent } else { c.text_primary },
            border: Border {
                color: if active && is_glass(c) {
                    Color {
                        a: 0.28,
                        ..c.accent
                    }
                } else {
                    Color::TRANSPARENT
                },
                width: if active && is_glass(c) { 1.0 } else { 0.0 },
                radius: 10.0.into(),
            },
            shadow: Shadow::default(),
        }
    }
}

/// Primary circular Play/Pause CTA with soft ambient accent glow.
pub fn primary_circle_button_style(
    c: UiColors,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_, status| {
        let hovered = matches!(status, button::Status::Hovered);
        let bg = if hovered {
            lerp_color(c.accent, Color::WHITE, if c.is_light { 0.08 } else { 0.16 })
        } else {
            c.accent
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: on_accent(c),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 999.0.into(),
            },
            shadow: accent_glow(c, if hovered { 0.42 } else { 0.28 }, if hovered { 16.0 } else { 12.0 }),
        }
    }
}

pub fn pill_button_style(
    c: UiColors,
    filled: bool,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_, status| {
        let hovered = matches!(status, button::Status::Hovered);
        let bg = if filled {
            if hovered {
                lerp_color(c.accent, Color::WHITE, if c.is_light { 0.08 } else { 0.14 })
            } else {
                c.accent
            }
        } else if is_glass(c) {
            Color {
                a: if hovered { 0.66 } else { 0.44 },
                ..lerp_color(c.surface_raised, c.surface_overlay, if hovered { 1.0 } else { 0.0 })
            }
        } else if hovered {
            c.surface_overlay
        } else {
            c.surface_raised
        };
        let text_color = if filled {
            on_accent(c)
        } else {
            c.text_primary
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color,
            border: Border {
                color: if filled {
                    Color::TRANSPARENT
                } else {
                    hairline_color(c, if hovered { 0.45 } else { 0.26 })
                },
                width: if filled { 0.0 } else { 1.0 },
                radius: 999.0.into(),
            },
            shadow: if filled {
                accent_glow(c, 0.22, 10.0)
            } else {
                Shadow::default()
            },
        }
    }
}

/// Compact rounded badge/tab chip (`10px` radius) for toolbar filters and settings tabs.
pub fn chip_button_style(
    c: UiColors,
    active: bool,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_, status| {
        let hovered = matches!(status, button::Status::Hovered);
        let bg = if active {
            Color {
                a: if hovered { 0.24 } else { 0.18 },
                ..c.accent
            }
        } else if is_glass(c) {
            Color {
                a: if hovered { 0.56 } else { 0.34 },
                ..c.surface_raised
            }
        } else if hovered {
            c.surface_overlay
        } else {
            Color {
                a: 0.72,
                ..c.surface_raised
            }
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: if active { c.accent } else { c.text_secondary },
            border: Border {
                color: if active {
                    Color {
                        a: 0.36,
                        ..c.accent
                    }
                } else {
                    hairline_color(c, if hovered { 0.34 } else { 0.16 })
                },
                width: 1.0,
                radius: 10.0.into(),
            },
            shadow: Shadow::default(),
        }
    }
}

/// Borderless-at-rest track row style with smooth hover highlight and accent state.
pub fn track_row_button_style(
    c: UiColors,
    active: bool,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_, status| {
        let hovered = matches!(status, button::Status::Hovered);
        let bg = if active {
            let tint = lerp_color(c.surface_raised, c.accent, if hovered { 0.20 } else { 0.14 });
            if is_glass(c) {
                Color { a: 0.68, ..tint }
            } else {
                tint
            }
        } else if hovered {
            Color {
                a: if is_glass(c) { 0.44 } else { 0.65 },
                ..c.surface_raised
            }
        } else {
            Color::TRANSPARENT
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: c.text_primary,
            border: Border {
                color: if active {
                    Color {
                        a: 0.28,
                        ..c.accent
                    }
                } else {
                    Color::TRANSPARENT
                },
                width: if active { 1.0 } else { 0.0 },
                radius: 10.0.into(),
            },
            shadow: Shadow::default(),
        }
    }
}

pub fn card_button_style(c: UiColors) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_, status| {
        let hovered = matches!(status, button::Status::Hovered);
        let bg = if is_glass(c) {
            glass_surface(
                c,
                if hovered { c.surface_overlay } else { c.surface_raised },
                if hovered { 0.70 } else { 0.42 },
                0.06,
            )
        } else if hovered {
            c.surface_overlay
        } else {
            Color {
                a: 0.55,
                ..c.surface_raised
            }
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: c.text_primary,
            border: Border {
                color: if hovered {
                    hairline_color(c, 0.36)
                } else if is_glass(c) {
                    hairline_color(c, 0.18)
                } else {
                    Color::TRANSPARENT
                },
                width: 1.0,
                radius: 14.0.into(),
            },
            shadow: if hovered {
                soft_shadow(c, 8.0, 20.0, 0.26)
            } else {
                Shadow::default()
            },
        }
    }
}

pub fn input_style(c: UiColors) -> impl Fn(&iced::Theme, text_input::Status) -> text_input::Style {
    move |_, status| {
        let focused = matches!(status, text_input::Status::Focused);
        text_input::Style {
            background: Background::Color(if is_glass(c) {
                glass_surface(c, c.surface_raised, 0.68, 0.05)
            } else {
                c.surface_raised
            }),
            border: Border {
                color: if focused {
                    c.accent
                } else {
                    hairline_color(c, 0.34)
                },
                width: 1.0,
                radius: 10.0.into(),
            },
            icon: c.text_secondary,
            placeholder: c.text_tertiary,
            value: c.text_primary,
            selection: Color { a: 0.25, ..c.accent },
        }
    }
}

pub fn slider_style(c: UiColors) -> impl Fn(&iced::Theme, slider::Status) -> slider::Style {
    move |_, status| {
        let hot = matches!(status, slider::Status::Hovered | slider::Status::Dragged);
        slider::Style {
            rail: slider::Rail {
                backgrounds: (
                    Background::Color(c.accent),
                    Background::Color(Color {
                        a: if is_glass(c) { 0.45 } else { 0.72 },
                        ..c.surface_overlay
                    }),
                ),
                width: 4.0,
                border: Border {
                    radius: 4.0.into(),
                    ..Default::default()
                },
            },
            handle: slider::Handle {
                shape: slider::HandleShape::Circle {
                    radius: if hot { 7.0 } else { 5.5 },
                },
                background: Background::Color(if hot {
                    lerp_color(c.accent, Color::WHITE, 0.14)
                } else {
                    c.accent
                }),
                border_width: if hot { 1.5 } else { 0.0 },
                border_color: on_accent(c),
            },
        }
    }
}

pub fn scrollable_style(
    c: UiColors,
) -> impl Fn(&iced::Theme, scrollable::Status) -> scrollable::Style {
    move |_, status| {
        let hot = !matches!(status, scrollable::Status::Active { .. });
        let scroller_color = if hot {
            Color {
                a: 0.48,
                ..c.text_secondary
            }
        } else {
            Color {
                a: 0.16,
                ..c.text_tertiary
            }
        };
        let rail = scrollable::Rail {
            background: None,
            border: Border::default(),
            scroller: scrollable::Scroller {
                color: scroller_color,
                border: Border {
                    radius: 999.0.into(),
                    ..Default::default()
                },
            },
        };
        scrollable::Style {
            container: container::Style::default(),
            vertical_rail: rail,
            horizontal_rail: rail,
            gap: None,
        }
    }
}

pub fn pick_list_style(
    c: UiColors,
) -> impl Fn(&iced::Theme, pick_list::Status) -> pick_list::Style {
    move |_, status| {
        let hovered = matches!(status, pick_list::Status::Hovered | pick_list::Status::Opened);
        pick_list::Style {
            text_color: c.text_primary,
            placeholder_color: c.text_tertiary,
            handle_color: c.text_secondary,
            background: Background::Color(if is_glass(c) {
                glass_surface(
                    c,
                    if hovered { c.surface_overlay } else { c.surface_raised },
                    if hovered { 0.78 } else { 0.60 },
                    0.06,
                )
            } else if hovered {
                c.surface_overlay
            } else {
                c.surface_raised
            }),
            border: Border {
                color: if matches!(status, pick_list::Status::Opened) {
                    c.accent
                } else {
                    hairline_color(c, 0.34)
                },
                width: 1.0,
                radius: 10.0.into(),
            },
        }
    }
}

pub fn menu_style(c: UiColors) -> impl Fn(&iced::Theme) -> iced::overlay::menu::Style {
    move |_| iced::overlay::menu::Style {
        background: Background::Color(if is_glass(c) {
            glass_surface(c, c.surface_overlay, 0.92, 0.08)
        } else {
            c.surface_overlay
        }),
        border: Border {
            color: hairline_color(c, 0.42),
            width: 1.0,
            radius: 12.0.into(),
        },
        text_color: c.text_primary,
        selected_text_color: on_accent(c),
        selected_background: Background::Color(c.accent),
    }
}

pub fn toggler_style(c: UiColors) -> impl Fn(&iced::Theme, toggler::Status) -> toggler::Style {
    move |_, status| {
        let (is_toggled, hovered) = match status {
            toggler::Status::Active { is_toggled } => (is_toggled, false),
            toggler::Status::Hovered { is_toggled } => (is_toggled, true),
            toggler::Status::Disabled => (false, false),
        };
        toggler::Style {
            background: if is_toggled {
                c.accent
            } else if hovered {
                c.surface_overlay
            } else {
                c.surface_raised
            },
            background_border_width: 1.0,
            background_border_color: if is_toggled {
                c.accent
            } else {
                hairline_color(c, 0.36)
            },
            foreground: if is_toggled {
                on_accent(c)
            } else {
                c.text_secondary
            },
            foreground_border_width: 0.0,
            foreground_border_color: Color::TRANSPARENT,
        }
    }
}

pub fn resize_handle_style(
    c: UiColors,
    active: bool,
) -> impl Fn(&iced::Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(if active {
            Color { a: 0.85, ..c.accent }
        } else {
            Color::TRANSPARENT
        })),
        border: Border {
            radius: 999.0.into(),
            ..Default::default()
        },
        text_color: None,
        shadow: Shadow::default(),
    }
}
