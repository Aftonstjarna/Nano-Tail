//! One cache for every decoded image, with a byte budget. Over it, the least recently drawn go first.
//! Evicted images must go to `cx.drop_image` so the GPU copy is freed too.

use gpui::RenderImage;
use image::DynamicImage;
use image::imageops::FilterType;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

/// GPUI also keeps a GPU copy of what's on screen, so the peak is under twice this.
// Fixed for now. Could scale with RAM.
pub const BUDGET_BYTES: usize = 128 * 1024 * 1024;

/// Pages up to this tall are drawn in one piece.
const WHOLE_H: u32 = 4096;

/// Taller ones are cut into tiles of this height.
const TILE_H: u32 = 1024;

pub type Picture = Arc<Vec<Arc<RenderImage>>>;

pub fn picture_size(p: &Picture) -> (u32, u32) {
    let w = p.first().map_or(0, |t| t.size(0).width.0 as u32);
    (w, p.iter().map(|t| t.size(0).height.0 as u32).sum())
}

pub struct ImageCache {
    budget: usize,
    used: usize,
    tick: u64,
    entries: HashMap<String, Entry>,
}

struct Entry {
    picture: Picture,
    bytes: usize,
    last_used: u64,
}

impl ImageCache {
    pub fn new(budget: usize) -> Self {
        ImageCache {
            budget,
            used: 0,
            tick: 0,
            entries: HashMap::new(),
        }
    }

    pub fn get(&mut self, key: &str) -> Option<Picture> {
        self.tick += 1;
        let tick = self.tick;
        self.entries.get_mut(key).map(|e| {
            e.last_used = tick;
            e.picture.clone()
        })
    }

    pub fn contains(&self, key: &str) -> bool {
        self.entries.contains_key(key)
    }

    pub fn bytes_of(&self, key: &str) -> Option<usize> {
        self.entries.get(key).map(|e| e.bytes)
    }

    pub fn budget(&self) -> usize {
        self.budget
    }

    pub fn size_of(&self, key: &str) -> Option<(u32, u32)> {
        self.entries.get(key).map(|e| picture_size(&e.picture))
    }

    /// Returns the evicted tiles (never the new ones) for `cx.drop_image`.
    pub fn insert(&mut self, key: String, picture: Picture) -> Vec<Arc<RenderImage>> {
        let mut evicted: Vec<Arc<RenderImage>> = self
            .remove(&key)
            .into_iter()
            .flat_map(|p| p.to_vec())
            .collect();
        self.tick += 1;
        let bytes = picture
            .iter()
            .map(|t| t.as_bytes(0).map_or(0, <[u8]>::len))
            .sum();
        self.used += bytes;
        self.entries.insert(
            key.clone(),
            Entry {
                picture,
                bytes,
                last_used: self.tick,
            },
        );
        while self.used > self.budget && self.entries.len() > 1 {
            // Linear scan for the oldest. Fine at a few hundred entries.
            let oldest = self
                .entries
                .iter()
                .filter(|(k, _)| **k != key)
                .min_by_key(|(_, e)| e.last_used)
                .map(|(k, _)| k.clone())
                .expect("more than one entry");
            evicted.extend(self.remove(&oldest).into_iter().flat_map(|p| p.to_vec()));
        }
        evicted
    }

    pub fn remove(&mut self, key: &str) -> Option<Picture> {
        self.entries.remove(key).map(|e| {
            self.used -= e.bytes;
            e.picture
        })
    }

    pub fn clear(&mut self) -> Vec<Arc<RenderImage>> {
        self.used = 0;
        self.entries
            .drain()
            .flat_map(|(_, e)| e.picture.to_vec())
            .collect()
    }

    pub fn used_bytes(&self) -> usize {
        self.used
    }
}

/// A full-size page can take 15+ MB while it decodes.
static DECODE_SLOTS: async_lock::Semaphore = async_lock::Semaphore::new(2);

/// A tall page can take 100 MB while it decodes.
static TALL_SLOT: async_lock::Semaphore = async_lock::Semaphore::new(1);

