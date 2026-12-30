use crate::store::{Prefs, ThemeMode};
use std::sync::atomic::{AtomicBool, Ordering};

#[path = "theme_palettes.rs"]
mod palettes;

/// Semantic color roles for the UI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Theme {
    pub background: u32,
    pub surface_container: u32,
    pub surface_container_high: u32,
    pub surface_container_highest: u32,
    pub input_bg: u32,
    pub border: u32,
    pub outline_variant: u32,
    pub outline: u32,
    pub on_surface: u32,
    pub body: u32,
    pub on_surface_variant: u32,
    pub on_surface_faint: u32,
    pub primary: u32,
    pub primary_text: u32,
    pub secondary: u32,
    pub on_secondary: u32,
    pub secondary_container: u32,
    pub on_secondary_container: u32,
    pub tertiary: u32,
    pub on_tertiary: u32,
    pub warning: u32,
    pub success: u32,
    pub scrim: u32,
    pub tracker_muted: u32,
}

pub struct ThemeInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub dark: Theme,
    pub light: Theme,
}

pub const CLASSIC_DARK: Theme = Theme {
    background: 0x0D0C0B,
    surface_container: 0x11100E,
    surface_container_high: 0x1A1816,
    surface_container_highest: 0x24211D,
    input_bg: 0x141210,
    border: 0x24211D,
    outline_variant: 0x1E1B18,
    outline: 0x3A352F,
    on_surface: 0xEDE6D8,
    body: 0xC9C1B3,
    on_surface_variant: 0xA39C90,
    on_surface_faint: 0x857E73,
    primary: 0xFF4A2B,
    primary_text: 0xFF6A4D,
    secondary: 0xFF4A2B,
    on_secondary: 0x0D0C0B,
    secondary_container: 0x24211D,
    on_secondary_container: 0xEDE6D8,
    tertiary: 0x6FBF73,
    on_tertiary: 0x0D0C0B,
    warning: 0xC9A24B,
    success: 0x6FBF73,
    scrim: 0x0000008C,
    tracker_muted: 0xB5AD9F,
};

pub const CLASSIC_LIGHT: Theme = Theme {
    background: 0xFAF8F5,
    surface_container: 0xF2EFEA,
    surface_container_high: 0xE8E4DC,
    surface_container_highest: 0xDDD8CE,
    input_bg: 0xFFFFFF,
    border: 0xDDD8CE,
    outline_variant: 0xE4E0D8,
    outline: 0xC8C2B6,
    on_surface: 0x1A1816,
    body: 0x3D3934,
    on_surface_variant: 0x666058,
    on_surface_faint: 0x8A837A,
    primary: 0xE03A1B,
    primary_text: 0xC93014,
    secondary: 0xE03A1B,
    on_secondary: 0xFFFFFF,
    secondary_container: 0xF2D5CE,
    on_secondary_container: 0x4A1107,
    tertiary: 0x2E7D32,
    on_tertiary: 0xFFFFFF,
    warning: 0xB27D16,
    success: 0x2E7D32,
    scrim: 0x00000073,
    tracker_muted: 0x8A837A,
};

pub const TIDAL_WAVE_DARK: Theme = Theme {
    background: 0x001C3B,
    surface_container: 0x082B4B,
    surface_container_high: 0x093257,
    surface_container_highest: 0x0A3861,
    input_bg: 0x072642,
    border: 0x0A3861,
    outline_variant: 0x082B4B,
    outline: 0x8A9296,
    on_surface: 0xD5E3FF,
    body: 0xBFC8CC,
    on_surface_variant: 0xBFC8CC,
    on_surface_faint: 0x8A9296,
    primary: 0x5ED4FC,
    primary_text: 0x5ED4FC,
    secondary: 0x5ED4FC,
    on_secondary: 0x003544,
    secondary_container: 0x004D61,
    on_secondary_container: 0xB8EAFF,
    tertiary: 0x92F7BC,
    on_tertiary: 0x001C3B,
    warning: 0xE2B866,
    success: 0x92F7BC,
    scrim: 0x0000008C,
    tracker_muted: 0x8A9296,
};

