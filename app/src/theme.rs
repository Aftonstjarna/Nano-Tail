//! The colour themes, each in two designs.

use crate::u;
use gpui::{Div, Rgba, Styled, div, px};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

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

pub struct Theme {
    /// Saved in the library, so it never changes
    pub id: &'static str,
    pub name: &'static str,
    pub light: bool,
    /// In the order `colors` takes them apart
    base: [u32; 16],
    /// Floating: page, card, inside a card, rule, line
    float: [u32; 5],
    /// Filled buttons and cards without outlines
    flat: bool,
    /// A second colour: fill, text on it, text in it
    second: Option<[u32; 3]>,
    /// Heavy outlines in this colour
    frame: Option<u32>,
    /// The accent in the reader, which stays dark
    night: u32,
}

const PLAIN: Theme = Theme {
    id: "",
    name: "",
    light: false,
    base: [0; 16],
    float: [0; 5],
    flat: false,
    second: None,
    frame: None,
    night: 0,
};

pub static THEMES: [Theme; 12] = [
    Theme {
        id: "nano",
        name: "Nano",
        base: [
            0x0D0C0B, 0x11100E, 0x1A1816, 0x1E1B18, 0x3A352F, 0xEDE6D8, 0xC9C1B3, 0xA39C90,
            0x857E73, 0xFF4A2B, 0xFF6A4D, 0x0D0C0B, 0x2B1611, 0x1A1816, 0xEDE6D8, 0x0D0C0B,
        ],
        float: [0x0D0C0B, 0x1A1815, 0x1F1C18, 0x2D2924, 0x464039],
        ..PLAIN
    },
    Theme {
        id: "duo",
        name: "Duo",
        base: [
            0x131315, 0x19191C, 0x202024, 0x27272C, 0x3B3B43, 0xF3F2EF, 0xCBCACA, 0xA5A4A8,
            0x8F8E94, 0x8F7FFF, 0xAFA4FF, 0x121214, 0x28243F, 0x28263A, 0xF3F2EF, 0x131315,
        ],
        float: [0x131315, 0x222226, 0x2C2C32, 0x323238, 0x494952],
        second: Some([0xFFB84D, 0x17130B, 0xFFB84D]),
        ..PLAIN
    },
    Theme {
        id: "hush",
        name: "Hush",
        base: [
            0x232325, 0x1C1C1E, 0x2D2D30, 0x313134, 0x47474C, 0xEEEEEC, 0xCBCBC9, 0xAEAEAD,
            0x9E9E9E, 0xA3CDB8, 0xB0D6C3, 0x14201A, 0x2B3631, 0x2F3231, 0x3C4642, 0xEEEEEC,
        ],
        float: [0x232325, 0x2F2F32, 0x38383C, 0x3E3E42, 0x525257],
        flat: true,
        ..PLAIN
    },
    Theme {
        id: "wire",
        name: "Wire",
        base: [
            0x000000, 0x000000, 0x000000, 0x262626, 0x454545, 0xF5F5F5, 0xC6C6C6, 0x9C9C9C,
            0x8C8C8C, 0xC8F031, 0xC8F031, 0x000000, 0x1A2006, 0x1A2006, 0x2C360B, 0xF5F5F5,
        ],
        float: [0x000000, 0x000000, 0x000000, 0x262626, 0x454545],
        ..PLAIN
    },
    Theme {
        id: "mono",
        name: "Mono",
        base: [
            0x101010, 0x151515, 0x1C1C1C, 0x262626, 0x3C3C3C, 0xF4F4F4, 0xCCCCCC, 0xA3A3A3,
            0x8D8D8D, 0xF4F4F4, 0xF4F4F4, 0x101010, 0x2A2A2A, 0x262626, 0x383838, 0xF4F4F4,
        ],
        float: [0x101010, 0x1F1F1F, 0x292929, 0x303030, 0x464646],
        ..PLAIN
    },
    Theme {
        id: "sky",
        name: "Sky",
        base: [
            0x111113, 0x151518, 0x1D1D21, 0x28282C, 0x3A3A40, 0xF2F2F3, 0xCACACD, 0xA5A5AA,
            0x909096, 0x6CC4FF, 0x8CD1FF, 0x08151E, 0x1D3240, 0x1D2E39, 0x27475B, 0xF2F2F3,
        ],
        float: [0x111113, 0x1E1E22, 0x1E1E22, 0x2D2D32, 0x3F3F46],
        ..PLAIN
    },
    Theme {
        id: "slate",
        name: "Slate",
        base: [
            0x1A1B1C, 0x2B2C2E, 0x28292B, 0x3A3B3E, 0x4D4F52, 0xF3F3F2, 0xD2D2D1, 0xB4B4B4,
            0xA6A6A7, 0xF7A928, 0xFFBE55, 0x1E1405, 0x453720, 0x453A29, 0x57431F, 0xF3F3F2,
        ],
        float: [0x1A1B1C, 0x2B2C2E, 0x38393C, 0x3E3F42, 0x535558],
        ..PLAIN
    },
    Theme {
        id: "lilac",
        name: "Lilac",
        light: true,
        base: [
            0xFFFFFF, 0xF5F5F7, 0xF7F7F9, 0xE4E4E8, 0xD3D3D9, 0x18181B, 0x38383D, 0x57575E,
            0x606068, 0x916DEF, 0x6540C2, 0x18181B, 0xF0EAFE, 0xEFE9FE, 0xE0D6FB, 0x18181B,
        ],
        float: [0xE9E9EC, 0xFFFFFF, 0xFFFFFF, 0xEAEAED, 0xD3D3D9],
        night: 0xAB90F5,
        ..PLAIN
    },
    Theme {
        id: "panels",
        name: "Panels",
        light: true,
        base: [
            0xFFFFFF, 0xFFFFFF, 0xFFFFFF, 0xD9D9D5, 0x141414, 0x141414, 0x353533, 0x575754,
            0x656562, 0x2457E6, 0x1C48C4, 0xFFFFFF, 0xE3EAFD, 0xE3EAFD, 0xD3DEFC, 0x141414,
        ],
        float: [0xEDEDEA, 0xFFFFFF, 0xFFFFFF, 0xD9D9D5, 0x141414],
        frame: Some(0x141414),
        night: 0x7F9FFF,
        ..PLAIN
    },
    Theme {
        id: "riso",
        name: "Riso",
        light: true,
        base: [
            0xF7F7F7, 0xEFEFEF, 0xFFFFFF, 0xE0E0E0, 0xC8C8C8, 0x171717, 0x383838, 0x575757,
            0x616161, 0x00786C, 0x00695E, 0xFFFFFF, 0xD9ECE9, 0xDDEBE9, 0xCBE4E0, 0x171717,
        ],
        float: [0xE6E6E6, 0xFFFFFF, 0xFFFFFF, 0xE6E6E6, 0xCDCDCD],
        second: Some([0xFF6F59, 0x1D0D09, 0x00695E]),
        night: 0xFF6F59,
        ..PLAIN
    },
    Theme {
        id: "ink",
        name: "Ink",
        light: true,
        base: [
            0xFFFFFF, 0xF7F7F7, 0xF7F7F7, 0xE5E5E5, 0xCBCBCB, 0x121212, 0x353535, 0x585858,
            0x666666, 0x161616, 0x121212, 0xFFFFFF, 0xE6E6E6, 0xE9E9E9, 0xDEDEDE, 0x121212,
        ],
        float: [0xE8E8E8, 0xFFFFFF, 0xFFFFFF, 0xE7E7E7, 0xCECECE],
        night: 0xF4F4F4,
        ..PLAIN
    },
    Theme {
        id: "linen",
        name: "Linen",
        light: true,
        base: [
            0xF1F0ED, 0xE9E8E4, 0xFFFFFF, 0xDBDAD6, 0xC6C5C0, 0x1C1B1A, 0x3C3B39, 0x565552,
            0x5C5B58, 0xA63A63, 0x8C2B50, 0xFFFFFF, 0xEDD9DF, 0xE9D9DD, 0xE6CDD5, 0x1C1B1A,
        ],
        float: [0xE3E1DC, 0xFBFAF8, 0xE6E3DD, 0xE4E2DE, 0xCBC9C4],
        flat: true,
        night: 0xE58BAB,
        ..PLAIN
    },
];

