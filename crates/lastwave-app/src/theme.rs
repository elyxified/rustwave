use iced::widget::{button, container, pick_list, scrollable, slider, text_input, toggler};
use iced::{Background, Border, Color, Shadow};
use lastwave_core::WavePalette;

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
        }
    }
}

pub fn box_style(bg: Color, border_color: Color, radius: f32) -> container::Style {
    container::Style {
        background: Some(Background::Color(bg)),
        border: Border {
            color: border_color,
            width: 1.0,
            radius: radius.into(),
        },
        text_color: None,
        shadow: Shadow::default(),
    }
}

pub fn ambient_stage_style(c: UiColors) -> impl Fn(&iced::Theme) -> container::Style {
    move |_| {
        let glow = lerp_color(c.bg, c.accent, if c.is_light { 0.08 } else { 0.14 });
        let mid = lerp_color(c.bg, c.surface_raised, 0.55);
        let grad = iced::gradient::Linear::new(iced::Radians(2.35))
            .add_stop(0.0, glow)
            .add_stop(0.42, mid)
            .add_stop(1.0, c.bg);
        container::Style {
            background: Some(Background::from(grad)),
            border: Border {
                color: Color {
                    a: 0.18,
                    ..c.outline_soft
                },
                width: 1.0,
                radius: 16.0.into(),
            },
            text_color: None,
            shadow: Shadow::default(),
        }
    }
}

pub fn lyric_card_style(
    c: UiColors,
    active: bool,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_, status| {
        let hovered = matches!(status, button::Status::Hovered);
        let bg = if active {
            Color {
                a: if hovered { 0.18 } else { 0.12 },
                ..c.accent
            }
        } else if hovered {
            Color {
                a: 0.35,
                ..c.surface_overlay
            }
        } else {
            Color::TRANSPARENT
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: if active { c.text_primary } else { c.text_secondary },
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
                radius: 12.0.into(),
            },
            shadow: Shadow::default(),
        }
    }
}

pub fn nav_button_style(c: UiColors, active: bool) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_, status| {
        let bg = if active {
            c.surface_overlay
        } else if matches!(status, button::Status::Hovered) {
            c.surface_raised
        } else {
            Color::TRANSPARENT
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: if active { c.text_primary } else { c.text_secondary },
            border: Border {
                color: if active { c.outline } else { Color::TRANSPARENT },
                width: 1.0,
                radius: 8.0.into(),
            },
            shadow: Shadow::default(),
        }
    }
}

pub fn pill_button_style(c: UiColors, filled: bool) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_, status| {
        let hovered = matches!(status, button::Status::Hovered);
        let bg = if filled {
            if hovered {
                Color { a: 0.88, ..c.accent }
            } else {
                c.accent
            }
        } else if hovered {
            c.surface_overlay
        } else {
            c.surface_raised
        };
        let text_color = if filled {
            if c.is_light {
                Color::WHITE
            } else {
                Color::from_rgb(0.06, 0.06, 0.06)
            }
        } else {
            c.text_primary
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color,
            border: Border {
                color: c.outline,
                width: if filled { 0.0 } else { 1.0 },
                radius: 8.0.into(),
            },
            shadow: Shadow::default(),
        }
    }
}

pub fn card_button_style(c: UiColors) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_, status| {
        let hovered = matches!(status, button::Status::Hovered);
        button::Style {
            background: Some(Background::Color(if hovered {
                c.surface_overlay
            } else {
                c.surface_raised
            })),
            text_color: c.text_primary,
            border: Border {
                color: if hovered { c.outline } else { c.outline_soft },
                width: 1.0,
                radius: 8.0.into(),
            },
            shadow: Shadow::default(),
        }
    }
}

pub fn input_style(c: UiColors) -> impl Fn(&iced::Theme, text_input::Status) -> text_input::Style {
    move |_, status| {
        let focused = matches!(status, text_input::Status::Focused);
        text_input::Style {
            background: Background::Color(c.surface_raised),
            border: Border {
                color: if focused { c.accent } else { c.outline },
                width: 1.0,
                radius: 8.0.into(),
            },
            icon: c.text_secondary,
            placeholder: c.text_tertiary,
            value: c.text_primary,
            selection: Color { a: 0.25, ..c.accent },
        }
    }
}

pub fn slider_style(c: UiColors) -> impl Fn(&iced::Theme, slider::Status) -> slider::Style {
    move |_, _| slider::Style {
        rail: slider::Rail {
            backgrounds: (
                Background::Color(c.accent),
                Background::Color(c.surface_overlay),
            ),
            width: 4.0,
            border: Border {
                radius: 4.0.into(),
                ..Default::default()
            },
        },
        handle: slider::Handle {
            shape: slider::HandleShape::Circle { radius: 6.0 },
            background: Background::Color(c.accent),
            border_width: 0.0,
            border_color: Color::TRANSPARENT,
        },
    }
}

pub fn scrollable_style(c: UiColors) -> impl Fn(&iced::Theme, scrollable::Status) -> scrollable::Style {
    move |_, _| scrollable::Style {
        container: container::Style::default(),
        vertical_rail: scrollable::Rail {
            background: None,
            border: Border::default(),
            scroller: scrollable::Scroller {
                color: c.surface_overlay,
                border: Border {
                    radius: 4.0.into(),
                    ..Default::default()
                },
            },
        },
        horizontal_rail: scrollable::Rail {
            background: None,
            border: Border::default(),
            scroller: scrollable::Scroller {
                color: c.surface_overlay,
                border: Border {
                    radius: 4.0.into(),
                    ..Default::default()
                },
            },
        },
        gap: None,
    }
}

pub fn pick_list_style(c: UiColors) -> impl Fn(&iced::Theme, pick_list::Status) -> pick_list::Style {
    move |_, status| {
        let hovered = matches!(status, pick_list::Status::Hovered | pick_list::Status::Opened);
        pick_list::Style {
            text_color: c.text_primary,
            placeholder_color: c.text_tertiary,
            handle_color: c.text_secondary,
            background: Background::Color(if hovered {
                c.surface_overlay
            } else {
                c.surface_raised
            }),
            border: Border {
                color: if matches!(status, pick_list::Status::Opened) {
                    c.accent
                } else {
                    c.outline
                },
                width: 1.0,
                radius: 8.0.into(),
            },
        }
    }
}

pub fn menu_style(c: UiColors) -> impl Fn(&iced::Theme) -> iced::overlay::menu::Style {
    move |_| iced::overlay::menu::Style {
        background: Background::Color(c.surface_overlay),
        border: Border {
            color: c.outline,
            width: 1.0,
            radius: 8.0.into(),
        },
        text_color: c.text_primary,
        selected_text_color: if c.is_light {
            Color::WHITE
        } else {
            Color::from_rgb(0.06, 0.06, 0.06)
        },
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
            background_border_color: if is_toggled { c.accent } else { c.outline },
            foreground: if is_toggled {
                if c.is_light {
                    Color::WHITE
                } else {
                    Color::from_rgb(0.07, 0.07, 0.07)
                }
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
            c.accent
        } else {
            Color {
                a: 0.5,
                ..c.outline_soft
            }
        })),
        border: Border::default(),
        text_color: None,
        shadow: Shadow::default(),
    }
}
