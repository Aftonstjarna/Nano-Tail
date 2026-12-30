//! A built-in source for manga kept as folders on disk:
//! `<data>/local/<Series>/<Chapter>/001.jpg`. CBZ chapters and a folder of pages directly
//! inside the series also work. The folder sits beside `downloads`, not inside it.

use crate::registry::SourceInfo;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::RwLock;

pub const ID: &str = "local";
pub const COVER_PREFIX: &str = "local-cover://";
static DIR: RwLock<Option<PathBuf>> = RwLock::new(None);

pub fn cover_url(series_name: &str) -> String {
    format!("{COVER_PREFIX}{series_name}")
}

pub fn set_dir(dir: PathBuf) {
    let _ = std::fs::create_dir_all(&dir);
    *DIR.write().unwrap() = Some(dir);
}

fn root() -> Option<PathBuf> {
    DIR.read().unwrap().clone()
}

pub fn info() -> SourceInfo {
    SourceInfo {
        id: ID.into(),
        name: "Local".into(),
        lang: String::new(),
        pkg: ID.into(),
        supports_latest: true,
        base_url: "local://".into(),
    }
}

/// Answers a source call without the extension host. Anything else is a bug in the caller.
pub fn handle(op: &str, params: Value) -> Result<Value, String> {
    match op {
        "popular" => Ok(listing(false, None)),
        "latest" => Ok(listing(true, None)),
        "search" => Ok(listing(
            false,
            params["query"].as_str().filter(|q| !q.is_empty()),
        )),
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
        let cutoff = now_ms() - 7 * 24 * 60 * 60 * 1000;
        series.retain(|(_, _, at)| *at >= cutoff);
        series.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| natural_cmp(&a.0, &b.0)));
    } else {
        // Animetail orders Popular and search results by name, case-insensitively.
        series.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
    }
    let mangas: Vec<Value> = series
        .iter()
        .map(|(name, dir, _)| manga_json(name, dir))
        .collect();
    json!({ "mangas": mangas, "hasNextPage": false })
}

fn update(params: &Value) -> Result<Value, String> {
    let mut manga = params["manga"].clone();
    let name = manga["url"].as_str().unwrap_or_default().to_string();
    let dir = series_dir(&name)
        .ok_or_else(|| "That folder is no longer in the local library".to_string())?;
    let meta = metadata(&dir);
    manga["title"] = json!(
        meta.title
            .as_deref()
            .filter(|t| !t.trim().is_empty())
            .unwrap_or(&name)
    );
    manga["thumbnailUrl"] = json!(cover_url(&name));
    apply_meta(&mut manga, meta);
    Ok(json!({ "manga": manga, "chapters": chapters(&name, &dir) }))
}

fn manga_json(name: &str, _dir: &Path) -> Value {
    json!({
        "url": name,
        "title": name,
        "thumbnailUrl": cover_url(name),
        "author": "",
        "artist": "",
        "description": "",
        "genre": "",
        "status": 0,
        "initialized": true,
    })
}

fn apply_meta(manga: &mut Value, meta: Meta) {
    for (key, value) in [
        ("author", meta.author),
        ("artist", meta.artist),
        ("description", meta.description),
        ("genre", meta.genre),
    ] {
        if let Some(value) = value.filter(|v| !v.trim().is_empty()) {
            manga[key] = json!(value);
        }
    }
    if let Some(status) = meta.status {
        manga["status"] = json!(status);
    }
}

