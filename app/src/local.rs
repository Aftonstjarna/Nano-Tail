//! A built-in source for manga kept as folders on disk:
//! `<data>/local/<Series>/<Chapter>/001.jpg`. CBZ chapters and a folder of pages directly
//! inside the series also work. The folder sits beside `downloads`, not inside it.

use crate::registry::SourceInfo;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::RwLock;

pub const ID: &str = "local";
static DIR: RwLock<Option<PathBuf>> = RwLock::new(None);

pub fn set_dir(dir: PathBuf) {
    let _ = std::fs::create_dir_all(&dir);
    *DIR.write().unwrap() = Some(dir);
}

fn root() -> Option<PathBuf> {
    DIR.read().unwrap().clone()
}

pub fn info() -> SourceInfo {
    SourceInfo { id: ID.into(), name: "Local".into(), lang: String::new(), pkg: ID.into(), supports_latest: true, base_url: "local://".into() }
}

/// Answers a source call without the extension host. Anything else is a bug in the caller.
pub fn handle(op: &str, params: Value) -> Result<Value, String> {
    match op {
        "popular" => Ok(listing(false, None)),
        "latest" => Ok(listing(true, None)),
        "search" => Ok(listing(false, params["query"].as_str().filter(|q| !q.is_empty()))),
        "update" => update(&params),
        "pages" => pages(params["chapter"]["url"].as_str().unwrap_or_default()),
        "download" => {
            if let Some(url) = params["url"].as_str() {
                return Ok(json!(url));
            }
            match params["page"]["local"].as_str() {
                Some(path) => Ok(json!(path)),
                None => Err("That page isn't on disk".into()),
            }
        }
        "filters" => Ok(json!([])),
        _ => Err(format!("The local folder doesn't support \"{op}\"")),
    }
}

fn listing(latest: bool, query: Option<&str>) -> Value {
    let mut series: Vec<(String, PathBuf, i64)> = match root() {
        Some(root) => std::fs::read_dir(root)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().is_dir() && !hidden(&e.file_name().to_string_lossy()))
            .map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                let at = modified(&e.path());
                (name, e.path(), at)
            })
            .collect(),
        None => vec![],
    };
    if let Some(query) = query {
        let query = query.to_lowercase();
        series.retain(|(name, _, _)| name.to_lowercase().contains(&query));
    }
    if latest {
        series.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| natural_cmp(&a.0, &b.0)));
    } else {
        series.sort_by(|a, b| natural_cmp(&a.0, &b.0));
    }
    let mangas: Vec<Value> = series.iter().map(|(name, dir, _)| manga_json(name, dir)).collect();
    json!({ "mangas": mangas, "hasNextPage": false })
}

fn update(params: &Value) -> Result<Value, String> {
    let mut manga = params["manga"].clone();
    let name = manga["url"].as_str().unwrap_or_default().to_string();
    let dir = series_dir(&name).ok_or_else(|| "That folder is no longer in the local library".to_string())?;
    manga["title"] = json!(name);
    manga["thumbnailUrl"] = json!(cover(&dir).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default());
    Ok(json!({ "manga": manga, "chapters": chapters(&name, &dir) }))
}

fn manga_json(name: &str, dir: &Path) -> Value {
    json!({
        "url": name,
        "title": name,
        "thumbnailUrl": cover(dir).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
        "author": "",
        "artist": "",
        "description": "",
        "genre": [],
        "status": 0,
        "initialized": true,
    })
}

/// Subfolders with pages, then archive chapters, then pages directly in the series folder.
/// Newest first, the order every other source returns.
fn chapters(name: &str, dir: &Path) -> Vec<Value> {
    let mut out: Vec<(String, String, i64)> = vec![];
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let file = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        if path.is_dir() && !hidden(&file) {
            if images_in(&path).is_some() {
                out.push((file.clone(), format!("{name}/{file}"), modified(&path)));
            }
        } else if is_archive(&path) {
            let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| file.clone());
            out.push((stem, format!("{name}/{file}"), modified(&path)));
        }
    }
    if out.is_empty() && images_in(dir).is_some() {
        out.push(("Chapter 1".into(), name.to_string(), modified(dir)));
    }
    out.sort_by(|a, b| natural_cmp(&b.0, &a.0));
    out.into_iter()
        .map(|(name, url, at)| {
            json!({
                "url": url,
                "name": name,
                "chapterNumber": chapter_number(&name),
                "scanlator": "",
                "dateUpload": at,
                "version": 1,
            })
        })
        .collect()
}

fn pages(url: &str) -> Result<Value, String> {
    let (series, chapter) = match url.split_once('/') {
        Some((series, chapter)) => (series, Some(chapter)),
        None => (url, None),
    };
    let dir = series_dir(series).ok_or_else(|| "That folder is no longer in the local library".to_string())?;
    let files = match chapter {
        Some(chapter) => {
            let path = child(&dir, chapter).ok_or_else(|| "That chapter has no folder".to_string())?;
            if path.is_dir() {
                images_in(&path)
            } else {
                crate::downloads::extract(&path)
            }
        }
        None => images_in(&dir),
    }
    .ok_or_else(|| "That chapter has no pages".to_string())?;
    Ok(Value::Array(files.into_iter().map(|p| json!({ "local": p.to_string_lossy() })).collect()))
}