/// Part of the way from one colour to another
fn mix(a: u32, b: u32, t: f32) -> u32 {
    [16, 8, 0].into_iter().fold(0, |out, shift| {
        let (a, b) = ((a >> shift & 0xFF) as f32, (b >> shift & 0xFF) as f32);
        out | ((a + (b - a) * t).round() as u32) << shift
    })
}

impl Theme {
    pub fn colors(&self, floating: bool) -> [u32; N] {
        let [
            mut bg,
            mut panel,
            mut surface,
            mut rule,
            mut line,
            text,
            body,
            muted,
            faint,
            accent,
            accent_text,
            on_accent,
            wash,
            mut nav,
            mut sel,
            on_sel,
        ] = self.base;
        let nano = self.id == "nano";
        let mut inset = surface;
        if floating {
            [bg, panel, inset, rule, line] = self.float;
            surface = panel;
            match self.id {
                "nano" => nav = 0x2F2B26,
                "hush" => nav = 0x3E4643,
                "mono" => nav = 0x303030,
                "ink" => sel = 0xCACACA,
                _ => {}
            }
        }
        let hover = if nano && !floating {
            0x24211D
        } else {
            mix(inset, text, 0.07)
        };
        let [bar, on_tag, part] = self.second.unwrap_or([accent, on_accent, accent_text]);
        let (tag, on_tag) = if self.id == "ink" {
            (0xFFFFFF, 0x121212)
        } else {
            (bar, on_tag)
        };
        let bad = match (nano, self.light) {
            (true, _) => 0xFF6A4D,
            (_, true) => 0xB3260B,
            _ => 0xFF7A5F,
        };
        let mut c = [0; N];
        for (name, color) in [
            (BG, bg),
            (PANEL_BG, panel),
            (SURFACE, surface),
            (INSET, inset),
            (HOVER, hover),
            (BORDER, if nano && !floating { hover } else { rule }),
            (
                ROW,
                if self.light || inset == panel || inset == bg {
                    hover
                } else {
                    inset
                },
            ),
            (NAV, nav),
            (RULE, rule),
            (LINE, line),
            (TEXT, text),
            (BODY, body),
            (MUTED, muted),
            (FAINT, faint),
            (ACCENT, accent),
            (ACCENT_TEXT, accent_text),
            (ON_ACCENT, on_accent),
            (WASH, wash),
            (SEL, sel),
            (ON_SEL, on_sel),
            (BAR, bar),
            (TRACK, if self.frame.is_some() { 0xD2D2CD } else { line }),
            (TAG, tag),
            (ON_TAG, on_tag),
            (PART, part),
            (BAD, bad),
            (BAD_DOT, if nano { accent } else { bad }),
            (OK, if self.light { 0x17552A } else { 0x6FBF73 }),
            (BUSY, if self.light { 0x7A5600 } else { 0xC9A24B }),
            (FIELD, if nano && !floating { 0x141210 } else { inset }),
            (
                FIELD_FOCUS,
                if nano && !floating {
                    0x5A544B
                } else {
                    mix(line, text, 0.3)
                },
            ),
            (
                TILE,
                if nano {
                    0xB5AD9F
                } else if self.light {
                    mix(muted, bg, 0.45)
                } else {
                    mix(muted, text, 0.3)
                },
            ),
            (
                HERO_KICKER,
                if self.light {
                    mix(accent_text, text, 0.25)
                } else {
                    accent_text
                },
            ),
            (HERO_NOTE, if self.light { body } else { muted }),
            (FADE, if self.light { 0x5A585C } else { bg }),
        ] {
            c[name as usize] = color;
        }
        c
    }