/// Subfolders with pages, then archive chapters, then pages directly in the series folder.
/// Newest first, the order every other source returns.
fn chapters(name: &str, dir: &Path) -> Vec<Value> {
    let title = metadata(dir).title.unwrap_or_else(|| name.to_string());
    let mut out: Vec<(String, String, i64, f64)> = vec![];
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let file = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        if path.is_dir() && !hidden(&file) {
            if images_in(&path).is_some() {
                let number = parse_chapter_number(&title, &file);
                out.push((
                    file.clone(),
                    format!("{name}/{file}"),
                    modified(&path),
                    number,
                ));
            }
        } else if is_archive(&path) {
            let stem = path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| file.clone());
            let number = parse_chapter_number(&title, &stem);
            out.push((stem, format!("{name}/{file}"), modified(&path), number));
        }
    }
    if out.is_empty() && images_in(dir).is_some() {
        out.push(("Chapter 1".into(), name.to_string(), modified(dir), 1.0));
    }
    // Highest chapter first, ties by name, the order Animetail and the extensions use.
    out.sort_by(|a, b| {
        b.3.partial_cmp(&a.3)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| natural_cmp(&b.0, &a.0))
    });
    let overrides: Vec<Value> = std::fs::read(dir.join("chapters.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let mut chapters: Vec<Value> = out
        .into_iter()
        .map(|(name, url, at, number)| {
            json!({
                "url": url,
                "name": name,
                "chapterNumber": number,
                "scanlator": "",
                "dateUpload": at,
                "version": 1,
            })
        })
        .collect();
    // chapters.json wins over the folder names, matched by chapter number like Animetail.
    for chapter in &mut chapters {
        let Some(number) = chapter["chapterNumber"].as_f64() else {
            continue;
        };
        let Some(data) = overrides.iter().find(|o| {
            o["chapter_number"]
                .as_f64()
                .is_some_and(|n| (n - number).abs() < 1e-4)
        }) else {
            continue;
        };
        if let Some(name) = data["name"].as_str().filter(|n| !n.trim().is_empty()) {
            chapter["name"] = json!(name);
        }
        if let Some(scanlator) = data["scanlator"].as_str() {
            chapter["scanlator"] = json!(scanlator);
        }
        if let Some(at) = data["date_upload"].as_str().and_then(iso_date_ms) {
            chapter["dateUpload"] = json!(at);
        }
    }
    chapters
}

fn pages(url: &str) -> Result<Value, String> {
    let (series, chapter) = match url.split_once('/') {
        Some((series, chapter)) => (series, Some(chapter)),
        None => (url, None),
    };
    let dir = series_dir(series)
        .ok_or_else(|| "That folder is no longer in the local library".to_string())?;
    let files = match chapter {
        Some(chapter) => {
            let path =
                child(&dir, chapter).ok_or_else(|| "That chapter has no folder".to_string())?;
            if path.is_dir() {
                images_in(&path)
            } else {
                crate::downloads::extract(&path)
            }
        }
        None => images_in(&dir),
    }
    .ok_or_else(|| "That chapter has no pages".to_string())?;
    Ok(Value::Array(
        files
            .into_iter()
            .map(|p| json!({ "local": p.to_string_lossy() }))
            .collect(),
    ))
}

/// A file named cover.* in the series folder, which is all the listing shows.
fn cover_file(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.is_file()
                && p.file_stem()
                    .and_then(|s| s.to_str())
                    .is_some_and(|s| s.eq_ignore_ascii_case("cover"))
                && is_image(p)
        })
}

/// Reads the cover image bytes for a local series directly from `cover.*`,
/// the first page of the first chapter folder, or the first page of the first archive.
pub fn cover_bytes(series_name: &str) -> Option<Vec<u8>> {
    cover_bytes_in(&series_dir(series_name)?)
}

fn cover_bytes_in(dir: &Path) -> Option<Vec<u8>> {
    if let Some(cover) = cover_file(dir)
        && let Ok(bytes) = std::fs::read(&cover)
    {
        return Some(bytes);
    }
    let mut chapters: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir() && !hidden(&file_name(p)))
        .collect();
    chapters.sort_by(|a, b| natural_cmp(&file_name(a), &file_name(b)));
    for chapter in chapters {
        if let Some(files) = images_in(&chapter)
            && let Some(first) = files.into_iter().next()
            && let Ok(bytes) = std::fs::read(&first)
        {
            return Some(bytes);
        }
    }
    if let Some(files) = images_in(dir)
        && let Some(first) = files.into_iter().next()
        && let Ok(bytes) = std::fs::read(&first)
    {
        return Some(bytes);
    }
    let mut archives: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| is_archive(p))
        .collect();
    archives.sort_by(|a, b| natural_cmp(&file_name(a), &file_name(b)));
    archives
        .into_iter()
        .find_map(|archive| first_image_in_archive(&archive))
}

fn first_image_in_archive(archive: &Path) -> Option<Vec<u8>> {
    use std::io::Read;
    let file = std::fs::File::open(archive).ok()?;
    let mut zip = zip::ZipArchive::new(file).ok()?;
    let mut entries: Vec<(String, usize)> = (0..zip.len())
        .filter_map(|i| {
            let entry = zip.by_index(i).ok()?;
            let name = entry.name().ok()?.into_owned();
            (!entry.is_dir() && is_image(Path::new(&name))).then_some((name, i))
        })
        .collect();
    entries.sort_by(|a, b| natural_cmp(&a.0, &b.0).then_with(|| a.0.cmp(&b.0)));
    let (_, idx) = entries.into_iter().next()?;
    let mut entry = zip.by_index(idx).ok()?;
    let mut bytes = Vec::new();
    entry.read_to_end(&mut bytes).ok()?;
    (!bytes.is_empty()).then_some(bytes)
}

