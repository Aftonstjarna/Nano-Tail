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
    ThemeInfo { id: "classic", name: "Classic", dark: CLASSIC_DARK, light: CLASSIC_LIGHT },
    ThemeInfo { id: "tidal_wave", name: "Tidal Wave", dark: TIDAL_WAVE_DARK, light: TIDAL_WAVE_LIGHT },
    ThemeInfo { id: "default", name: "Default", dark: DEFAULT_DARK, light: DEFAULT_LIGHT },
    ThemeInfo { id: "cloudflare", name: "Cloudflare", dark: palettes::CLOUDFLARE_DARK, light: palettes::CLOUDFLARE_LIGHT },
    ThemeInfo { id: "cottoncandy", name: "Cottoncandy", dark: palettes::COTTONCANDY_DARK, light: palettes::COTTONCANDY_LIGHT },
    ThemeInfo { id: "doom", name: "Doom", dark: palettes::DOOM_DARK, light: palettes::DOOM_LIGHT },
    ThemeInfo { id: "green_apple", name: "Green Apple", dark: palettes::GREEN_APPLE_DARK, light: palettes::GREEN_APPLE_LIGHT },
    ThemeInfo { id: "lavender", name: "Lavender", dark: palettes::LAVENDER_DARK, light: palettes::LAVENDER_LIGHT },
    ThemeInfo { id: "matrix", name: "Matrix", dark: palettes::MATRIX_DARK, light: palettes::MATRIX_LIGHT },
    ThemeInfo { id: "midnight_dusk", name: "Midnight Dusk", dark: palettes::MIDNIGHT_DUSK_DARK, light: palettes::MIDNIGHT_DUSK_LIGHT },
    ThemeInfo { id: "mocha", name: "Mocha", dark: palettes::MOCHA_DARK, light: palettes::MOCHA_LIGHT },
    ThemeInfo { id: "monochrome", name: "Monochrome", dark: palettes::MONOCHROME_DARK, light: palettes::MONOCHROME_LIGHT },
    ThemeInfo { id: "nord", name: "Nord", dark: palettes::NORD_DARK, light: palettes::NORD_LIGHT },
    ThemeInfo { id: "sapphire", name: "Sapphire", dark: palettes::SAPPHIRE_DARK, light: palettes::SAPPHIRE_LIGHT },
    ThemeInfo { id: "strawberry", name: "Strawberry Daiquiri", dark: palettes::STRAWBERRY_DARK, light: palettes::STRAWBERRY_LIGHT },
    ThemeInfo { id: "tako", name: "Tako", dark: palettes::TAKO_DARK, light: palettes::TAKO_LIGHT },
    ThemeInfo { id: "teal_turquoise", name: "Teal & Turquoise", dark: palettes::TEAL_TURQUOISE_DARK, light: palettes::TEAL_TURQUOISE_LIGHT },
    ThemeInfo { id: "tokyo_night", name: "Tokyo Night", dark: palettes::TOKYO_NIGHT_DARK, light: palettes::TOKYO_NIGHT_LIGHT },
    ThemeInfo { id: "yin_yang", name: "Yin & Yang", dark: palettes::YIN_YANG_DARK, light: palettes::YIN_YANG_LIGHT },
    ThemeInfo { id: "yotsuba", name: "Yotsuba", dark: palettes::YOTSUBA_DARK, light: palettes::YOTSUBA_LIGHT },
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

pub fn system_dark(window: &gpui::Window) -> bool {
    matches!(window.appearance(), gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark)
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
    let pick = |id: &str| {
        let info = find_theme(if id.is_empty() { &custom.base } else { id });
        if dark { info.dark } else { info.light }
    };
    let mut t = pick(&custom.base);
    let primary = pick(&custom.primary);
    t.primary = primary.primary;
    t.primary_text = primary.primary_text;
    let container = pick(&custom.container);
    t.secondary_container = container.secondary_container;
    t.on_secondary_container = container.on_secondary_container;
    let badges = pick(&custom.badges);
    t.secondary = badges.secondary;
    t.on_secondary = badges.on_secondary;
    t.tertiary = badges.tertiary;
    t.on_tertiary = badges.on_tertiary;
    t
}

pub fn resolve(app_theme: &str, mode: ThemeMode, system_is_dark: bool, pure_black: bool) -> (Theme, bool) {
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
}
