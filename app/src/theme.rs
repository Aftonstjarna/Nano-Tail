use crate::store::{Prefs, ThemeMode};
use std::sync::atomic::{AtomicBool, Ordering};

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

pub fn system_dark(window: &gpui::Window) -> bool {
    matches!(window.appearance(), gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark)
}

pub fn resolve(_app_theme: &str, mode: ThemeMode, system_is_dark: bool, pure_black: bool) -> (Theme, bool) {
    let dark = match mode {
        ThemeMode::System => system_is_dark,
        ThemeMode::Dark => true,
        ThemeMode::Light => false,
    };
    let mut t = if dark { CLASSIC_DARK } else { CLASSIC_LIGHT };
    if dark && pure_black {
        t.background = 0x000000;
        t.on_surface = 0xFFFFFF;
        t.surface_container = 0x0C0C0C;
        t.surface_container_high = 0x131313;
        t.surface_container_highest = 0x1B1B1B;
        t.input_bg = 0x0C0C0C;
    }
    (t, dark)
}

pub fn apply(prefs: &Prefs, system_is_dark: bool) {
    let (resolved, dark) = resolve(&prefs.app_theme, prefs.theme_mode, system_is_dark, prefs.pure_black);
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
}