/// Series metadata from the folder, the same files Animetail reads.
#[derive(Default)]
struct Meta {
    title: Option<String>,
    author: Option<String>,
    artist: Option<String>,
    description: Option<String>,
    genre: Option<String>,
    status: Option<i64>,
}

/// ComicInfo.xml at the series root wins, then the legacy details.json, then a ComicInfo.xml
/// sitting inside a chapter archive.
fn metadata(dir: &Path) -> Meta {
    if let Ok(xml) = std::fs::read_to_string(dir.join("ComicInfo.xml")) {
        if let Some(meta) = from_comic_info(&xml) {
            return meta;
        }
    }
    if let Some(meta) = std::fs::read(dir.join("details.json"))
        .ok()
        .and_then(|bytes| from_details(&bytes))
    {
        return meta;
    }
    comic_info_in_archives(dir)
        .and_then(|xml| from_comic_info(&xml))
        .unwrap_or_default()
}

fn from_comic_info(xml: &str) -> Option<Meta> {
    let tag = |name: &str| tag_text(xml, name).filter(|t| !t.trim().is_empty());
    let title = tag("Series").or_else(|| tag("Title"));
    let author = tag("Writer");
    let artist = join_list([
        tag("Penciller"),
        tag("Inker"),
        tag("Colorist"),
        tag("Letterer"),
        tag("CoverArtist"),
    ]);
    let description = tag("Summary");
    let genre = join_list([tag("Genre"), tag("Tags"), tag("Categories")]);
    let status = tag("PublishingStatus").map(|s| status_value(&s));
    (title.is_some()
        || author.is_some()
        || description.is_some()
        || genre.is_some()
        || status.is_some())
    .then_some(Meta {
        title,
        author,
        artist,
        description,
        genre,
        status,
    })
}

fn from_details(bytes: &[u8]) -> Option<Meta> {
    let v: Value = serde_json::from_slice(bytes).ok()?;
    let text = |key: &str| {
        v[key]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
    };
    let genre = match &v["genre"] {
        Value::Array(items) => join_list(items.iter().map(|g| g.as_str().map(str::to_string))),
        other => other
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string),
    };
    let meta = Meta {
        title: text("title"),
        author: text("author"),
        artist: text("artist"),
        description: text("description"),
        genre,
        status: v["status"].as_i64(),
    };
    (meta.title.is_some()
        || meta.author.is_some()
        || meta.artist.is_some()
        || meta.description.is_some()
        || meta.genre.is_some()
        || meta.status.is_some())
    .then_some(meta)
}

/// The first ComicInfo.xml found inside the series' CBZ/ZIP chapters.
fn comic_info_in_archives(dir: &Path) -> Option<String> {
    use std::io::Read;
    let mut archives: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| is_archive(p))
        .collect();
    archives.sort_by(|a, b| natural_cmp(&file_name(a), &file_name(b)));
    for archive in archives {
        let Ok(file) = std::fs::File::open(&archive) else {
            continue;
        };
        let Ok(mut zip) = zip::ZipArchive::new(file) else {
            continue;
        };
        for i in 0..zip.len() {
            let Ok(mut entry) = zip.by_index(i) else {
                continue;
            };
            let Ok(entry_name) = entry.name() else {
                continue;
            };
            let name = entry_name.rsplit('/').next().unwrap_or_default();
            if !name.eq_ignore_ascii_case("ComicInfo.xml") {
                continue;
            }
            let mut text = String::new();
            if entry.read_to_string(&mut text).is_ok() {
                return Some(text);
            }
        }
    }
    None
}

