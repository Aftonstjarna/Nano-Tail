//! Small copies of bookmarked pages, so they show offline and after the page cache drops them.
//! The file name comes from the source, chapter and page, so nothing extra is stored in the library.

use crate::images::{Picture, picture_size};
use crate::store::PageBookmark;
use image::DynamicImage;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The card's height next to its width, as the Bookmarks view shows it.
const SHAPE: f32 = 1.25;
/// Twice a card's width, the size thumbnails save at.
const CARD_W: u32 = 168;

static DIR: OnceLock<PathBuf> = OnceLock::new();

pub fn set_dir(dir: PathBuf) {
    let _ = DIR.set(dir);
}

pub fn path(source: &str, chapter_url: &str, page: usize) -> Option<PathBuf> {
    let name = format!(
        "{:016x}.jpg",
        crate::fnv(&format!("{source}\n{chapter_url}\n{page}"))
    );
    DIR.get().map(|d| d.join(name))
}

/// Saves a card-shaped copy of the part of the page that starts `top` page-widths down.
/// Run it off the main thread.
pub fn save(path: &Path, page: Picture, top: f32) -> Result<(), String> {
    let (w, total) = picture_size(&page);
    let h = ((w as f32 * SHAPE) as u32).min(total);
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
    let small = crate::images::fill(CARD_W * 2, (CARD_W as f32 * SHAPE * 2.) as u32)(
        DynamicImage::ImageRgba8(image),
    );
    let small = small.first().ok_or("nothing to save")?;
    std::fs::create_dir_all(path.parent().ok_or("no folder")?).map_err(|e| e.to_string())?;
    small.to_rgb8().save(path).map_err(|e| e.to_string())
}

/// Moves the thumbnails along when chapter addresses change.
pub fn remap(source: &str, moved: &HashMap<String, String>, marks: &[PageBookmark]) {
    for m in marks {
        let Some(from) = moved
            .iter()
            .find(|(_, to)| **to == m.chapter_url)
            .map(|(from, _)| from)
        else {
            continue;
        };
        let (Some(from), Some(to)) = (
            path(source, from, m.page),
            path(source, &m.chapter_url, m.page),
        ) else {
            continue;
        };
        if from != to && from.is_file() && !to.is_file() {
            let _ = std::fs::rename(from, to);
        }
    }
}

/// Deletes the thumbnails no bookmark uses anymore. Run it off the main thread.
pub fn prune(keep: &[PathBuf]) {
    let Some(dir) = DIR.get() else { return };
    for file in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = file.path();
        if !keep.contains(&path) {
            remove(&path);
        }
    }
}

pub fn remove(path: &Path) {
    let _ = std::fs::remove_file(path);
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::RenderImage;
    use std::sync::Arc;

    fn picture(w: u32, h: u32) -> Picture {
        let frame = image::RgbaImage::from_pixel(w, h, image::Rgba([10, 20, 30, 255]));
        Arc::new(vec![Arc::new(RenderImage::new(vec![image::Frame::new(
            frame,
        )]))])
    }

    /// One folder for the whole test, since the directory is only set once per run.
    #[test]
    fn saves_card_shaped_then_moves_and_prunes() {
        let dir = std::env::temp_dir().join(format!("nano-thumbs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        set_dir(dir.clone());

        // Saved at the shape the Bookmarks cards show
        let file = path("1", "/c1", 3).unwrap();
        save(&file, picture(400, 800), 0.5).unwrap();
        let saved = image::open(&file).unwrap();
        assert_eq!((saved.width(), saved.height()), (CARD_W * 2, 420));

        // A renamed chapter takes its thumbnail with it
        let mut moved = HashMap::new();
        moved.insert("/c1".to_string(), "/c2".to_string());
        let mark = PageBookmark {
            chapter_url: "/c2".into(),
            chapter_name: "Ch. 1".into(),
            page: 3,
            at: 1,
            top: 0.,
        };
        remap("1", &moved, std::slice::from_ref(&mark));
        assert!(!file.is_file());
        assert!(path("1", "/c2", 3).unwrap().is_file());

        // Files no bookmark points at are deleted, the rest stay
        let orphan = dir.join("ffffffffffffffff.jpg");
        std::fs::write(&orphan, b"").unwrap();
        let keep = vec![path("1", "/c2", 3).unwrap()];
        prune(&keep);
        assert!(!orphan.is_file());
        assert!(keep[0].is_file());
    }
}
