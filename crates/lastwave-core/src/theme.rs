use crate::prefs::ThemeVariant;

/// Exact color tokens from `lib/ui/theme/tokens.dart` ("Wave" design system).
#[derive(Debug, Clone, Copy)]
pub struct WavePalette {
    pub background: u32,
    pub background_deep: u32,
    pub surface: u32,
    pub surface_raised: u32,
    pub surface_overlay: u32,
    pub rail_bg: u32,
    pub dock_bg: u32,
    pub outline: u32,
    pub outline_soft: u32,
    pub text_primary: u32,
    pub text_secondary: u32,
    pub text_tertiary: u32,
    pub accent: u32,
    pub success: u32,
    pub warn: u32,
    pub danger: u32,
    pub is_light: bool,
}

impl WavePalette {
    pub const GRAPHITE: Self = Self {
        background: 0x0E0E0E,
        background_deep: 0x0A0A0A,
        surface: 0x161616,
        surface_raised: 0x1E1E1E,
        surface_overlay: 0x262626,
        rail_bg: 0x0E0E0E,
        dock_bg: 0x141414,
        outline: 0x2B2B2B,
        outline_soft: 0x1F1F1F,
        text_primary: 0xF5F4F0,
        text_secondary: 0xA8A6A0,
        text_tertiary: 0x8A8880,
        accent: 0xF5F4F0,
        success: 0x7BE3A8,
        warn: 0xE0A030,
        danger: 0xE0506A,
        is_light: false,
    };

    pub const AMOLED: Self = Self {
        background: 0x000000,
        background_deep: 0x000000,
        surface: 0x0A0A0A,
        surface_raised: 0x111111,
        surface_overlay: 0x1A1A1A,
        rail_bg: 0x000000,
        dock_bg: 0x000000,
        outline: 0x2B2B2B,
        outline_soft: 0x1F1F1F,
        text_primary: 0xF5F4F0,
        text_secondary: 0xA8A6A0,
        text_tertiary: 0x8A8880,
        accent: 0xF5F4F0,
        success: 0x7BE3A8,
        warn: 0xE0A030,
        danger: 0xE0506A,
        is_light: false,
    };

    pub const PEARL: Self = Self {
        background: 0xF3F3F3,
        background_deep: 0xECECEC,
        surface: 0xFFFFFF,
        surface_raised: 0xFFFFFF,
        surface_overlay: 0xEDEBE9,
        rail_bg: 0xECECEC,
        dock_bg: 0xFFFFFF,
        outline: 0xE1DFDD,
        outline_soft: 0xEDEBE9,
        text_primary: 0x1B1A19,
        text_secondary: 0x605E5C,
        text_tertiary: 0x74726F,
        accent: 0x1B1A19,
        success: 0x107C41,
        warn: 0xC17B00,
        danger: 0xC42B1C,
        is_light: true,
    };

    pub fn for_variant(variant: ThemeVariant) -> Self {
        match variant {
            ThemeVariant::Graphite => Self::GRAPHITE,
            ThemeVariant::Amoled => Self::AMOLED,
            ThemeVariant::Pearl => Self::PEARL,
            ThemeVariant::Noctalia => crate::noctalia::load_noctalia_palette_or_default(),
        }
    }
}

pub struct WaveRadius;
impl WaveRadius {
    pub const XS: f32 = 4.0;
    pub const SM: f32 = 6.0;
    pub const MD: f32 = 8.0;
    pub const LG: f32 = 12.0;
    pub const PILL: f32 = 999.0;
}

pub struct WaveSpacing;
impl WaveSpacing {
    pub const XS: f32 = 4.0;
    pub const SM: f32 = 8.0;
    pub const MD: f32 = 12.0;
    pub const LG: f32 = 16.0;
    pub const XL: f32 = 24.0;
    pub const XXL: f32 = 32.0;
}