/// Waits while another tall page decodes. Hold it until done.
pub async fn tall_slot(size: Option<(u32, u32)>) -> Option<async_lock::SemaphoreGuard<'static>> {
    if size?.1 <= WHOLE_H {
        return None;
    }
    Some(TALL_SLOT.acquire().await)
}

/// Reads and deletes a file the host downloaded, then decodes it. Run it off the main thread.
pub async fn decode_file(
    path: PathBuf,
    decode: impl FnOnce(DynamicImage) -> Vec<DynamicImage>,
) -> Result<Picture, String> {
    let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()));
    let _ = std::fs::remove_file(&path);
    decode_bytes(bytes?, decode).await
}

pub async fn decode_bytes(
    bytes: Vec<u8>,
    decode: impl FnOnce(DynamicImage) -> Vec<DynamicImage>,
) -> Result<Picture, String> {
    let _slot = DECODE_SLOTS.acquire().await;
    let image = open(&bytes)?;
    drop(bytes);
    Ok(Arc::new(decode(image).into_iter().map(to_render).collect()))
}

/// Width and height from the header. AVIF has none here.
pub fn size(bytes: &[u8]) -> Option<(u32, u32)> {
    image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()
}

/// Rejects images that expand past a small decode budget.
pub fn valid(bytes: &[u8]) -> Result<(), String> {
    // AVIF decoding has no dimension or allocation limit, so it isn't allowed for icons.
    if image::guess_format(bytes).is_ok_and(|f| f == image::ImageFormat::Avif) {
        return Err("AVIF icons are not supported".into());
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(32 * 1024 * 1024);
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| format!("not an image ({e})"))?;
    reader.limits(limits);
    reader.decode().map(|_| ()).map_err(|e| match e {
        image::ImageError::Limits(_) => "image exceeds the decode budget".into(),
        e => format!("not an image ({e})"),
    })
}

/// The image crate has no AVIF decoder, so those go through rav1d.
pub fn open(bytes: &[u8]) -> Result<DynamicImage, String> {
    if image::guess_format(bytes).is_ok_and(|f| f == image::ImageFormat::Avif) {
        return avif(bytes);
    }
    image::load_from_memory(bytes).map_err(|e| format!("not an image ({e})"))
}

fn is_jxl(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xff, 0x0a]) || bytes.starts_with(b"\x00\x00\x00\x0CJXL \x0D\x0A\x87\x0A")
}

fn extension_of(bytes: &[u8]) -> Option<&'static str> {
    if is_jxl(bytes) {
        return Some("jxl");
    }
    match image::guess_format(bytes).ok()? {
        image::ImageFormat::Png => Some("png"),
        image::ImageFormat::Jpeg => Some("jpg"),
        image::ImageFormat::Gif => Some("gif"),
        image::ImageFormat::WebP => Some("webp"),
        image::ImageFormat::Avif => Some("avif"),
        _ => None,
    }
}

/// Decodes the image with the same decoder the reader uses, returning its real file extension.
pub fn validate_image(bytes: &[u8]) -> Result<&'static str, String> {
    let image = open(bytes)?;
    if image.width() == 0 || image.height() == 0 {
        return Err("not an image (empty size)".into());
    }
    extension_of(bytes).ok_or_else(|| "not a supported image".into())
}

fn avif(bytes: &[u8]) -> Result<DynamicImage, String> {
    use avif_decode::{Decoder, Image};
    let img = Decoder::from_avif(bytes)
        .and_then(|d| d.to_image())
        .map_err(|e| format!("not an image ({e})"))?;
    let (w, h, rgba): (usize, usize, Vec<u8>) = match img {
        Image::Rgb8(i) => (
            i.width(),
            i.height(),
            i.pixels().flat_map(|p| [p.r, p.g, p.b, 255]).collect(),
        ),
        Image::Rgba8(i) => (
            i.width(),
            i.height(),
            i.pixels().flat_map(|p| [p.r, p.g, p.b, p.a]).collect(),
        ),
        Image::Gray8(i) => (
            i.width(),
            i.height(),
            i.pixels()
                .flat_map(|p| [p.value(); 3].into_iter().chain([255]))
                .collect(),
        ),
        Image::Rgb16(i) => (
            i.width(),
            i.height(),
            i.pixels()
                .flat_map(|p| [(p.r >> 8) as u8, (p.g >> 8) as u8, (p.b >> 8) as u8, 255])
                .collect(),
        ),
        Image::Rgba16(i) => (
            i.width(),
            i.height(),
            i.pixels()
                .flat_map(|p| {
                    [
                        (p.r >> 8) as u8,
                        (p.g >> 8) as u8,
                        (p.b >> 8) as u8,
                        (p.a >> 8) as u8,
                    ]
                })
                .collect(),
        ),
        Image::Gray16(i) => (
            i.width(),
            i.height(),
            i.pixels()
                .flat_map(|p| [(p.value() >> 8) as u8; 3].into_iter().chain([255]))
                .collect(),
        ),
    };
    image::RgbaImage::from_raw(w as u32, h as u32, rgba)
        .map(DynamicImage::ImageRgba8)
        .ok_or_else(|| "not an image (AVIF size mismatch)".into())
}

