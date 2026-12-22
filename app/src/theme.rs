//! Names for the app's colours.

use gpui::Rgba;

// Colour names that `rgb` looks up in the theme
pub const BG: u32 = 1;
/// The sidebar and the panel a series opens in
pub const PANEL_BG: u32 = 2;
pub const SURFACE: u32 = 3;
/// A surface inside the sidebar or a panel
pub const INSET: u32 = 4;
pub const HOVER: u32 = 5;
pub const BORDER: u32 = 6;
/// The chosen sidebar row
pub const NAV: u32 = 7;
pub const RULE: u32 = 8;
pub const LINE: u32 = 9;
pub const TEXT: u32 = 10;
pub const BODY: u32 = 11;
pub const MUTED: u32 = 12;
pub const FAINT: u32 = 13;
pub const ACCENT: u32 = 14;
pub const ACCENT_TEXT: u32 = 15;
pub const ON_ACCENT: u32 = 16;
/// Incognito's button while it is on
pub const WASH: u32 = 17;
/// A chosen option
pub const SEL: u32 = 18;
pub const ON_SEL: u32 = 19;
/// Progress bars and the track behind them
pub const BAR: u32 = 20;
pub const TRACK: u32 = 21;
/// The label on a cover you're reading
pub const TAG: u32 = 22;
pub const ON_TAG: u32 = 23;
/// How far into a chapter you are
pub const PART: u32 = 24;
pub const BAD: u32 = 25;
pub const BAD_DOT: u32 = 26;
pub const OK: u32 = 27;
pub const BUSY: u32 = 28;
pub const FIELD: u32 = 29;
pub const FIELD_FOCUS: u32 = 30;
/// Behind a tracker's logo
pub const TILE: u32 = 31;
/// Small text over a series' backdrop
pub const HERO_KICKER: u32 = 32;
pub const HERO_NOTE: u32 = 33;
/// Dims a cover you're caught up on
pub const FADE: u32 = 34;
/// A row or tile under the pointer
pub const ROW: u32 = 35;
const N: usize = 36;

/// Labels on covers are the same in every theme
pub const SHADE: u32 = 0x0D0C0B;
pub const ON_SHADE: u32 = 0xEDE6D8;

/// Nano's colours, in the order of the names
static COLORS: [u32; N] = [
    0, 0x0D0C0B, 0x11100E, 0x1A1816, 0x1A1816, 0x24211D, 0x24211D, 0x1A1816, 0x1E1B18, 0x3A352F, 0xEDE6D8, 0xC9C1B3,
    0xA39C90, 0x857E73, 0xFF4A2B, 0xFF6A4D, 0x0D0C0B, 0x2B1611, 0xEDE6D8, 0x0D0C0B, 0xFF4A2B, 0x3A352F, 0xFF4A2B, 0x0D0C0B,
    0xFF6A4D, 0xFF6A4D, 0xFF4A2B, 0x6FBF73, 0xC9A24B, 0x141210, 0x5A544B, 0xB5AD9F, 0xFF6A4D, 0xA39C90, 0x0D0C0B, 0x1A1816,
];

fn look_up(color: u32) -> u32 {
    if (1..N as u32).contains(&color) { COLORS[color as usize] } else { color }
}

pub fn rgb(color: u32) -> Rgba {
    gpui::rgb(look_up(color))
}

/// `a` goes up to 0xFF
pub fn alpha(color: u32, a: u32) -> Rgba {
    gpui::rgba(look_up(color) << 8 | a)
}