pub const TIDAL_WAVE_LIGHT: Theme = Theme {
    background: 0xFDFBFF,
    surface_container: 0xE8EFF5,
    surface_container_high: 0xEDF4FA,
    surface_container_highest: 0xF5FAFF,
    input_bg: 0xFFFFFF,
    border: 0xD5E1EA,
    outline_variant: 0xE2E8EC,
    outline: 0x70787C,
    on_surface: 0x001C3B,
    body: 0x40484C,
    on_surface_variant: 0x40484C,
    on_surface_faint: 0x70787C,
    primary: 0x006780,
    primary_text: 0x006780,
    secondary: 0x006780,
    on_secondary: 0xFFFFFF,
    secondary_container: 0x9AE1FF,
    on_secondary_container: 0x001F28,
    tertiary: 0x92F7BC,
    on_tertiary: 0x001C3B,
    warning: 0xB27D16,
    success: 0x2E7D32,
    scrim: 0x00000073,
    tracker_muted: 0x70787C,
};

pub const DEFAULT_DARK: Theme = Theme {
    background: 0x1B1B1F,
    surface_container: 0x211F26,
    surface_container_high: 0x292730,
    surface_container_highest: 0x302E38,
    input_bg: 0x1A181D,
    border: 0x302E38,
    outline_variant: 0x44464F,
    outline: 0x8F9099,
    on_surface: 0xE3E2E6,
    body: 0xC5C6D0,
    on_surface_variant: 0xC5C6D0,
    on_surface_faint: 0x8F9099,
    primary: 0xB0C6FF,
    primary_text: 0xB0C6FF,
    secondary: 0xB0C6FF,
    on_secondary: 0x002D6E,
    secondary_container: 0x00429B,
    on_secondary_container: 0xD9E2FF,
    tertiary: 0x7ADC77,
    on_tertiary: 0x003909,
    warning: 0xE2B866,
    success: 0x7ADC77,
    scrim: 0x0000008C,
    tracker_muted: 0x8F9099,
};

pub const DEFAULT_LIGHT: Theme = Theme {
    background: 0xFEFBFF,
    surface_container: 0xF3EDF7,
    surface_container_high: 0xFCF7FF,
    surface_container_highest: 0xE8E0EE,
    input_bg: 0xFFFFFF,
    border: 0xE0DAE6,
    outline_variant: 0xC5C6D0,
    outline: 0x757780,
    on_surface: 0x1B1B1F,
    body: 0x44464F,
    on_surface_variant: 0x44464F,
    on_surface_faint: 0x757780,
    primary: 0x0058CA,
    primary_text: 0x0058CA,
    secondary: 0x0058CA,
    on_secondary: 0xFFFFFF,
    secondary_container: 0xD9E2FF,
    on_secondary_container: 0x001945,
    tertiary: 0x006E1B,
    on_tertiary: 0xFFFFFF,
    warning: 0xB27D16,
    success: 0x006E1B,
    scrim: 0x00000073,
    tracker_muted: 0x757780,
};