// `thumbnail` instead of `resize`, which keeps a full-height f32 copy (30-40 MB for one page).

pub fn fill(w: u32, h: u32) -> impl FnOnce(DynamicImage) -> Vec<DynamicImage> {
    move |img| {
        let scale = (w as f64 / img.width() as f64).max(h as f64 / img.height() as f64);
        let (sw, sh) = (
            (img.width() as f64 * scale).ceil() as u32,
            (img.height() as f64 * scale).ceil() as u32,
        );
        let scaled = if scale < 1.0 {
            img.thumbnail_exact(sw.max(w), sh.max(h))
        } else {
            img.resize_exact(sw, sh, FilterType::Triangle)
        };
        vec![scaled.crop_imm((scaled.width() - w) / 2, (scaled.height() - h) / 2, w, h)]
    }
}

pub fn fit(w: u32, h: u32) -> impl FnOnce(DynamicImage) -> Vec<DynamicImage> {
    move |img| {
        vec![if img.width() > w || img.height() > h {
            img.thumbnail(w, h)
        } else {
            img
        }]
    }
}

/// Trims plain white or black margins around a page. Leaves the page alone when the margins
/// aren't a near-solid light or dark color, or when trimming would remove most of it.
pub fn crop_borders(img: DynamicImage) -> DynamicImage {
    let (w, h) = (img.width(), img.height());
    if w < 16 || h < 16 {
        return img;
    }
    let luma = img.to_luma8();
    let corners = [
        luma.get_pixel(0, 0)[0],
        luma.get_pixel(w - 1, 0)[0],
        luma.get_pixel(0, h - 1)[0],
        luma.get_pixel(w - 1, h - 1)[0],
    ];
    let bg = if corners.iter().all(|&c| c >= 225) {
        255i16
    } else if corners.iter().all(|&c| c <= 30) {
        0
    } else {
        return img;
    };
    let near = |v: u8| (v as i16 - bg).abs() <= 40;
    // A row or column counts as margin when nearly all of it is the margin color (specks allowed)
    let row_blank =
        |y: u32| (0..w).filter(|&x| !near(luma.get_pixel(x, y)[0])).count() as u32 <= w / 200;
    let col_blank = |x: u32, top: u32, bottom: u32| {
        (top..bottom)
            .filter(|&y| !near(luma.get_pixel(x, y)[0]))
            .count() as u32
            <= (bottom - top) / 200
    };
    let top = (0..h).find(|&y| !row_blank(y)).unwrap_or(0);
    let bottom = (top..h).rev().find(|&y| !row_blank(y)).map_or(h, |y| y + 1);
    if bottom <= top {
        return img;
    }
    let left = (0..w).find(|&x| !col_blank(x, top, bottom)).unwrap_or(0);
    let right = (left..w)
        .rev()
        .find(|&x| !col_blank(x, top, bottom))
        .map_or(w, |x| x + 1);
    let (cw, ch) = (right.saturating_sub(left), bottom - top);
    if cw * 2 < w || ch * 2 < h || (cw == w && ch == h) {
        return img;
    }
    drop(luma);
    img.crop_imm(left, top, cw, ch)
}