/// Text of the first `<tag>` element. ComicInfo is flat, so a scanner is enough
/// and avoids pulling in an XML parser for a few fields.
fn tag_text(xml: &str, tag: &str) -> Option<String> {
    let lower = xml.to_ascii_lowercase();
    let needle = format!("<{}", tag.to_ascii_lowercase());
    let close = format!("</{}", tag.to_ascii_lowercase());
    let mut from = 0;
    while let Some(found) = lower[from..].find(&needle) {
        let start = from + found;
        let after = start + needle.len();
        let boundary = lower[after..].chars().next();
        if boundary.is_none_or(|c| !(c.is_whitespace() || c == '>' || c == '/')) {
            from = after;
            continue;
        }
        let Some(open_end) = lower[after..].find('>') else {
            return None;
        };
        let body = after + open_end + 1;
        let Some(close_at) = lower[body..].find(&close) else {
            return None;
        };
        let raw = xml[body..body + close_at].trim();
        let raw = raw
            .strip_prefix("<![CDATA[")
            .and_then(|t| t.strip_suffix("]]>"))
            .unwrap_or(raw)
            .trim();
        let text = unescape(raw);
        return (!text.is_empty()).then_some(text);
    }
    None
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let Some(end) = rest.find(';').filter(|end| *end <= 10) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let entity = &rest[1..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => entity.strip_prefix('#').and_then(|n| {
                if let Some(hex) = n.strip_prefix('x').or_else(|| n.strip_prefix('X')) {
                    u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
                } else {
                    n.parse::<u32>().ok().and_then(char::from_u32)
                }
            }),
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn join_list(parts: impl IntoIterator<Item = Option<String>>) -> Option<String> {
    let mut seen: Vec<String> = Vec::new();
    for part in parts.into_iter().flatten() {
        for item in part.split(',').map(str::trim).filter(|i| !i.is_empty()) {
            if !seen.iter().any(|s| s.eq_ignore_ascii_case(item)) {
                seen.push(item.to_string());
            }
        }
    }
    (!seen.is_empty()).then(|| seen.join(", "))
}

fn status_value(status: &str) -> i64 {
    match status.trim().to_ascii_lowercase().as_str() {
        "ongoing" => 1,
        "completed" => 2,
        "licensed" => 3,
        "publishing finished" => 4,
        "cancelled" | "canceled" => 5,
        "on hiatus" => 6,
        _ => 0,
    }
}

/// "2024-01-31T12:34:56" as milliseconds since the epoch, for chapters.json.
fn iso_date_ms(text: &str) -> Option<i64> {
    let (date, time) = text.trim().split_once('T')?;
    let mut date = date.split('-');
    let (year, month, day) = (
        date.next()?.parse::<i64>().ok()?,
        date.next()?.parse::<i64>().ok()?,
        date.next()?.parse::<i64>().ok()?,
    );
    let mut time = time.split(':');
    let hours = time.next()?.parse::<i64>().ok()?;
    let minutes = time.next()?.parse::<i64>().ok()?;
    let seconds = time
        .next()
        .unwrap_or("0")
        .trim_end_matches(|c: char| c == 'Z' || c == 'z')
        .split('.')
        .next()?
        .parse::<i64>()
        .unwrap_or(0);
    let days = days_from_civil(year, month, day);
    Some((days * 86_400 + hours * 3_600 + minutes * 60 + seconds) * 1_000)
}

/// Days since 1970-01-01 for a civil date (Howard Hinnant's algorithm).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let month = (month + 9) % 12;
    let doy = (153 * month + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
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
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && is_image(p))
        .collect();
    files.sort_by(|a, b| natural_cmp(&file_name(a), &file_name(b)));
    (!files.is_empty()).then_some(files)
}

fn is_image(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        matches!(
            e.to_ascii_lowercase().as_str(),
            "jpg" | "jpeg" | "png" | "webp" | "gif" | "avif" | "jxl" | "heif"
        )
    })
}

fn is_archive(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "cbz" | "zip"))
}

fn hidden(name: &str) -> bool {
    name.starts_with('.')
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn modified(path: &Path) -> i64 {
    path.metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Animetail's ChapterRecognition: a chapter marker wins, volume and version tags are
/// ignored, then the first number. -1 when the name has no number.
fn parse_chapter_number(title: &str, name: &str) -> f64 {
    let title = title.to_lowercase();
    let mut clean = name.to_lowercase();
    if !title.is_empty() {
        clean = clean.replace(&title, "");
    }
    let clean = clean.trim().replace([',', '-'], ".");
    let candidates = numbers(&clean);
    if candidates.len() > 1 {
        let stripped = strip_volume_tags(&clean);
        if let Some(n) =
            after_marker(&stripped, "ch.").or_else(|| after_marker(&stripped, "chapter"))
        {
            return n;
        }
        if let Some((value, _)) = numbers(&stripped).first() {
            return *value;
        }
    }
    candidates.first().map(|(value, _)| *value).unwrap_or(-1.0)
}

/// Number, decimal and letter suffix, as whole [0-9]+(\.[0-9]+)?([a-z]+)? matches.
fn numbers(text: &str) -> Vec<(f64, usize)> {
    let bytes = text.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            if let Some((value, end)) = number_at(text, i) {
                out.push((value, end));
                i = end;
                continue;
            }
        }
        i += 1;
    }
    out
}