pub const THEMES: &[ThemeInfo] = &[
    ThemeInfo {
        id: "classic",
        name: "Classic",
        dark: CLASSIC_DARK,
        light: CLASSIC_LIGHT,
    },
    ThemeInfo {
        id: "tidal_wave",
        name: "Tidal Wave",
        dark: TIDAL_WAVE_DARK,
        light: TIDAL_WAVE_LIGHT,
    },
    ThemeInfo {
        id: "default",
        name: "Default",
        dark: DEFAULT_DARK,
        light: DEFAULT_LIGHT,
    },
    ThemeInfo {
        id: "cloudflare",
        name: "Cloudflare",
        dark: palettes::CLOUDFLARE_DARK,
        light: palettes::CLOUDFLARE_LIGHT,
    },
    ThemeInfo {
        id: "cottoncandy",
        name: "Cottoncandy",
        dark: palettes::COTTONCANDY_DARK,
        light: palettes::COTTONCANDY_LIGHT,
    },
    ThemeInfo {
        id: "doom",
        name: "Doom",
        dark: palettes::DOOM_DARK,
        light: palettes::DOOM_LIGHT,
    },
    ThemeInfo {
        id: "green_apple",
        name: "Green Apple",
        dark: palettes::GREEN_APPLE_DARK,
        light: palettes::GREEN_APPLE_LIGHT,
    },
    ThemeInfo {
        id: "lavender",
        name: "Lavender",
        dark: palettes::LAVENDER_DARK,
        light: palettes::LAVENDER_LIGHT,
    },
    ThemeInfo {
        id: "matrix",
        name: "Matrix",
        dark: palettes::MATRIX_DARK,
        light: palettes::MATRIX_LIGHT,
    },
    ThemeInfo {
        id: "midnight_dusk",
        name: "Midnight Dusk",
        dark: palettes::MIDNIGHT_DUSK_DARK,
        light: palettes::MIDNIGHT_DUSK_LIGHT,
    },
    ThemeInfo {
        id: "mocha",
        name: "Mocha",
        dark: palettes::MOCHA_DARK,
        light: palettes::MOCHA_LIGHT,
    },
    ThemeInfo {
        id: "monochrome",
        name: "Monochrome",
        dark: palettes::MONOCHROME_DARK,
        light: palettes::MONOCHROME_LIGHT,
    },
    ThemeInfo {
        id: "nord",
        name: "Nord",
        dark: palettes::NORD_DARK,
        light: palettes::NORD_LIGHT,
    },
    ThemeInfo {
        id: "sapphire",
        name: "Sapphire",
        dark: palettes::SAPPHIRE_DARK,
        light: palettes::SAPPHIRE_LIGHT,
    },
    ThemeInfo {
        id: "strawberry",
        name: "Strawberry Daiquiri",
        dark: palettes::STRAWBERRY_DARK,
        light: palettes::STRAWBERRY_LIGHT,
    },
    ThemeInfo {
        id: "tako",
        name: "Tako",
        dark: palettes::TAKO_DARK,
        light: palettes::TAKO_LIGHT,
    },
    ThemeInfo {
        id: "teal_turquoise",
        name: "Teal & Turquoise",
        dark: palettes::TEAL_TURQUOISE_DARK,
        light: palettes::TEAL_TURQUOISE_LIGHT,
    },
    ThemeInfo {
        id: "tokyo_night",
        name: "Tokyo Night",
        dark: palettes::TOKYO_NIGHT_DARK,
        light: palettes::TOKYO_NIGHT_LIGHT,
    },
    ThemeInfo {
        id: "yin_yang",
        name: "Yin & Yang",
        dark: palettes::YIN_YANG_DARK,
        light: palettes::YIN_YANG_LIGHT,
    },
    ThemeInfo {
        id: "yotsuba",
        name: "Yotsuba",
        dark: palettes::YOTSUBA_DARK,
        light: palettes::YOTSUBA_LIGHT,
    },
];

static ACTIVE: std::sync::RwLock<Theme> = std::sync::RwLock::new(CLASSIC_DARK);
static IS_DARK: AtomicBool = AtomicBool::new(true);

pub fn theme() -> Theme {
    *ACTIVE.read().expect("theme lock")
}

pub fn set_theme(t: Theme) {
    *ACTIVE.write().expect("theme lock") = t;
}

pub fn is_dark() -> bool {
    IS_DARK.load(Ordering::Relaxed)
}

fn find_theme(id: &str) -> &'static ThemeInfo {
    THEMES.iter().find(|t| t.id == id).unwrap_or(&THEMES[0])
}

pub fn active_id(app_theme: &str) -> &'static str {
    if app_theme == "custom" {
        "custom"
    } else {
        find_theme(app_theme).id
    }
}

pub fn theme_name(id: &str) -> &'static str {
    find_theme(id).name
}

/// Parses a `#RRGGBB` or `RRGGBB` hex string into a 24-bit `0xRRGGBB` value.
pub fn parse_hex(s: &str) -> Option<u32> {
    let hex = s.trim();
    let hex = hex.strip_prefix('#').unwrap_or(hex);
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}

pub fn format_hex(rgb: u32) -> String {
    format!("#{:06X}", rgb & 0xFFFFFF)
}