pub fn fit_width(w: u32) -> impl FnOnce(DynamicImage) -> Vec<DynamicImage> {
    move |img| {
        let img = if img.width() > w {
            img.thumbnail(w, u32::MAX)
        } else {
            img
        };
        if img.height() <= WHOLE_H {
            return vec![img];
        }
        (0..img.height())
            .step_by(TILE_H as usize)
            .map(|y| img.crop_imm(0, y, img.width(), TILE_H.min(img.height() - y)))
            .collect()
    }
}

/// A small blurred copy for the series header backdrop.
pub fn blurred(picture: &RenderImage) -> Option<Arc<RenderImage>> {
    let size = picture.size(0);
    let (w, h) = (u32::from(size.width), u32::from(size.height));
    let pixels = image::RgbaImage::from_raw(w, h, picture.as_bytes(0)?.to_vec())?;
    let small = image::imageops::thumbnail(&pixels, 240, (240 * h / w.max(1)).max(1));
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(
        image::imageops::blur(&small, 1.2),
    )])))
}

/// Applies per-pixel reader color adjustments (invert, positive brightness, and non-Default RGBA blend modes).
pub fn apply_page_filter(img: DynamicImage, f: crate::store::ReaderFilter) -> DynamicImage {
    if !f.needs_pixel_pass() {
        return img;
    }
    let mut rgba = img.into_rgba8();
    let bright_gain = (f.custom_brightness && f.brightness > 0)
        .then(|| 1.0 + f.brightness.clamp(0, 100) as f32 / 100.0);
    let blend = (f.enabled && f.a > 0 && f.blend_mode != crate::store::ColorBlendMode::Default)
        .then_some((
            f.blend_mode,
            f.r as f32 / 255.,
            f.g as f32 / 255.,
            f.b as f32 / 255.,
            f.a as f32 / 255.,
        ));
    for px in rgba.pixels_mut() {
        for c in 0..3 {
            let mut v = px.0[c];
            if f.inverted {
                v = 255 - v;
            }
            if let Some(gain) = bright_gain {
                v = (v as f32 * gain).round().clamp(0., 255.) as u8;
            }
            if let Some((mode, sr, sg, sb, sa)) = blend {
                let s = [sr, sg, sb][c];
                let d = v as f32 / 255.;
                let blended = match mode {
                    crate::store::ColorBlendMode::Default => d,
                    crate::store::ColorBlendMode::Multiply => d * s,
                    crate::store::ColorBlendMode::Screen => 1. - (1. - d) * (1. - s),
                    crate::store::ColorBlendMode::Overlay => {
                        if d < 0.5 {
                            2. * d * s
                        } else {
                            1. - 2. * (1. - d) * (1. - s)
                        }
                    }
                    crate::store::ColorBlendMode::Lighten => d.max(s),
                    crate::store::ColorBlendMode::Darken => d.min(s),
                };
                v = ((d * (1. - sa) + blended * sa) * 255.)
                    .round()
                    .clamp(0., 255.) as u8;
            }
            px.0[c] = v;
        }
    }
    DynamicImage::ImageRgba8(rgba)
}