fn number_at(text: &str, start: usize) -> Option<(f64, usize)> {
    let bytes = text.as_bytes();
    let mut i = start;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    let mut value: f64 = text[start..i].parse().ok()?;
    if i + 1 < bytes.len() && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
        let mut j = i + 1;
        while j < bytes.len() && bytes[j].is_ascii_digit() {
            j += 1;
        }
        value += text[i..j].parse::<f64>().ok()?;
        i = j;
    }
    let mut j = i;
    while j < bytes.len() && bytes[j].is_ascii_alphabetic() {
        j += 1;
    }
    value += suffix_value(&text[i..j]);
    Some((value, j))
}

/// "12extra" counts as 12.99, "12a" as 12.1, and so on.
fn suffix_value(suffix: &str) -> f64 {
    if suffix.contains("extra") {
        return 0.99;
    }
    if suffix.contains("omake") {
        return 0.98;
    }
    if suffix.contains("special") {
        return 0.97;
    }
    let suffix = suffix.trim_start_matches('.');
    if suffix.len() == 1 {
        let n = suffix.chars().next().unwrap() as i32 - 'a' as i32 + 1;
        if n < 10 {
            return n as f64 / 10.0;
        }
    }
    0.0
}

fn after_marker(text: &str, marker: &str) -> Option<f64> {
    let mut from = 0;
    while let Some(found) = text[from..].find(marker) {
        let start = from + found + marker.len();
        let rest = &text[start..];
        let skip = rest.len() - rest.trim_start_matches([' ', '.', ':']).len();
        if let Some((value, _)) = number_at(text, start + skip) {
            return Some(value);
        }
        from = start;
    }
    None
}