/// The folder's own cover image, else the first page of its first chapter.
fn cover(dir: &Path) -> Option<PathBuf> {
    let entries: Vec<PathBuf> = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).collect();
    if let Some(named) = entries.iter().find(|p| {
        p.is_file() && p.file_stem().and_then(|s| s.to_str()).is_some_and(|s| s.eq_ignore_ascii_case("cover")) && is_image(p)
    }) {
        return Some(named.clone());
    }
    let mut chapters: Vec<PathBuf> = entries.into_iter().filter(|p| p.is_dir() && !hidden(&file_name(p))).collect();
    chapters.sort_by(|a, b| natural_cmp(&file_name(a), &file_name(b)));
    for chapter in chapters {
        if let Some(files) = images_in(&chapter) {
            return files.into_iter().next();
        }
    }
    images_in(dir).and_then(|files| files.into_iter().next())
}

fn series_dir(name: &str) -> Option<PathBuf> {
    child(&root()?, name)
}

/// One plain path component, so a saved URL can't escape the local folder.
fn child(parent: &Path, name: &str) -> Option<PathBuf> {
    let name = name.trim();
    if name.is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\\') {
        return None;
    }
    Some(parent.join(name))
}

fn images_in(dir: &Path) -> Option<Vec<PathBuf>> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_file() && is_image(p)).collect();
    files.sort_by(|a, b| natural_cmp(&file_name(a), &file_name(b)));
    (!files.is_empty()).then_some(files)
}

fn is_image(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "jpg" | "jpeg" | "png" | "webp" | "gif" | "avif" | "jxl" | "heif"))
}

fn is_archive(path: &Path) -> bool {
    path.is_file() && path.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "cbz" | "zip"))
}

fn hidden(name: &str) -> bool {
    name.starts_with('.')
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn modified(path: &Path) -> i64 {
    path.metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// The first number in a chapter name, so "12.5" displays as a number.
fn chapter_number(name: &str) -> Value {
    let mut number = String::new();
    let mut started = false;
    for c in name.chars() {
        if c.is_ascii_digit() {
            started = true;
            number.push(c);
        } else if started && c == '.' && !number.contains('.') {
            number.push(c);
        } else if started {
            break;
        }
    }
    match number.trim_end_matches('.').parse::<f64>() {
        Ok(n) => json!(n),
        Err(_) => Value::Null,
    }
}

/// Compares names with their digit runs as numbers, so "2" comes before "10".
fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let (mut ai, mut bi) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (ai.peek().copied(), bi.peek().copied()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut n = String::new();
                    while let Some(c) = it.peek().copied().filter(|c| c.is_ascii_digit()) {
                        n.push(c);
                        it.next();
                    }
                    n.trim_start_matches('0').to_string()
                };
                let (n, m) = (take(&mut ai), take(&mut bi));
                match n.len().cmp(&m.len()).then_with(|| n.cmp(&m)) {
                    std::cmp::Ordering::Equal => {}
                    other => return other,
                }
            }
            (Some(x), Some(y)) => {
                let (x, y) = (x.to_ascii_lowercase(), y.to_ascii_lowercase());
                if x != y {
                    return x.cmp(&y);
                }
                ai.next();
                bi.next();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_sort_by_their_numbers() {
        let mut names = vec!["Chapter 10", "Chapter 2", "Chapter 1.5", "Chapter 1"];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(names, ["Chapter 1", "Chapter 1.5", "Chapter 2", "Chapter 10"]);
    }

    #[test]
    fn chapter_numbers_are_read_from_the_name() {
        assert_eq!(chapter_number("Chapter 12.5"), json!(12.5));
        assert_eq!(chapter_number("Ch. 007"), json!(7.0));
        assert_eq!(chapter_number("Extras"), Value::Null);
    }

    #[test]
    fn folders_become_series_and_chapters() {
        let dir = std::env::temp_dir().join(format!("nano-local-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Series/Chapter 1")).unwrap();
        std::fs::create_dir_all(dir.join("Series/Chapter 10")).unwrap();
        std::fs::write(dir.join("Series/Chapter 1/001.jpg"), b"x").unwrap();
        std::fs::write(dir.join("Series/Chapter 1/002.jpg"), b"x").unwrap();
        std::fs::write(dir.join("Series/Chapter 10/001.jpg"), b"x").unwrap();
        set_dir(dir.clone());

        let list = listing(false, None);
        assert_eq!(list["mangas"][0]["title"], "Series");
        let chapters = chapters("Series", &dir.join("Series"));
        assert_eq!(chapters[0]["name"], "Chapter 10", "newest first");
        assert_eq!(chapters[1]["name"], "Chapter 1");

        let pages = pages("Series/Chapter 1").unwrap();
        let pages = pages.as_array().unwrap();
        assert_eq!(pages.len(), 2);
        assert!(pages[0]["local"].as_str().unwrap().ends_with("001.jpg"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
