use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::SystemTime;

use serde_json::Value;

use crate::theme::WavePalette;

#[derive(Debug, Clone)]
pub struct NoctaliaLoad {
    pub palette: WavePalette,
    pub source_path: Option<PathBuf>,
    pub modified: Option<SystemTime>,
}

fn candidate_paths_cached() -> &'static [PathBuf] {
    static PATHS: OnceLock<Vec<PathBuf>> = OnceLock::new();
    PATHS.get_or_init(|| {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp"));
        let cfg = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"));
        let cache = std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".cache"));
        let data = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share"));

        vec![
            cfg.join("noctalia/colors.json"),
            cache.join("noctalia/colors.json"),
            cfg.join("quickshell/noctalia-shell/colors.json"),
            data.join("color-schemes/Noctalia.colors"),
            data.join("color-schemes/noctalia.colors"),
            cfg.join("matugen/colors.json"),
            cfg.join("gtk-4.0/colors.css"),
            cfg.join("gtk-3.0/colors.css"),
        ]
    })
}

/// Candidate locations where Noctalia / Matugen / KDE write live desktop colors.
pub fn noctalia_candidate_paths() -> Vec<PathBuf> {
    candidate_paths_cached().to_vec()
}

/// Returns the first existing Noctalia color source file and its modification time.
pub fn detect_noctalia_source() -> Option<(PathBuf, Option<SystemTime>)> {
    for path in candidate_paths_cached() {
        if let Ok(meta) = std::fs::metadata(path) {
            if meta.is_file() {
                return Some((path.clone(), meta.modified().ok()));
            }
        }
    }
    None
}

/// Loads the live Noctalia color palette from disk, or returns None if unavailable.
pub fn load_noctalia_palette() -> Option<NoctaliaLoad> {
    for path in candidate_paths_cached() {
        let Ok(raw) = std::fs::read_to_string(path) else {
            continue;
        };
        let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok();
        let palette = match path.extension().and_then(|e| e.to_str()) {
            Some("json") => parse_noctalia_json(&raw),
            Some("colors") => parse_kde_colors(&raw),
            Some("css") => parse_gtk_colors_css(&raw),
            _ => None,
        };
        if let Some(palette) = palette {
            return Some(NoctaliaLoad {
                palette,
                source_path: Some(path.clone()),
                modified,
            });
        }
    }
    None
}

pub fn load_noctalia_palette_or_default() -> WavePalette {
    load_noctalia_palette()
        .map(|l| l.palette)
        .unwrap_or_else(default_noctalia_fallback)
}

pub fn default_noctalia_fallback() -> WavePalette {
    WavePalette {
        background: 0x14140C,
        background_deep: 0x0F0F09,
        surface: 0x202018,
        surface_raised: 0x2A2A22,
        surface_overlay: 0x35352C,
        rail_bg: 0x181810,
        dock_bg: 0x1D1D15,
        outline: 0x45453A,
        outline_soft: 0x2F2F26,
        text_primary: 0xE5E3D6,
        text_secondary: 0xC9C7B6,
        text_tertiary: 0x918F80,
        accent: 0xC7CC79,
        success: 0xA3D0BF,
        warn: 0xE5E5C0,
        danger: 0xFFB4AB,
        is_light: false,
    }
}