/// Converts a 24-bit RGB color to `(hue in 0.0..360.0, sat in 0.0..=1.0, val in 0.0..=1.0)`.
pub fn rgb_to_hsv(rgb: u32) -> (f32, f32, f32) {
    let r = ((rgb >> 16) & 0xFF) as f32 / 255.0;
    let g = ((rgb >> 8) & 0xFF) as f32 / 255.0;
    let b = (rgb & 0xFF) as f32 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let h = if delta <= 1e-6 {
        0.0
    } else if (max - r).abs() <= 1e-6 {
        60.0 * (((g - b) / delta).rem_euclid(6.0))
    } else if (max - g).abs() <= 1e-6 {
        60.0 * (((b - r) / delta) + 2.0)
    } else {
        60.0 * (((r - g) / delta) + 4.0)
    };
    let s = if max <= 1e-6 { 0.0 } else { delta / max };
    (h.rem_euclid(360.0), s, max)
}

/// Converts `(hue in degrees, sat in 0..=1, val in 0..=1)` to a 24-bit `0xRRGGBB` color.
pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> u32 {
    let h = h.rem_euclid(360.0);
    let s = s.clamp(0.0, 1.0);
    let v = v.clamp(0.0, 1.0);
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = v - c;
    let (r1, g1, b1) = if h < 60.0 {
        (c, x, 0.0)
    } else if h < 120.0 {
        (x, c, 0.0)
    } else if h < 180.0 {
        (0.0, c, x)
    } else if h < 240.0 {
        (0.0, x, c)
    } else if h < 300.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    let to_u8 = |ch: f32| ((ch + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    ((to_u8(r1) as u32) << 16) | ((to_u8(g1) as u32) << 8) | (to_u8(b1) as u32)
}

/// WCAG relative luminance of a 24-bit sRGB color.
pub fn relative_luminance(rgb: u32) -> f32 {
    let lin = |shift: u32| {
        let c = ((rgb >> shift) & 0xFF) as f32 / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(16) + 0.7152 * lin(8) + 0.0722 * lin(0)
}

/// Picks a high-contrast dark or light foreground color for `bg`.
pub fn contrast_fg(bg: u32) -> u32 {
    if relative_luminance(bg) > 0.20 {
        0x111114
    } else {
        0xFFFFFF
    }
}

fn mix_rgb(a: u32, b: u32, t: f32) -> u32 {
    let t = t.clamp(0.0, 1.0);
    let mix_ch = |shift: u32| {
        let ca = ((a >> shift) & 0xFF) as f32;
        let cb = ((b >> shift) & 0xFF) as f32;
        (ca + (cb - ca) * t).round().clamp(0.0, 255.0) as u8
    };
    ((mix_ch(16) as u32) << 16) | ((mix_ch(8) as u32) << 8) | (mix_ch(0) as u32)
}

pub fn system_dark(window: &gpui::Window) -> bool {
    matches!(
        window.appearance(),
        gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
    )
}

pub fn apply_pure_black(mut t: Theme, dark: bool, pure_black: bool) -> Theme {
    if dark && pure_black {
        t.background = 0x000000;
        t.on_surface = 0xFFFFFF;
        t.surface_container = 0x0C0C0C;
        t.surface_container_high = 0x131313;
        t.surface_container_highest = 0x1B1B1B;
        t.input_bg = 0x0C0C0C;
    }
    t
}

pub fn compose_custom(custom: &crate::store::CustomTheme, dark: bool) -> Theme {
    let pick_preset = |id: &str| {
        let resolved_id = if id.is_empty() { &custom.base } else { id };
        if parse_hex(resolved_id).is_some() {
            if dark { DEFAULT_DARK } else { DEFAULT_LIGHT }
        } else {
            let info = find_theme(resolved_id);
            if dark { info.dark } else { info.light }
        }
    };

    let base_is_hex = parse_hex(&custom.base).is_some();
    let mut t = if let Some(bg) = parse_hex(&custom.base) {
        let light_bg = relative_luminance(bg) > 0.25;
        let mut base = if light_bg {
            DEFAULT_LIGHT
        } else {
            DEFAULT_DARK
        };
        base.background = bg;
        if !light_bg {
            base.surface_container = mix_rgb(bg, 0xFFFFFF, 0.05);
            base.surface_container_high = mix_rgb(bg, 0xFFFFFF, 0.09);
            base.surface_container_highest = mix_rgb(bg, 0xFFFFFF, 0.14);
            base.input_bg = mix_rgb(bg, 0x000000, 0.18);
            base.border = mix_rgb(bg, 0xFFFFFF, 0.14);
            base.outline_variant = mix_rgb(bg, 0xFFFFFF, 0.11);
            base.outline = mix_rgb(bg, 0xFFFFFF, 0.28);
            base.on_surface = mix_rgb(0xFFFFFF, bg, 0.08);
            base.body = mix_rgb(0xFFFFFF, bg, 0.22);
            base.on_surface_variant = mix_rgb(0xFFFFFF, bg, 0.34);
            base.on_surface_faint = mix_rgb(0xFFFFFF, bg, 0.48);
            base.tracker_muted = base.on_surface_faint;
        } else {
            base.surface_container = mix_rgb(bg, 0x000000, 0.05);
            base.surface_container_high = mix_rgb(bg, 0x000000, 0.09);
            base.surface_container_highest = mix_rgb(bg, 0x000000, 0.14);
            base.input_bg = mix_rgb(bg, 0xFFFFFF, 0.65);
            base.border = mix_rgb(bg, 0x000000, 0.15);
            base.outline_variant = mix_rgb(bg, 0x000000, 0.11);
            base.outline = mix_rgb(bg, 0x000000, 0.30);
            base.on_surface = mix_rgb(0x111114, bg, 0.06);
            base.body = mix_rgb(0x111114, bg, 0.22);
            base.on_surface_variant = mix_rgb(0x111114, bg, 0.38);
            base.on_surface_faint = mix_rgb(0x111114, bg, 0.52);
            base.tracker_muted = base.on_surface_faint;
        }
        base
    } else {
        pick_preset(&custom.base)
    };

    if let Some(c) = parse_hex(&custom.primary) {
        t.primary = c;
        t.primary_text = c;
    } else if !custom.primary.is_empty() || !base_is_hex {
        let primary = pick_preset(&custom.primary);
        t.primary = primary.primary;
        t.primary_text = primary.primary_text;
    }

    if let Some(c) = parse_hex(&custom.container) {
        t.secondary_container = c;
        t.on_secondary_container = contrast_fg(c);
    } else if !custom.container.is_empty() || !base_is_hex {
        let container = pick_preset(&custom.container);
        t.secondary_container = container.secondary_container;
        t.on_secondary_container = container.on_secondary_container;
    }

    if let Some(c) = parse_hex(&custom.badges) {
        t.secondary = c;
        t.on_secondary = contrast_fg(c);
        let (h, s, v) = rgb_to_hsv(c);
        t.tertiary = if s > 0.08 {
            hsv_to_rgb((h + 45.0).rem_euclid(360.0), s, v)
        } else {
            mix_rgb(
                c,
                if relative_luminance(c) > 0.25 {
                    0x000000
                } else {
                    0xFFFFFF
                },
                0.22,
            )
        };
        t.on_tertiary = contrast_fg(t.tertiary);
    } else if !custom.badges.is_empty() || !base_is_hex {
        let badges = pick_preset(&custom.badges);
        t.secondary = badges.secondary;
        t.on_secondary = badges.on_secondary;
        t.tertiary = badges.tertiary;
        t.on_tertiary = badges.on_tertiary;
    }

    t
}

/// Returns the active 24-bit RGB color for custom theme slot `0..=3`.
pub fn custom_slot_rgb(custom: &crate::store::CustomTheme, slot: usize, dark: bool) -> u32 {
    if let Some(c) = parse_hex(custom.slot(slot)) {
        return c;
    }
    let t = compose_custom(custom, dark);
    match slot {
        0 => t.background,
        1 => t.primary,
        2 => t.secondary_container,
        _ => t.secondary,
    }
}

pub fn resolve(
    app_theme: &str,
    mode: ThemeMode,
    system_is_dark: bool,
    pure_black: bool,
) -> (Theme, bool) {
    let dark = match mode {
        ThemeMode::System => system_is_dark,
        ThemeMode::Dark => true,
        ThemeMode::Light => false,
    };
    let info = find_theme(app_theme);
    let t = if dark { info.dark } else { info.light };
    (apply_pure_black(t, dark, pure_black), dark)
}

pub fn resolve_prefs(prefs: &Prefs, system_is_dark: bool) -> (Theme, bool) {
    let dark = match prefs.theme_mode {
        ThemeMode::System => system_is_dark,
        ThemeMode::Dark => true,
        ThemeMode::Light => false,
    };
    let base = if prefs.app_theme == "custom" {
        compose_custom(&prefs.custom_theme, dark)
    } else {
        let info = find_theme(&prefs.app_theme);
        if dark { info.dark } else { info.light }
    };
    (apply_pure_black(base, dark, prefs.pure_black), dark)
}

pub fn apply(prefs: &Prefs, system_is_dark: bool) {
    let (resolved, dark) = resolve_prefs(prefs, system_is_dark);
    IS_DARK.store(dark, Ordering::Relaxed);
    set_theme(resolved);
}

pub fn with_alpha(hex: u32, alpha: u8) -> gpui::Rgba {
    gpui::rgba((hex << 8) | alpha as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_dark_and_light_modes() {
        let (t, dark) = resolve("classic", ThemeMode::Dark, false, false);
        assert!(dark);
        assert_eq!(t, CLASSIC_DARK);

        let (t, dark) = resolve("", ThemeMode::Light, true, false);
        assert!(!dark);
        assert_eq!(t, CLASSIC_LIGHT);
    }

    #[test]
    fn resolves_system_mode() {
        let (t, dark) = resolve("classic", ThemeMode::System, true, false);
        assert!(dark);
        assert_eq!(t, CLASSIC_DARK);

        let (t, dark) = resolve("classic", ThemeMode::System, false, false);
        assert!(!dark);
        assert_eq!(t, CLASSIC_LIGHT);
    }

    #[test]
    fn pure_black_only_applies_to_dark_mode() {
        let (t, dark) = resolve("classic", ThemeMode::Dark, false, true);
        assert!(dark);
        assert_eq!(t.background, 0x000000);
        assert_eq!(t.surface_container, 0x0C0C0C);
        assert_eq!(t.surface_container_high, 0x131313);
        assert_eq!(t.surface_container_highest, 0x1B1B1B);
        assert_eq!(t.on_surface, 0xFFFFFF);

        let (t, dark) = resolve("classic", ThemeMode::Light, true, true);
        assert!(!dark);
        assert_eq!(t, CLASSIC_LIGHT);
    }

    #[test]
    fn resolves_tidal_wave_and_default_themes() {
        let (t, dark) = resolve("tidal_wave", ThemeMode::Dark, false, false);
        assert!(dark);
        assert_eq!(t, TIDAL_WAVE_DARK);

        let (t, dark) = resolve("tidal_wave", ThemeMode::Light, true, false);
        assert!(!dark);
        assert_eq!(t, TIDAL_WAVE_LIGHT);

        let (t, dark) = resolve("tidal_wave", ThemeMode::Dark, false, true);
        assert!(dark);
        assert_eq!(t.background, 0x000000);
        assert_eq!(t.primary, 0x5ED4FC);
        assert_eq!(t.secondary_container, 0x004D61);

        let (t, dark) = resolve("default", ThemeMode::Dark, false, false);
        assert!(dark);
        assert_eq!(t, DEFAULT_DARK);

        let (t, dark) = resolve("default", ThemeMode::Light, true, false);
        assert!(!dark);
        assert_eq!(t, DEFAULT_LIGHT);
    }

    #[test]
    fn all_themes_have_unique_ids_and_resolve_all_modes() {
        let mut ids = std::collections::HashSet::new();
        assert_eq!(THEMES.len(), 20);
        for info in THEMES {
            assert!(!info.name.is_empty());
            assert!(ids.insert(info.id), "duplicate theme id {}", info.id);

            let (dark_t, dark) = resolve(info.id, ThemeMode::Dark, false, false);
            assert!(dark);
            assert_eq!(dark_t, info.dark);

            let (light_t, dark) = resolve(info.id, ThemeMode::Light, true, false);
            assert!(!dark);
            assert_eq!(light_t, info.light);

            let (pure_t, dark) = resolve(info.id, ThemeMode::Dark, false, true);
            assert!(dark);
            assert_eq!(pure_t.background, 0x000000);
            assert_eq!(pure_t.on_surface, 0xFFFFFF);
        }
    }

    #[test]
    fn custom_theme_composes_elements_and_respects_pure_black() {
        let mut prefs = Prefs::default();
        prefs.app_theme = "custom".into();
        prefs.theme_mode = ThemeMode::Dark;
        prefs.custom_theme = crate::store::CustomTheme {
            base: "nord".into(),
            primary: "tidal_wave".into(),
            container: "classic".into(),
            badges: "default".into(),
        };
        assert_eq!(active_id("custom"), "custom");

        let (t, dark) = resolve_prefs(&prefs, false);
        assert!(dark);
        assert_eq!(t.background, palettes::NORD_DARK.background);
        assert_eq!(t.primary, TIDAL_WAVE_DARK.primary);
        assert_eq!(t.secondary_container, CLASSIC_DARK.secondary_container);
        assert_eq!(t.secondary, DEFAULT_DARK.secondary);
        assert_eq!(t.tertiary, DEFAULT_DARK.tertiary);

        prefs.pure_black = true;
        let (pure, dark) = resolve_prefs(&prefs, false);
        assert!(dark);
        assert_eq!(pure.background, 0x000000);
        assert_eq!(pure.primary, TIDAL_WAVE_DARK.primary);

        prefs.theme_mode = ThemeMode::Light;
        let (light, dark) = resolve_prefs(&prefs, true);
        assert!(!dark);
        assert_eq!(light.background, palettes::NORD_LIGHT.background);
        assert_eq!(light.primary, TIDAL_WAVE_LIGHT.primary);
    }

    #[test]
    fn hex_parse_and_format() {
        assert_eq!(parse_hex("#5ED4FC"), Some(0x5ED4FC));
        assert_eq!(parse_hex("  5ed4fc "), Some(0x5ED4FC));
        assert_eq!(parse_hex("#000000"), Some(0x000000));
        assert_eq!(parse_hex("#123"), None);
        assert_eq!(parse_hex("#1234567"), None);
        assert_eq!(parse_hex("#GGGGGG"), None);
        assert_eq!(format_hex(0x005ed4fc), "#5ED4FC");
    }

    #[test]
    fn hsv_rgb_round_trip() {
        for &rgb in &[
            0xFF0000, 0x00FF00, 0x0000FF, 0xFFFF00, 0x00FFFF, 0xFF00FF, 0x000000, 0xFFFFFF,
            0x808080, 0x5ED4FC, 0x2B4C7E,
        ] {
            let (h, s, v) = rgb_to_hsv(rgb);
            let back = hsv_to_rgb(h, s, v);
            assert_eq!(
                back, rgb,
                "round trip mismatch for #{rgb:06X}: hsv=({h}, {s}, {v}) -> #{back:06X}"
            );
        }
    }

    #[test]
    fn custom_theme_supports_hex_colors_and_mixed_slots() {
        let mut prefs = Prefs::default();
        prefs.app_theme = "custom".into();
        prefs.theme_mode = ThemeMode::Dark;
        prefs.custom_theme = crate::store::CustomTheme {
            base: "#121820".into(),
            primary: "#FF66AA".into(),
            container: "#204060".into(),
            badges: "tidal_wave".into(),
        };

        let (t, dark) = resolve_prefs(&prefs, false);
        assert!(dark);
        assert_eq!(t.background, 0x121820);
        assert!(relative_luminance(t.on_surface) > 0.7);
        assert_eq!(t.primary, 0xFF66AA);
        assert_eq!(t.secondary_container, 0x204060);
        assert_eq!(t.on_secondary_container, 0xFFFFFF);
        assert_eq!(t.secondary, TIDAL_WAVE_DARK.secondary);

        prefs.custom_theme.base = "#F5F7FA".into();
        prefs.custom_theme.badges = "#E03A1B".into();
        prefs.pure_black = true;
        let (light_base, _) = resolve_prefs(&prefs, false);
        assert_eq!(light_base.background, 0x000000);
        prefs.pure_black = false;
        let (light_base, _) = resolve_prefs(&prefs, false);
        assert_eq!(light_base.background, 0xF5F7FA);
        assert!(relative_luminance(light_base.on_surface) < 0.1);
        assert_eq!(light_base.secondary, 0xE03A1B);
        assert_eq!(light_base.on_secondary, 0xFFFFFF);
    }
}
