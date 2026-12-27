//! Small copies of bookmarked pages, so they show offline and after the page cache drops them.
//! The file name comes from the source, chapter and page, so nothing extra is stored in the library.

use crate::covers::{CARD_H, CARD_W};
use crate::images::{Picture, picture_size};
use image::DynamicImage;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

static DIR: OnceLock<PathBuf> = OnceLock::new();

pub fn set_dir(dir: PathBuf) {
    let _ = DIR.set(dir);
}

pub fn path(source: &str, chapter_url: &str, page: usize) -> Option<PathBuf> {
    let name = format!("{:016x}.jpg", crate::fnv(&format!("{source}\n{chapter_url}\n{page}")));
    DIR.get().map(|d| d.join(name))
}

/// Saves a card-sized copy of the part of the page that starts `top` page-widths down.
/// Run it off the main thread.
pub fn save(path: &Path, page: Picture, top: f32) -> Result<(), String> {
    let (w, total) = picture_size(&page);
    let h = ((w as f32 * CARD_H / CARD_W) as u32).min(total);
    // Near the end of the page, take its last card-sized part
    let mut skip = ((top * w as f32).max(0.) as u32).min(total - h);
    let mut need = h;
    let row = w as usize * 4;
    let mut pixels = Vec::with_capacity(row * h as usize);
    // A tall page is cut into tiles, so the part we want can cross from one to the next
    for tile in page.iter() {
        let tall = tile.size(0).height.0 as u32;
        if skip >= tall {
            skip -= tall;
            continue;
        }
        let take = (tall - skip).min(need);
        let bytes = tile.as_bytes(0).ok_or("no pixels")?;
        pixels.extend_from_slice(&bytes[skip as usize * row..(skip + take) as usize * row]);
        need -= take;
        skip = 0;
        if need == 0 {
            break;
        }
    }
    // Decoded pages are BGRA
    for px in pixels.chunks_exact_mut(4) {
        px.swap(0, 2);
    }
    let image = image::RgbaImage::from_raw(w, h, pixels).ok_or("size mismatch")?;
    let small = crate::images::fill((CARD_W * 2.) as u32, (CARD_H * 2.) as u32)(DynamicImage::ImageRgba8(image));
    let small = small.first().ok_or("nothing to save")?;
    std::fs::create_dir_all(path.parent().ok_or("no folder")?).map_err(|e| e.to_string())?;
    small.to_rgb8().save(path).map_err(|e| e.to_string())
}

pub fn remove(path: &Path) {
    let _ = std::fs::remove_file(path);
}