pub fn parse_noctalia_json(raw: &str) -> Option<WavePalette> {
    let val: Value = serde_json::from_str(raw).ok()?;
    let mut map: HashMap<String, u32> = HashMap::new();

    if let Some(obj) = val.as_object() {
        for (k, v) in obj {
            if let Some(c) = parse_color_value(v) {
                map.insert(k.to_lowercase(), c);
            }
        }
        // Check nested `colors.<role>.default.hex` or `colors.<role>.dark.hex` (Matugen / Noctalia templates)
        if let Some(colors_obj) = obj.get("colors").and_then(Value::as_object) {
            for (role, entry) in colors_obj {
                if let Some(c) = parse_color_value(entry)
                    .or_else(|| entry.get("default").and_then(parse_nested_hex))
                    .or_else(|| entry.get("dark").and_then(parse_nested_hex))
                {
                    map.insert(role.to_lowercase(), c);
                }
            }
        }
    }

    let bg = pick_any(
        &map,
        &[
            "mSurface",
            "msurface",
            "surface_dim",
            "surface",
            "background",
            "surface_container_lowest",
        ],
    )?;
    let is_light = luminance(bg) > 0.45;
    let accent = pick_any(
        &map,
        &["mPrimary", "mprimary", "primary", "accent", "mSecondary", "secondary"],
    )
    .unwrap_or(0xC7CC79);

    let surface = pick_any(
        &map,
        &[
            "surface_container",
            "mSurfaceVariant",
            "msurfacevariant",
            "surface_variant",
            "surface",
        ],
    )
    .unwrap_or_else(|| shift_tone(bg, is_light, 0.05));
    let surface_raised = pick_any(
        &map,
        &[
            "surface_container_high",
            "mHover",
            "mhover",
            "surface_container",
        ],
    )
    .unwrap_or_else(|| shift_tone(surface, is_light, 0.06));
    let surface_overlay = pick_any(&map, &["surface_container_highest", "surface_bright"])
        .unwrap_or_else(|| shift_tone(surface_raised, is_light, 0.07));
    let text_primary = pick_any(&map, &["mOnSurface", "monsurface", "on_surface", "foreground"])
        .unwrap_or(if is_light { 0x1B1A19 } else { 0xE5E3D6 });
    let text_secondary = pick_any(
        &map,
        &[
            "mOnSurfaceVariant",
            "monsurfacevariant",
            "on_surface_variant",
        ],
    )
    .unwrap_or_else(|| mix_color(text_primary, surface, 0.25));
    let outline = pick_any(&map, &["mOutline", "moutline", "outline"])
        .unwrap_or_else(|| mix_color(text_secondary, surface, 0.65));
    let outline_soft = pick_any(&map, &["outline_variant"])
        .unwrap_or_else(|| mix_color(text_secondary, surface, 0.82));
    let danger = pick_any(&map, &["mError", "merror", "error"]).unwrap_or(0xFFB4AB);
    let success = pick_any(&map, &["mTertiary", "mtertiary", "tertiary"]).unwrap_or(0xA3D0BF);
    let warn = pick_any(&map, &["mSecondary", "msecondary", "secondary"]).unwrap_or(0xE0A030);

    Some(WavePalette {
        background: bg,
        background_deep: shift_tone(bg, !is_light, 0.14),
        surface,
        surface_raised,
        surface_overlay,
        rail_bg: mix_color(bg, surface, 0.42),
        dock_bg: mix_color(surface, bg, 0.25),
        outline,
        outline_soft,
        text_primary,
        text_secondary,
        text_tertiary: mix_color(text_secondary, surface, 0.35),
        accent,
        success,
        warn,
        danger,
        is_light,
    })
}

/// Parses KDE `.colors` file generated by Noctalia's built-in `kcolorscheme` template.
pub fn parse_kde_colors(raw: &str) -> Option<WavePalette> {
    let mut section = String::new();
    let mut entries: HashMap<(String, String), u32> = HashMap::new();

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            section = trimmed[1..trimmed.len() - 1].to_lowercase();
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            if let Some(col) = parse_color_str(v.trim()) {
                entries.insert((section.clone(), k.trim().to_lowercase()), col);
            }
        }
    }

    let get = |sec: &str, key: &str| -> Option<u32> {
        entries.get(&(sec.to_lowercase(), key.to_lowercase())).copied()
    };

    let bg = get("colors:view", "backgroundnormal")
        .or_else(|| get("colors:window", "backgroundnormal"))?;
    let is_light = luminance(bg) > 0.45;
    let surface = get("colors:window", "backgroundnormal")
        .or_else(|| get("colors:view", "backgroundalternate"))
        .unwrap_or_else(|| shift_tone(bg, is_light, 0.05));
    let surface_raised = get("colors:button", "backgroundnormal")
        .unwrap_or_else(|| shift_tone(surface, is_light, 0.06));
    let surface_overlay = shift_tone(surface_raised, is_light, 0.07);
    let accent = get("colors:selection", "backgroundnormal")
        .or_else(|| get("colors:window", "decorationfocus"))
        .or_else(|| get("colors:view", "decorationfocus"))
        .unwrap_or(0xC7CC79);
    let text_primary = get("colors:view", "foregroundnormal")
        .or_else(|| get("colors:window", "foregroundnormal"))
        .unwrap_or(if is_light { 0x1B1A19 } else { 0xE5E3D6 });
    let text_secondary = get("colors:view", "foregroundinactive")
        .unwrap_or_else(|| mix_color(text_primary, surface, 0.25));
    let danger = get("colors:view", "foregroundnegative").unwrap_or(0xFFB4AB);
    let success = get("colors:view", "foregroundpositive").unwrap_or(0xA3D0BF);
    let warn = get("colors:view", "foregroundvisited").unwrap_or(0xE0A030);
    let dock_bg = get("colors:header", "backgroundnormal").unwrap_or(surface);

    Some(WavePalette {
        background: bg,
        background_deep: shift_tone(bg, !is_light, 0.16),
        surface,
        surface_raised,
        surface_overlay,
        rail_bg: mix_color(bg, surface, 0.42),
        dock_bg,
        outline: mix_color(text_secondary, surface, 0.72),
        outline_soft: mix_color(text_secondary, surface, 0.85),
        text_primary,
        text_secondary,
        text_tertiary: mix_color(text_secondary, surface, 0.35),
        accent,
        success,
        warn,
        danger,
        is_light,
    })
}