/// Samples perimeter and vertical edge strips (matching Animetail `ImageUtil.chooseBackground`)
/// and returns an RGB `0xRRGGBB` background color for the reader canvas.
pub fn choose_background_color(img: &DynamicImage) -> u32 {
    const WHITE: u32 = 0xFFFFFF;
    let w = img.width();
    let h = img.height();
    if w < 50 || h < 50 {
        return WHITE;
    }
    let rgba = img.to_rgba8();
    let px = |x: u32, y: u32| -> [u8; 4] { rgba.get_pixel(x.min(w - 1), y.min(h - 1)).0 };
    let is_dark = |p: [u8; 4]| p[0] < 40 && p[1] < 40 && p[2] < 40 && p[3] > 200;
    let is_white = |p: [u8; 4]| p[0] as u16 + p[1] as u16 + p[2] as u16 > 740;
    let is_close_to = |a: [u8; 4], b: [u8; 4]| {
        (a[0] as i16 - b[0] as i16).abs() < 30
            && (a[1] as i16 - b[1] as i16).abs() < 30
            && (a[2] as i16 - b[2] as i16).abs() < 30
    };
    let to_rgb = |p: [u8; 4]| ((p[0] as u32) << 16) | ((p[1] as u32) << 8) | (p[2] as u32);

    let top = 5;
    let bot = h - 5;
    let left = ((w as f64) * 0.0275) as u32;
    let right = (w - left).min(w - 1);
    let mid_x = w / 2;
    let mid_y = h / 2;
    let offset_x = ((w as f64) * 0.01) as u32;
    let left_offset_x = left.saturating_sub(offset_x);
    let right_offset_x = (right + offset_x).min(w - 1);

    let top_left = px(left, top);
    let top_right = px(right, top);
    let mid_left = px(left, mid_y);
    let mid_right = px(right, mid_y);
    let top_center = px(mid_x, top);
    let bot_left = px(left, bot);
    let bot_center = px(mid_x, bot);
    let bot_right = px(right, bot);

    let top_left_dark = is_dark(top_left);
    let top_right_dark = is_dark(top_right);
    let mid_left_dark = is_dark(mid_left);
    let mid_right_dark = is_dark(mid_right);
    let top_mid_dark = is_dark(top_center);
    let bot_left_dark = is_dark(bot_left);
    let bot_right_dark = is_dark(bot_right);

    let mut dark_bg = (top_left_dark
        && (bot_left_dark || bot_right_dark || top_right_dark || mid_left_dark || top_mid_dark))
        || (top_right_dark && (bot_right_dark || bot_left_dark || mid_right_dark || top_mid_dark));

    let top_and_bot = [
        top_left, top_center, top_right, bot_right, bot_center, bot_left,
    ];
    if top_and_bot.iter().enumerate().all(|(idx, &color)| {
        let other = top_and_bot[(idx + 1) % top_and_bot.len()];
        !is_white(color) && is_close_to(color, other)
    }) {
        return to_rgb(top_left);
    }

    let corners = [top_left, top_right, bot_left, bot_right];
    if corners.iter().filter(|&&c| is_white(c)).count() > 2 {
        dark_bg = false;
    }

    let mut black_color = if top_left_dark {
        to_rgb(top_left)
    } else if top_right_dark {
        to_rgb(top_right)
    } else if bot_left_dark {
        to_rgb(bot_left)
    } else if bot_right_dark {
        to_rgb(bot_right)
    } else {
        WHITE
    };

    let mut overall_white_pixels = 0usize;
    let mut overall_black_pixels = 0usize;
    let mut top_black_streak = 0usize;
    let mut top_white_streak = 0usize;
    let mut bot_black_streak = 0usize;
    let mut bot_white_streak = 0usize;
    let step = (h / 25).max(1) as usize;

    for x in [left, right, left_offset_x, right_offset_x] {
        let mut white_pixels_streak = 0usize;
        let mut white_pixels = 0usize;
        let mut black_pixels_streak = 0usize;
        let mut black_pixels = 0usize;
        let mut black_streak = false;
        let mut white_streak = false;
        let not_offset = x == left || x == right;
        let off_x = if x < mid_x {
            x.saturating_sub(offset_x)
        } else {
            (x + offset_x).min(w - 1)
        };

        for (index, y) in (0..h).step_by(step).enumerate() {
            let pixel = px(x, y);
            let pixel_off = px(off_x, y);
            if is_white(pixel) {
                white_pixels_streak += 1;
                white_pixels += 1;
                if not_offset {
                    overall_white_pixels += 1;
                }
                if white_pixels_streak > 14 {
                    white_streak = true;
                }
                if white_pixels_streak > 6 && white_pixels_streak + 1 >= index {
                    top_white_streak = white_pixels_streak;
                }
            } else {
                white_pixels_streak = 0;
                if is_dark(pixel) && is_dark(pixel_off) {
                    black_pixels += 1;
                    if not_offset {
                        overall_black_pixels += 1;
                    }
                    black_pixels_streak += 1;
                    if black_pixels_streak >= 14 {
                        black_streak = true;
                    }
                    continue;
                }
            }
            if black_pixels_streak > 6 && black_pixels_streak + 1 >= index {
                top_black_streak = black_pixels_streak;
            }
            black_pixels_streak = 0;
        }
        if black_pixels_streak > 6 {
            bot_black_streak = black_pixels_streak;
        } else if white_pixels_streak > 6 {
            bot_white_streak = white_pixels_streak;
        }

        if black_pixels > 22 {
            if x == right || x == right_offset_x {
                black_color = if top_right_dark {
                    to_rgb(top_right)
                } else if bot_right_dark {
                    to_rgb(bot_right)
                } else {
                    black_color
                };
            }
            dark_bg = true;
            overall_white_pixels = 0;
            break;
        } else if black_streak {
            dark_bg = true;
            if x == right || x == right_offset_x {
                black_color = if top_right_dark {
                    to_rgb(top_right)
                } else if bot_right_dark {
                    to_rgb(bot_right)
                } else {
                    black_color
                };
            }
            if black_pixels > 18 {
                overall_white_pixels = 0;
                break;
            }
        } else if white_streak || white_pixels > 22 {
            dark_bg = false;
        }
    }

    let top_is_black_streak = top_black_streak > top_white_streak;
    let bottom_is_black_streak = bot_black_streak > bot_white_streak;
    if overall_white_pixels > 9 && overall_white_pixels > overall_black_pixels {
        dark_bg = false;
    }
    if top_is_black_streak && bottom_is_black_streak {
        dark_bg = true;
    }

    if dark_bg { black_color } else { WHITE }
}