    /// The reader's colours, always dark
    fn night(&self, floating: bool) -> [u32; N] {
        if !self.light {
            return self.colors(floating);
        }
        let mut c = find("mono").colors(false);
        for name in [ACCENT, ACCENT_TEXT, BAR, TAG, PART] {
            c[name as usize] = self.night;
        }
        c[WASH as usize] = mix(c[BG as usize], self.night, 0.18);
        c
    }
}

static COLORS: [AtomicU32; N] = [const { AtomicU32::new(0) }; N];
static CURRENT: AtomicUsize = AtomicUsize::new(0);
static FLOATING: AtomicBool = AtomicBool::new(false);
static LIGHT: AtomicBool = AtomicBool::new(false);

/// The theme with this id, or Nano
pub fn find(id: &str) -> &'static Theme {
    THEMES.iter().find(|t| t.id == id).unwrap_or(&THEMES[0])
}

/// `reading` is while the reader is open
pub fn set(id: &str, floating: bool, reading: bool) {
    let theme = find(id);
    CURRENT.store(
        THEMES.iter().position(|t| t.id == theme.id).unwrap_or(0),
        Ordering::Relaxed,
    );
    FLOATING.store(floating, Ordering::Relaxed);
    LIGHT.store(theme.light && !reading, Ordering::Relaxed);
    let colors = if reading {
        theme.night(floating)
    } else {
        theme.colors(floating)
    };
    for (slot, color) in COLORS.iter().zip(colors) {
        slot.store(color, Ordering::Relaxed);
    }
}