fn parse_gtk_colors_css(raw: &str) -> Option<WavePalette> {
    let mut map: HashMap<String, u32> = HashMap::new();
    for line in raw.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("@define-color ") {
            if let Some((k, v)) = rest.split_once(' ') {
                let val_clean = v.trim().trim_end_matches(';').trim();
                if let Some(col) = parse_color_str(val_clean) {
                    map.insert(k.trim().to_lowercase(), col);
                }
            }
        }
    }
    let bg = map.get("window_bg_color").or_else(|| map.get("view_bg_color")).copied()?;
    let is_light = luminance(bg) > 0.45;
    let surface = map.get("card_bg_color").or_else(|| map.get("headerbar_bg_color")).copied().unwrap_or_else(|| shift_tone(bg, is_light, 0.05));
    let text_primary = map.get("window_fg_color").copied().unwrap_or(if is_light { 0x1B1A19 } else { 0xE5E3D6 });
    let text_secondary = mix_color(text_primary, surface, 0.25);
    let accent = map.get("accent_bg_color").or_else(|| map.get("accent_color")).copied().unwrap_or(0xC7CC79);

    Some(WavePalette {
        background: bg,
        background_deep: shift_tone(bg, !is_light, 0.14),
        surface,
        surface_raised: shift_tone(surface, is_light, 0.06),
        surface_overlay: shift_tone(surface, is_light, 0.12),
        rail_bg: mix_color(bg, surface, 0.4),
        dock_bg: surface,
        outline: mix_color(text_secondary, surface, 0.72),
        outline_soft: mix_color(text_secondary, surface, 0.85),
        text_primary,
        text_secondary,
        text_tertiary: mix_color(text_secondary, surface, 0.35),
        accent,
        success: 0xA3D0BF,
        warn: 0xE0A030,
        danger: 0xFFB4AB,
        is_light,
    })
}

fn parse_nested_hex(v: &Value) -> Option<u32> {
    parse_color_value(v)
        .or_else(|| v.get("hex").and_then(parse_color_value))
        .or_else(|| v.get("hex_stripped").and_then(parse_color_value))
}

fn parse_color_value(v: &Value) -> Option<u32> {
    v.as_str().and_then(parse_color_str)
}

fn pick_any(map: &HashMap<String, u32>, keys: &[&str]) -> Option<u32> {
    keys.iter()
        .find_map(|k| map.get(&k.to_lowercase()).copied())
}

pub fn parse_color_str(s: &str) -> Option<u32> {
    let t = s.trim();
    if let Some(hex) = t.strip_prefix('#') {
        if hex.len() == 6 {
            return u32::from_str_radix(hex, 16).ok();
        }
        if hex.len() == 8 {
            return u32::from_str_radix(&hex[..6], 16).ok();
        }
    }
    if t.len() == 6 && t.chars().all(|c| c.is_ascii_hexdigit()) {
        return u32::from_str_radix(t, 16).ok();
    }
    // Parse comma-separated R,G,B or R,G,B,A
    let clean = t
        .strip_prefix("rgb(")
        .or_else(|| t.strip_prefix("rgba("))
        .map(|x| x.trim_end_matches(')'))
        .unwrap_or(t);
    let parts: Vec<&str> = clean.split(',').map(|p| p.trim()).collect();
    if parts.len() >= 3 {
        let r: u32 = parts[0].parse().ok()?;
        let g: u32 = parts[1].parse().ok()?;
        let b: u32 = parts[2].parse().ok()?;
        if r <= 255 && g <= 255 && b <= 255 {
            return Some((r << 16) | (g << 8) | b);
        }
    }
    None
}