/// Drops "vol 2", "v2", "version 3", "season 1" and similar, which aren't chapter numbers.
fn strip_volume_tags(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        let at_boundary = i == 0 || !bytes[i - 1].is_ascii_alphabetic();
        if at_boundary {
            if let Some(len) = volume_tag(&text[i..]) {
                i += len;
                continue;
            }
        }
        let ch = text[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn volume_tag(text: &str) -> Option<usize> {
    let lower = text.to_ascii_lowercase();
    for key in ["version", "volume", "vol", "ver", "season", "v", "s"] {
        if !lower.starts_with(key) {
            continue;
        }
        let mut i = key.len();
        if let Some(c) = lower[i..]
            .chars()
            .next()
            .filter(|c| !c.is_ascii_alphabetic())
        {
            i += c.len_utf8();
        }
        let digits = i;
        while i < lower.len() && lower.as_bytes()[i].is_ascii_digit() {
            i += 1;
        }
        if i > digits {
            return Some(i);
        }
    }
    None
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
        assert_eq!(
            names,
            ["Chapter 1", "Chapter 1.5", "Chapter 2", "Chapter 10"]
        );
    }

    #[test]
    fn chapter_numbers_are_read_from_the_name() {
        assert_eq!(parse_chapter_number("Naruto", "Chapter 12.5"), 12.5);
        assert_eq!(parse_chapter_number("Naruto", "Ch. 007"), 7.0);
        assert_eq!(
            parse_chapter_number("Naruto", "Vol. 2 Ch. 5"),
            5.0,
            "the volume number is not the chapter"
        );
        assert_eq!(
            parse_chapter_number("Naruto", "Bleach 567: Down With Snowwhite"),
            567.0
        );
        assert_eq!(parse_chapter_number("Naruto", "Ch. 7extra"), 7.99);
        assert_eq!(parse_chapter_number("Naruto", "Ch. 2b"), 2.2);
        assert_eq!(
            parse_chapter_number("5-toubun no Hanayome", "5-toubun no Hanayome 12"),
            12.0,
            "the series title is dropped first"
        );
        assert_eq!(parse_chapter_number("Naruto", "Extras"), -1.0);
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

    #[test]
    fn comic_info_supplies_series_metadata() {
        let dir = std::env::temp_dir().join(format!("nano-local-meta-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("ComicInfo.xml"),
            r#"<?xml version="1.0" encoding="utf-8"?>
<ComicInfo>
  <Series>Yamatai &amp; Co</Series>
  <Title>Volume 1</Title>
  <Writer>Someone</Writer>
  <Penciller>Artist A</Penciller>
  <Inker>Artist B</Inker>
  <Genre>Action, Drama</Genre>
  <Tags>Fantasy</Tags>
  <Summary>About &lt;things&gt;.</Summary>
  <PublishingStatus>Ongoing</PublishingStatus>
</ComicInfo>"#,
        )
        .unwrap();
        let meta = metadata(&dir);
        assert_eq!(meta.title.as_deref(), Some("Yamatai & Co"));
        assert_eq!(meta.author.as_deref(), Some("Someone"));
        assert_eq!(meta.artist.as_deref(), Some("Artist A, Artist B"));
        assert_eq!(meta.genre.as_deref(), Some("Action, Drama, Fantasy"));
        assert_eq!(meta.description.as_deref(), Some("About <things>."));
        assert_eq!(meta.status, Some(1));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn details_json_is_the_fallback() {
        let dir = std::env::temp_dir().join(format!("nano-local-details-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("details.json"),
            r#"{"title":"Local Title","author":"An Author","description":"Words","genre":["One","Two"],"status":2}"#,
        )
        .unwrap();
        let meta = metadata(&dir);
        assert_eq!(meta.title.as_deref(), Some("Local Title"));
        assert_eq!(meta.author.as_deref(), Some("An Author"));
        assert_eq!(meta.genre.as_deref(), Some("One, Two"));
        assert_eq!(meta.status, Some(2));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chapters_json_overrides_folder_names() {
        let dir = std::env::temp_dir().join(format!("nano-local-chapters-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Series/Chapter 5")).unwrap();
        std::fs::write(dir.join("Series/Chapter 5/001.jpg"), b"x").unwrap();
        std::fs::write(
            dir.join("Series/chapters.json"),
            r#"[{"name":"The Good One","chapter_number":5.0,"scanlator":"Team","date_upload":"2024-01-31T12:00:00"}]"#,
        )
        .unwrap();
        let chapters = chapters("Series", &dir.join("Series"));
        assert_eq!(chapters[0]["name"], "The Good One");
        assert_eq!(chapters[0]["scanlator"], "Team");
        assert_eq!(chapters[0]["dateUpload"], 1_706_702_400_000i64);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn comic_info_inside_an_archive_is_used() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("nano-local-archive-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Series")).unwrap();
        let mut zip =
            zip::ZipWriter::new(std::fs::File::create(dir.join("Series/Chapter 1.cbz")).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file("ComicInfo.xml", options).unwrap();
        zip.write_all(b"<ComicInfo><Series>From The Archive</Series></ComicInfo>")
            .unwrap();
        zip.finish().unwrap();
        let meta = metadata(&dir.join("Series"));
        assert_eq!(meta.title.as_deref(), Some("From The Archive"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn local_cover_bytes_reads_cover_file_folder_and_cbz() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("nano-local-cover-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let cbz_series = dir.join("Archive Series");
        std::fs::create_dir_all(&cbz_series).unwrap();
        assert_eq!(
            manga_json("Archive Series", &cbz_series)["thumbnailUrl"],
            "local-cover://Archive Series"
        );

        let mut zip =
            zip::ZipWriter::new(std::fs::File::create(cbz_series.join("Chapter 1.cbz")).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file("002.png", options).unwrap();
        zip.write_all(b"second-page").unwrap();
        zip.start_file("001.png", options).unwrap();
        zip.write_all(b"first-cbz-page").unwrap();
        zip.finish().unwrap();
        assert_eq!(
            cover_bytes_in(&cbz_series).as_deref(),
            Some(b"first-cbz-page".as_slice())
        );

        std::fs::create_dir_all(cbz_series.join("Chapter 2")).unwrap();
        std::fs::write(cbz_series.join("Chapter 2/001.jpg"), b"folder-page").unwrap();
        assert_eq!(
            cover_bytes_in(&cbz_series).as_deref(),
            Some(b"folder-page".as_slice())
        );

        std::fs::write(cbz_series.join("cover.webp"), b"explicit-cover").unwrap();
        assert_eq!(
            cover_bytes_in(&cbz_series).as_deref(),
            Some(b"explicit-cover".as_slice())
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