fn current() -> &'static Theme {
    &THEMES[CURRENT.load(Ordering::Relaxed)]
}

pub fn light() -> bool {
    LIGHT.load(Ordering::Relaxed)
}

pub fn floating() -> bool {
    FLOATING.load(Ordering::Relaxed)
}

fn look_up(color: u32) -> u32 {
    if (1..N as u32).contains(&color) {
        COLORS[color as usize].load(Ordering::Relaxed)
    } else {
        color
    }
}

pub fn rgb(color: u32) -> Rgba {
    gpui::rgb(look_up(color))
}

/// `a` goes up to 0xFF
pub fn alpha(color: u32, a: u32) -> Rgba {
    gpui::rgba(look_up(color) << 8 | a)
}

/// The gap around floating panels
pub const MARGIN: f32 = 12.;
pub const ROUND: f32 = 16.;

/// The outline some themes give a floating panel
fn edge<T: Styled>(d: T) -> T {
    match (current().frame, current().id) {
        (Some(color), _) => d.border_2().border_color(gpui::rgb(color)),
        (_, "wire") => d.border_1().border_color(rgb(LINE)),
        _ => d,
    }
}

/// The sidebar, or the series panel on the `right`
pub fn side<T: Styled>(d: T, right: bool) -> T {
    let d = d.bg(rgb(PANEL_BG));
    if floating() {
        return edge(d.my(u(MARGIN)).rounded(u(ROUND)));
    }
    let d = d.h_full();
    if current().flat {
        return d;
    }
    let d = d.border_color(current().frame.map_or(rgb(RULE), gpui::rgb));
    match (right, current().frame.is_some()) {
        (true, true) => d.border_l_2(),
        (true, false) => d.border_l_1(),
        (false, true) => d.border_r_2(),
        (false, false) => d.border_r_1(),
    }
}

/// Covers the corners, as GPUI clips to a square
pub fn corners() -> Div {
    let thin = if current().frame.is_some() {
        px(2.)
    } else if current().id == "wire" {
        px(1.)
    } else {
        px(0.)
    };
    let around = u(ROUND);
    div()
        .absolute()
        .inset(-around)
        .border(around)
        .border_color(rgb(BG))
        .rounded(around * 2. - thin)
}