/// True when an `0xRRGGBB` color is light enough that dark text should be paired with it.
pub fn is_light_rgb(color: u32) -> bool {
    let r = (color >> 16) & 0xFF;
    let g = (color >> 8) & 0xFF;
    let b = color & 0xFF;
    (r * 299 + g * 587 + b * 114) / 1000 >= 128
}

/// GPUI uploads BGRA frames as-is.
fn to_render(img: DynamicImage) -> Arc<RenderImage> {
    let mut rgba = img.into_rgba8();
    for px in rgba.pixels_mut() {
        px.0.swap(0, 2);
    }
    Arc::new(RenderImage::new(vec![image::Frame::new(rgba)]))
}

/// A PNG header claiming 30000 by 30000 pixels, for decode-limit tests.
#[cfg(test)]
pub const HUGE_PNG: [u8; 33] = [
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x75, 0x30, 0x00, 0x00, 0x75, 0x30, 0x08, 0x06, 0x00, 0x00, 0x00, 0x66, 0x27, 0xf8,
    0xba,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn avif_covers_decode() {
        let img = open(include_bytes!("../testdata/red.avif"))
            .unwrap()
            .to_rgba8();
        assert_eq!(img.dimensions(), (16, 24));
        let p = img.get_pixel(8, 12);
        assert!(p[0] > 200 && p[1] < 60 && p[2] < 60 && p[3] == 255, "{p:?}");
    }

    fn red(w: u32, h: u32) -> DynamicImage {
        DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            w,
            h,
            image::Rgba([255, 0, 0, 255]),
        ))
    }

    #[test]
    fn crop_borders_trims_plain_margins_only() {
        // Black art in the middle of a white page with a stray speck in the margin
        let mut page = image::RgbaImage::from_pixel(200, 300, image::Rgba([255, 255, 255, 255]));
        for y in 40..260 {
            for x in 20..170 {
                page.put_pixel(x, y, image::Rgba([10, 10, 10, 255]));
            }
        }
        page.put_pixel(5, 5, image::Rgba([0, 0, 0, 255]));
        let cropped = crop_borders(DynamicImage::ImageRgba8(page));
        assert_eq!((cropped.width(), cropped.height()), (150, 220));

        // No plain margin: unchanged
        let art = crop_borders(red(120, 160));
        assert_eq!((art.width(), art.height()), (120, 160));

        // Mostly blank page: trimming would remove too much, so it's left alone
        let mut sparse = image::RgbaImage::from_pixel(200, 300, image::Rgba([0, 0, 0, 255]));
        for y in 140..160 {
            for x in 90..110 {
                sparse.put_pixel(x, y, image::Rgba([255, 255, 255, 255]));
            }
        }
        let sparse = crop_borders(DynamicImage::ImageRgba8(sparse));
        assert_eq!((sparse.width(), sparse.height()), (200, 300));
    }

    fn encoded(img: DynamicImage, format: image::ImageFormat) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, format).unwrap();
        out.into_inner()
    }

    #[test]
    fn validate_image_decodes_and_names_real_format() {
        assert_eq!(
            validate_image(include_bytes!("../testdata/red.avif")).unwrap(),
            "avif"
        );
        for (format, ext) in [
            (image::ImageFormat::Png, "png"),
            (image::ImageFormat::Jpeg, "jpg"),
            (image::ImageFormat::Gif, "gif"),
            (image::ImageFormat::WebP, "webp"),
        ] {
            let bytes = encoded(red(4, 4), format);
            assert_eq!(validate_image(&bytes).unwrap(), ext, "{format:?}");
        }
        assert!(validate_image(b"not an image").is_err());
        assert!(validate_image(b"").is_err());
        assert_eq!(extension_of(&[0xff, 0x0a]), Some("jxl"));
        assert_eq!(
            extension_of(b"\x00\x00\x00\x0CJXL \x0D\x0A\x87\x0A"),
            Some("jxl")
        );
    }

    fn solid(w: u32, h: u32) -> Picture {
        Arc::new(vec![to_render(red(w, h))])
    }

    #[test]
    fn sizes_come_from_the_header() {
        let mut png = std::io::Cursor::new(vec![]);
        DynamicImage::new_rgb8(9, 135)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let png = png.into_inner();
        assert_eq!(size(&png), Some((9, 135)));
        assert_eq!(size(b"<html>not found</html>"), None);
    }

    #[test]
    fn evicts_least_recently_used_within_budget() {
        let one = 10 * 10 * 4;
        let mut c = ImageCache::new(3 * one);
        assert!(c.insert("a".into(), solid(10, 10)).is_empty());
        assert!(c.insert("b".into(), solid(10, 10)).is_empty());
        assert!(c.insert("c".into(), solid(10, 10)).is_empty());
        c.get("a"); // a is now newer than b
        let evicted = c.insert("d".into(), solid(10, 10));
        assert_eq!(evicted.len(), 1);
        assert!(!c.contains("b") && c.contains("a") && c.contains("c") && c.contains("d"));
        assert_eq!(c.used_bytes(), 3 * one);
    }

    #[test]
    fn an_oversized_picture_is_kept_alone() {
        let mut c = ImageCache::new(100);
        c.insert("small".into(), solid(2, 2));
        let evicted = c.insert("big".into(), solid(50, 50));
        assert_eq!(evicted.len(), 1);
        assert!(c.contains("big"));
    }

    #[test]
    fn reinserting_a_key_replaces_it() {
        let mut c = ImageCache::new(1 << 20);
        c.insert("a".into(), solid(10, 10));
        let old = c.insert("a".into(), solid(20, 20));
        assert_eq!(old.len(), 1);
        assert_eq!(c.used_bytes(), 20 * 20 * 4);
    }

    #[test]
    fn decode_helpers_size_and_convert() {
        let t: Picture = Arc::new(
            fill(336, 504)(red(1000, 1500))
                .into_iter()
                .map(to_render)
                .collect(),
        );
        assert_eq!(picture_size(&t), (336, 504));
        assert_eq!(&t[0].as_bytes(0).unwrap()[..4], &[0, 0, 255, 255]); // red in BGRA
        assert_eq!(fit(800, 800)(red(1000, 1500))[0].height(), 800);
        assert_eq!(fit(4000, 4000)(red(1000, 1500))[0].width(), 1000); // never upscaled
    }

    #[test]
    fn long_strips_are_tiled_for_the_gpu() {
        let tiles = fit_width(720)(red(800, 10_000));
        assert!(
            tiles
                .iter()
                .all(|t| t.width() == 720 && t.height() <= TILE_H)
        );
        assert_eq!(tiles.iter().map(|t| t.height()).sum::<u32>(), 9000); // 10000 * 720/800
        assert_eq!(fit_width(720)(red(500, 700)).len(), 1);
        assert_eq!(
            fit_width(720)(red(720, WHOLE_H)).len(),
            1,
            "an ordinary page has no joins"
        );
    }

    #[test]
    fn tall_pages_decode_one_at_a_time() {
        use futures::FutureExt;
        let tall = Some((800, 13_500));
        let first = tall_slot(tall).now_or_never().flatten();
        assert!(first.is_some());
        assert!(tall_slot(tall).now_or_never().is_none(), "the second waits");
        assert!(
            matches!(tall_slot(Some((800, 1475))).now_or_never(), Some(None)),
            "an ordinary page doesn't"
        );
        assert!(matches!(tall_slot(None).now_or_never(), Some(None)));
        drop(first);
        assert!(tall_slot(tall).now_or_never().flatten().is_some());
    }

    #[test]
    fn valid_rejects_images_that_expand_past_the_budget() {
        assert!(valid(b"not an image").is_err());
        assert!(
            valid(include_bytes!("../testdata/red.avif")).is_err(),
            "AVIF has no decode limit"
        );
        let mut small = HUGE_PNG;
        small[16..24].copy_from_slice(&[0, 0, 0, 8, 0, 0, 0, 8]);
        assert!(
            valid(&small).is_err(),
            "a header with no data isn't an image"
        );
        assert!(
            valid(&HUGE_PNG).unwrap_err().contains("decode budget"),
            "a huge image stops before it allocates"
        );
    }

    #[test]
    fn page_filter_applies_invert_brightness_and_blend_modes() {
        use crate::store::{ColorBlendMode, ReaderFilter};

        let sample = || {
            DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                2,
                2,
                image::Rgba([100, 150, 200, 255]),
            ))
        };

        // No-op when only overlay-only modes are enabled
        let overlay_only = ReaderFilter {
            custom_brightness: true,
            brightness: -40,
            enabled: true,
            r: 255,
            g: 0,
            b: 0,
            a: 80,
            blend_mode: ColorBlendMode::Default,
            grayscale: false,
            inverted: false,
        };
        assert!(!overlay_only.needs_pixel_pass());
        assert_eq!(
            apply_page_filter(sample(), overlay_only)
                .to_rgba8()
                .get_pixel(0, 0)
                .0,
            [100, 150, 200, 255]
        );

        // Invert + positive brightness
        let inv = apply_page_filter(
            sample(),
            ReaderFilter {
                inverted: true,
                ..Default::default()
            },
        )
        .to_rgba8();
        assert_eq!(inv.get_pixel(0, 0).0, [155, 105, 55, 255]);
        let bright = apply_page_filter(
            sample(),
            ReaderFilter {
                custom_brightness: true,
                brightness: 50,
                ..Default::default()
            },
        )
        .to_rgba8();
        assert_eq!(bright.get_pixel(0, 0).0, [150, 225, 255, 255]);

        // All 5 non-default pixel blend modes mix by alpha
        for mode in [
            ColorBlendMode::Multiply,
            ColorBlendMode::Screen,
            ColorBlendMode::Overlay,
            ColorBlendMode::Lighten,
            ColorBlendMode::Darken,
        ] {
            let f = ReaderFilter {
                enabled: true,
                r: 255,
                g: 128,
                b: 0,
                a: 255,
                blend_mode: mode,
                ..Default::default()
            };
            let px = apply_page_filter(sample(), f).to_rgba8().get_pixel(0, 0).0;
            assert_ne!(
                px,
                [100, 150, 200, 255],
                "expected blend mode {mode:?} to modify pixels"
            );
        }
    }

    #[test]
    fn choose_background_color_handles_white_dark_and_colored_edges() {
        let solid = |r, g, b, w, h| {
            DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                w,
                h,
                image::Rgba([r, g, b, 255]),
            ))
        };

        assert_eq!(
            choose_background_color(&solid(255, 255, 255, 200, 300)),
            0xFFFFFF
        );
        assert_eq!(
            choose_background_color(&solid(16, 18, 20, 200, 300)),
            0x101214
        );
        assert_eq!(
            choose_background_color(&solid(210, 196, 168, 200, 300)),
            0xD2C4A8
        );
        // Tiny images return white
        assert_eq!(
            choose_background_color(&solid(10, 10, 10, 32, 32)),
            0xFFFFFF
        );

        assert!(is_light_rgb(0xFFFFFF));
        assert!(is_light_rgb(0xD2C4A8));
        assert!(!is_light_rgb(0x101214));
        assert!(!is_light_rgb(0x202125));
    }
}
