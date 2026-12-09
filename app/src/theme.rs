/// Semantic color roles for the UI. Classic dark is the default until theme selection is wired.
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

static ACTIVE: std::sync::RwLock<Theme> = std::sync::RwLock::new(CLASSIC_DARK);

pub fn theme() -> Theme {
    *ACTIVE.read().expect("theme lock")
}

pub fn set_theme(t: Theme) {
    *ACTIVE.write().expect("theme lock") = t;
}

pub fn with_alpha(hex: u32, alpha: u8) -> gpui::Rgba {
    gpui::rgba((hex << 8) | alpha as u32)
}