/// A card on the page
pub fn card<T: Styled>(d: T) -> T {
    let d = d.bg(rgb(SURFACE)).border_1().border_color(rgb(LINE));
    if current().flat || floating() {
        edge(d.border_color(gpui::rgba(0)))
    } else {
        edge(d)
    }
}

/// A box around a group of settings
pub fn group<T: Styled>(d: T) -> T {
    let d = d.bg(rgb(PANEL_BG)).border_1().border_color(rgb(BORDER));
    if current().flat || floating() {
        edge(d.border_color(gpui::rgba(0)))
    } else {
        edge(d)
    }
}

/// A quiet button
pub fn outline<T: Styled>(d: T) -> T {
    let d = d.border_1();
    if current().flat {
        d.border_color(gpui::rgba(0)).bg(rgb(INSET))
    } else {
        d.border_color(rgb(LINE))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contrast(a: u32, b: u32) -> f32 {
        let light = |c: u32| {
            let part = |shift: u32| {
                let v = (c >> shift & 0xFF) as f32 / 255.;
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * part(16) + 0.7152 * part(8) + 0.0722 * part(0)
        };
        let (a, b) = (light(a) + 0.05, light(b) + 0.05);
        a.max(b) / a.min(b)
    }

    #[test]
    fn text_is_readable_in_every_theme() {
        let mut bad = vec![];
        for t in &THEMES {
            for (design, c) in [
                ("normal", t.colors(false)),
                ("floating", t.colors(true)),
                ("reader", t.night(false)),
            ] {
                let on = [BG, PANEL_BG, SURFACE, INSET]
                    .map(|b| [TEXT, BODY, MUTED, FAINT, ACCENT_TEXT, PART, BAD].map(|f| (f, b)));
                let pairs = [
                    (ON_ACCENT, ACCENT),
                    (ON_SEL, SEL),
                    (ON_TAG, TAG),
                    (TEXT, NAV),
                    (BODY, WASH),
                    (ACCENT_TEXT, WASH),
                    (TEXT, HOVER),
                    (TEXT, ROW),
                ];
                for (f, b) in on.into_iter().flatten().chain(pairs) {
                    let k = contrast(c[f as usize], c[b as usize]);
                    if k < 4.2 {
                        bad.push(format!("{} {design}: {f} on {b} is {k:.2}", t.name));
                    }
                }
            }
        }
        assert!(bad.is_empty(), "{bad:#?}");
    }

    #[test]
    fn nano_keeps_its_colours() {
        let c = find("something newer").colors(false);
        let was = [
            (BG, 0x0D0C0B),
            (PANEL_BG, 0x11100E),
            (SURFACE, 0x1A1816),
            (INSET, 0x1A1816),
            (ROW, 0x1A1816),
            (NAV, 0x1A1816),
            (HOVER, 0x24211D),
            (BORDER, 0x24211D),
            (RULE, 0x1E1B18),
            (LINE, 0x3A352F),
            (TEXT, 0xEDE6D8),
            (ACCENT, 0xFF4A2B),
            (ON_ACCENT, 0x0D0C0B),
            (SEL, 0xEDE6D8),
            (ON_SEL, 0x0D0C0B),
            (TAG, 0xFF4A2B),
            (BAR, 0xFF4A2B),
            (PART, 0xFF6A4D),
            (BAD, 0xFF6A4D),
        ];
        assert!(was.iter().all(|(name, color)| c[*name as usize] == *color));
    }

    #[test]
    fn dark_themes_keep_their_page_in_both_designs() {
        for t in THEMES.iter().filter(|t| !t.light) {
            assert_eq!(t.base[0], t.float[0], "{}", t.name);
        }
    }

    #[test]
    fn ids_are_unique() {
        let ids: std::collections::HashSet<_> = THEMES.iter().map(|t| t.id).collect();
        assert_eq!(ids.len(), THEMES.len());
    }
}