fn luminance(hex: u32) -> f32 {
    let r = ((hex >> 16) & 0xFF) as f32 / 255.0;
    let g = ((hex >> 8) & 0xFF) as f32 / 255.0;
    let b = (hex & 0xFF) as f32 / 255.0;
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

fn mix_color(a: u32, b: u32, t: f32) -> u32 {
    let f = t.clamp(0.0, 1.0);
    let ar = ((a >> 16) & 0xFF) as f32;
    let ag = ((a >> 8) & 0xFF) as f32;
    let ab = (a & 0xFF) as f32;
    let br = ((b >> 16) & 0xFF) as f32;
    let bg = ((b >> 8) & 0xFF) as f32;
    let bb = (b & 0xFF) as f32;
    let r = (ar + (br - ar) * f).round().clamp(0.0, 255.0) as u32;
    let g = (ag + (bg - ag) * f).round().clamp(0.0, 255.0) as u32;
    let b = (ab + (bb - ab) * f).round().clamp(0.0, 255.0) as u32;
    (r << 16) | (g << 8) | b
}

fn shift_tone(col: u32, toward_dark: bool, amount: f32) -> u32 {
    if toward_dark {
        mix_color(col, 0x000000, amount)
    } else {
        mix_color(col, 0xFFFFFF, amount)
    }
}

pub fn hex_label(hex: u32) -> String {
    format!("#{:06X}", hex & 0xFFFFFF)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_noctalia_kde_colorscheme() {
        let sample = r#"
[Colors:View]
BackgroundAlternate=32,32,24
BackgroundNormal=20,20,12
ForegroundInactive=201,199,182
ForegroundNegative=255,180,171
ForegroundNormal=229,227,214
ForegroundPositive=163,208,191

[Colors:Window]
BackgroundNormal=32,32,24
DecorationFocus=199,204,121

[Colors:Button]
BackgroundNormal=42,42,34

[Colors:Selection]
BackgroundNormal=199,204,121
"#;
        let pal = parse_kde_colors(sample).unwrap();
        assert_eq!(pal.background, 0x14140C);
        assert_eq!(pal.surface, 0x202018);
        assert_eq!(pal.surface_raised, 0x2A2A22);
        assert_eq!(pal.accent, 0xC7CC79);
        assert_eq!(pal.text_primary, 0xE5E3D6);
        assert!(!pal.is_light);
    }

    #[test]
    fn parses_noctalia_flat_and_nested_json() {
        let flat = r##"{
            "mSurface": "#141318",
            "mSurfaceVariant": "#201f25",
            "mOnSurface": "#e6e1e9",
            "mPrimary": "#d0bcff",
            "mError": "#ffb4ab"
        }"##;
        let p1 = parse_noctalia_json(flat).unwrap();
        assert_eq!(p1.background, 0x141318);
        assert_eq!(p1.accent, 0xD0BCFF);
        assert!(!p1.is_light);

        let light_nested = r##"{
            "colors": {
                "surface": { "default": { "hex": "#fef7ff" } },
                "on_surface": { "default": { "hex": "#1d1b20" } },
                "primary": { "default": { "hex": "#6750a4" } }
            }
        }"##;
        let p2 = parse_noctalia_json(light_nested).unwrap();
        assert_eq!(p2.background, 0xFEF7FF);
        assert_eq!(p2.accent, 0x6750A4);
        assert!(p2.is_light);
    }

    #[test]
    fn resolves_live_system_noctalia_file_if_present() {
        // Ensures candidate paths check never panics regardless of environment
        let _ = load_noctalia_palette();
        let fallback = load_noctalia_palette_or_default();
        assert_ne!(fallback.accent, 0);
    }
}
