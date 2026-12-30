//! Chapters saved for reading offline, laid out like Mihon's so the folders mean the same in both apps:
//! `<downloads>/<Source (LANG)>/<Series title>/<scanlator>_<chapter>/001.jpg`.
//! Chapters download into `<name>_tmp` and get renamed when done, so a half-finished one never looks complete.

use crate::Source;
use async_lock::Semaphore;
use futures::{StreamExt, future::Either, stream::FuturesUnordered};
use gpui::{App, AppContext, AsyncApp, Context, Entity, Global};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, RwLock};

static DEFAULT: OnceLock<PathBuf> = OnceLock::new();
static DIR: RwLock<Option<PathBuf>> = RwLock::new(None);
static QUEUE_PATH: RwLock<Option<PathBuf>> = RwLock::new(None);
static CBZ: AtomicBool = AtomicBool::new(false);
static HASH: AtomicBool = AtomicBool::new(false);
static DISK_GEN: AtomicU64 = AtomicU64::new(0);
/// Mihon's defaults
pub const DEFAULT_SOURCES: u32 = 5;
pub const DEFAULT_PAGES: u32 = 5;
static SOURCES: AtomicU32 = AtomicU32::new(DEFAULT_SOURCES);
static PAGES: AtomicU32 = AtomicU32::new(DEFAULT_PAGES);
const TMP: &str = "_tmp";
const SIDECAR: &str = "nano.json";

#[derive(Clone, Default)]
pub struct Downloaded {
    names: HashSet<String>,
    by_url: HashMap<String, String>,
}

impl Downloaded {
    pub fn from_names(names: HashSet<String>) -> Self {
        Self {
            names,
            by_url: HashMap::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.names.len()
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    pub fn insert(&mut self, name: String) {
        self.names.insert(name);
    }

    pub fn matching(&self, chapter: &Value) -> Option<String> {
        matching_name(&self.names, chapter).or_else(|| {
            let url = chapter["url"].as_str().filter(|u| !u.is_empty())?;
            self.by_url.get(url).cloned()
        })
    }

    pub fn has(&self, chapter: &Value) -> bool {
        self.matching(chapter).is_some()
    }
}

pub fn set_queue_path(path: PathBuf) {
    *QUEUE_PATH.write().unwrap() = Some(path);
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PersistedJob {
    pub source_id: String,
    pub title: String,
    pub manga: Value,
    pub chapter: Value,
    pub failed: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PersistedQueue {
    pub paused: bool,
    pub jobs: Vec<PersistedJob>,
}

fn save_queue_to(path: &Path, queue: &PersistedQueue) {
    if queue.jobs.is_empty() && !queue.paused {
        let _ = std::fs::remove_file(path);
        return;
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let Ok(bytes) = serde_json::to_vec(queue) else {
        return;
    };
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, bytes).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

fn load_queue_from(path: &Path) -> PersistedQueue {
    std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn pick_next_index_by_source(
    items: &[(String, String)],
    is_queued: impl Fn(&str) -> bool,
    active_sources: &HashSet<&str>,
) -> Option<usize> {
    items
        .iter()
        .position(|(url, source_id)| is_queued(url) && !active_sources.contains(source_id.as_str()))
}

/// How a finished chapter is stored: a folder of page images, or one CBZ archive.
#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub enum Format {
    #[default]
    Pages,
    Cbz,
}
/// Mihon's limit, less room for its optional hash suffix and ".cbz".
const MAX_NAME_BYTES: usize = 240 - 11;

pub fn set_dir(dir: PathBuf) {
    let _ = DEFAULT.set(dir.clone());
    *DIR.write().unwrap() = Some(dir);
}

pub fn default_dir() -> Option<PathBuf> {
    DEFAULT.get().cloned()
}

/// Applies the saved settings. An empty folder means the default one.
pub fn apply(folder: &str, format: Format) {
    *DIR.write().unwrap() = if folder.is_empty() {
        default_dir()
    } else {
        Some(crate::portable::resolve(folder))
    };
    CBZ.store(format == Format::Cbz, Ordering::Relaxed);
    DISK_GEN.fetch_add(1, Ordering::Relaxed);
}

/// 0 sources means no limit.
pub fn set_limits(sources: Option<u32>, pages: Option<u32>) {
    SOURCES.store(sources_limit(sources), Ordering::Relaxed);
    PAGES.store(pages.unwrap_or(DEFAULT_PAGES).max(1), Ordering::Relaxed);
}

fn sources_limit(chosen: Option<u32>) -> u32 {
    match chosen.unwrap_or(DEFAULT_SOURCES) {
        0 => u32::MAX,
        n => n,
    }
}

/// Goes up when the chapters on disk may have changed.
pub fn disk_gen() -> u64 {
    DISK_GEN.load(Ordering::Relaxed)
}

pub fn set_hash(on: bool) {
    HASH.store(on, Ordering::Relaxed);
}

pub fn dir() -> Option<PathBuf> {
    DIR.read().unwrap().clone()
}

/// Mihon's `DiskUtil.buildValidFilename`: no FAT-invalid characters, no leading or trailing dots and spaces.
pub fn valid_name(name: &str, max_bytes: usize) -> String {
    let name = name.trim_matches(|c| c == '.' || c == ' ');
    if name.is_empty() {
        return "(invalid)".into();
    }
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        let bad = c <= '\u{1f}'
            || c == '\u{7f}'
            || matches!(c, '"' | '*' | '/' | ':' | '<' | '>' | '?' | '\\' | '|');
        let c = if bad { '_' } else { c };
        if out.len() + c.len_utf8() > max_bytes {
            break;
        }
        out.push(c);
    }
    out
}

/// "Name (LANG)", like Mihon's `HttpSource.toString`. A removed extension's language is unknown, so its folder is found by name.
fn source_dir(source: &Source) -> Option<PathBuf> {
    let root = dir()?;
    if !source.lang.is_empty() {
        return Some(root.join(valid_name(
            &format!("{} ({})", source.name, source.lang.to_uppercase()),
            240,
        )));
    }
    let prefix = format!("{} (", valid_name(&source.name, 240));
    std::fs::read_dir(&root)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(&prefix))
        })
}

pub fn series_dir(source: &Source, title: &str) -> Option<PathBuf> {
    Some(source_dir(source)?.join(valid_name(title, 240)))
}

/// Short hex suffix derived from the chapter URL so similarly named chapters stay distinct.
fn chapter_hash(chapter: &Value) -> String {
    use sha2::Digest;
    let url = chapter["url"].as_str().unwrap_or_default();
    if url.is_empty() {
        return String::new();
    }
    let d = sha2::Sha256::digest(url.as_bytes());
    format!("{:02x}{:02x}{:02x}", d[0], d[1], d[2])
}

/// Plain Mihon chapter folder name: "scanlator_name", or just the name.
pub fn chapter_name_plain(chapter: &Value) -> String {
    let name = chapter["name"]
        .as_str()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or("Chapter");
    match chapter["scanlator"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
    {
        Some(group) => valid_name(&format!("{group}_{name}"), MAX_NAME_BYTES),
        None => valid_name(name, MAX_NAME_BYTES),
    }
}

/// Chapter folder name with the URL hash appended when present.
pub fn chapter_name_hashed(chapter: &Value) -> String {
    let base = chapter_name_plain(chapter);
    let h = chapter_hash(chapter);
    if h.is_empty() {
        base
    } else {
        format!("{base}_{h}")
    }
}

/// Chapter folder name according to the current filename hash setting.
pub fn chapter_name(chapter: &Value) -> String {
    if HASH.load(Ordering::Relaxed) {
        chapter_name_hashed(chapter)
    } else {
        chapter_name_plain(chapter)
    }
}

/// Returns the saved folder or archive stem matching `chapter`, trying the active style then the alternate.
pub fn matching_name(names: &HashSet<String>, chapter: &Value) -> Option<String> {
    let primary = chapter_name(chapter);
    if names.contains(&primary) {
        return Some(primary);
    }
    let alt = if HASH.load(Ordering::Relaxed) {
        chapter_name_plain(chapter)
    } else {
        chapter_name_hashed(chapter)
    };
    (alt != primary && names.contains(&alt)).then_some(alt)
}

pub fn has_chapter(downloaded: &Downloaded, chapter: &Value) -> bool {
    downloaded.has(chapter)
}

/// Finished chapters in a series folder, by name: a folder of pages or a `.cbz` archive.
fn chapter_names(dir: &Path) -> HashSet<String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return HashSet::new();
    };
    entries
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            let name = e.file_name().into_string().ok()?;
            if path.is_dir() {
                return (!name.ends_with(TMP)).then_some(name);
            }
            is_archive(&path).then(|| path.file_stem()?.to_str().map(str::to_string))?
        })
        .collect()
}

pub fn is_archive(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "cbz" | "zip"))
}

fn downloaded_in(dir: &Path) -> Downloaded {
    let names = chapter_names(dir);
    let mut by_url = HashMap::new();
    if let Ok(bytes) = std::fs::read(dir.join(SIDECAR))
        && let Ok(saved) = serde_json::from_slice::<Value>(&bytes)
        && let Some(chapters) = saved["chapters"].as_array()
    {
        for c in chapters {
            if let Some(url) = c["url"].as_str().filter(|u| !u.is_empty())
                && let Some(stem) = matching_name(&names, c)
            {
                by_url.insert(url.to_string(), stem);
            }
        }
    }
    Downloaded { names, by_url }
}

/// The finished chapters of a series, by name and sidecar URL mapping.
pub fn downloaded(source: &Source, title: &str) -> Downloaded {
    series_dir(source, title)
        .map(|d| downloaded_in(&d))
        .unwrap_or_default()
}

/// A downloaded chapter's page files in reading order, if it's downloaded.
pub fn local_pages(source: &Source, title: &str, chapter: &Value) -> Option<Vec<PathBuf>> {
    let series = series_dir(source, title)?;
    let primary = chapter_name(chapter);
    let alt = if HASH.load(Ordering::Relaxed) {
        chapter_name_plain(chapter)
    } else {
        chapter_name_hashed(chapter)
    };
    let mut candidates = vec![primary.clone()];
    if alt != primary {
        candidates.push(alt);
    }
    let find_in = |name: &str| -> Option<Vec<PathBuf>> {
        let dir = series.join(name);
        if dir.is_dir()
            && let Some(pages) = images_in(&dir)
        {
            return Some(pages);
        }
        let archive = ["cbz", "zip"]
            .iter()
            .map(|e| series.join(format!("{name}.{e}")))
            .find(|p| p.is_file())?;
        extract(&archive)
    };
    for name in &candidates {
        if let Some(pages) = find_in(name) {
            return Some(pages);
        }
    }
    if let Some(stem) = downloaded_in(&series).matching(chapter)
        && !candidates.contains(&stem)
    {
        return find_in(&stem);
    }
    None
}

pub fn images_in(dir: &Path) -> Option<Vec<PathBuf>> {
    let mut pages: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| is_image(p))
        .collect();
    pages.sort_by(|a, b| natural(&a.to_string_lossy(), &b.to_string_lossy()));
    (!pages.is_empty()).then_some(pages)
}

/// Case-blind order that reads digit runs as numbers, so 2 comes before 10
pub fn natural(a: &str, b: &str) -> std::cmp::Ordering {
    let key = |s: &str| -> Vec<(u8, usize, Vec<u8>)> {
        let lower = s.to_lowercase();
        let runs = lower
            .as_bytes()
            .chunk_by(|a, b| a.is_ascii_digit() && b.is_ascii_digit());
        runs.map(|run| {
            if !run[0].is_ascii_digit() {
                return (run[0], 0, vec![]);
            }
            let digits: Vec<u8> = run.iter().copied().skip_while(|&d| d == b'0').collect();
            (b'0', digits.len(), digits)
        })
        .collect()
    };
    key(a).cmp(&key(b)).then_with(|| a.cmp(b))
}

pub fn is_image(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        matches!(
            e.to_ascii_lowercase().as_str(),
            "jpg" | "jpeg" | "png" | "webp" | "gif" | "avif" | "jxl" | "heif"
        )
    })
}

fn extract_root() -> PathBuf {
    // A portable copy leaves no unpacked pages behind on the computer it visits
    crate::portable::data()
        .map_or_else(std::env::temp_dir, |d| d.join("tmp"))
        .join("nano-cbz")
}

/// Unpacks an archive's pages to a scratch folder, since pages are read from files. Cleared at launch.
pub(crate) fn extract(archive: &Path) -> Option<Vec<PathBuf>> {
    use std::hash::{Hash, Hasher};
    let meta = archive.metadata().ok()?;
    let mut hash = std::hash::DefaultHasher::new();
    (archive, meta.len(), meta.modified().ok()).hash(&mut hash);
    let out = extract_root().join(format!("{:016x}", hash.finish()));
    if let Some(pages) = images_in(&out) {
        return Some(pages);
    }
    let mut zip = zip::ZipArchive::new(std::fs::File::open(archive).ok()?).ok()?;
    let mut entries: Vec<(String, usize)> = (0..zip.len())
        .filter_map(|i| {
            let file = zip.by_index(i).ok()?;
            let name = file.name().ok()?.into_owned();
            (!file.is_dir() && is_image(Path::new(&name))).then_some((name, i))
        })
        .collect();
    entries.sort_by(|a, b| natural(&a.0, &b.0));
    let part = out.with_extension("part");
    let _ = std::fs::remove_dir_all(&part);
    std::fs::create_dir_all(&part).ok()?;
    for (n, (name, i)) in entries.iter().enumerate() {
        let ext = Path::new(name).extension()?.to_str()?;
        let mut file = std::fs::File::create(part.join(format!("{n:05}.{ext}"))).ok()?;
        std::io::copy(&mut zip.by_index(*i).ok()?, &mut file).ok()?;
    }
    std::fs::rename(&part, &out).ok()?;
    images_in(&out)
}

/// Packs a chapter's pages into an archive. Images are already compressed, so they're stored as they are.
fn pack(pages: &Path, archive: &Path) -> Result<(), String> {
    let files = images_in(pages).ok_or("no pages to pack")?;
    let mut zip = zip::ZipWriter::new(std::fs::File::create(archive).map_err(|e| e.to_string())?);
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for path in files {
        zip.start_file(
            path.file_name().and_then(|n| n.to_str()).unwrap_or("page"),
            options,
        )
        .map_err(|e| e.to_string())?;
        std::io::copy(
            &mut std::fs::File::open(&path).map_err(|e| e.to_string())?,
            &mut zip,
        )
        .map_err(|e| e.to_string())?;
    }
    zip.finish().map(drop).map_err(|e| e.to_string())
}

fn delete_in(dir: &Path, chapter: &Value) {
    let plain = chapter_name_plain(chapter);
    let hashed = chapter_name_hashed(chapter);
    let mut stems = HashSet::from([plain, hashed]);
    if let Some(stem) = downloaded_in(dir).matching(chapter) {
        stems.insert(stem);
    }
    for name in stems {
        let _ = std::fs::remove_dir_all(dir.join(&name));
        let _ = std::fs::remove_dir_all(dir.join(format!("{name}{TMP}")));
        let _ = std::fs::remove_file(dir.join(format!("{name}.cbz")));
        let _ = std::fs::remove_file(dir.join(format!("{name}.zip")));
    }
    if let Some(url) = chapter["url"].as_str().filter(|u| !u.is_empty()) {
        let sidecar = dir.join(SIDECAR);
        if let Ok(bytes) = std::fs::read(&sidecar)
            && let Ok(mut saved) = serde_json::from_slice::<Value>(&bytes)
            && let Some(chapters) = saved["chapters"].as_array()
        {
            let filtered: Vec<Value> = chapters
                .iter()
                .filter(|c| c["url"].as_str() != Some(url))
                .cloned()
                .collect();
            if filtered.len() != chapters.len() {
                saved["chapters"] = Value::Array(filtered);
                let _ = std::fs::write(sidecar, saved.to_string());
            }
        }
    }
}

pub fn delete(source: &Source, title: &str, chapter: &Value) {
    if let Some(dir) = series_dir(source, title) {
        delete_in(&dir, chapter);
    }
    DISK_GEN.fetch_add(1, Ordering::Relaxed);
}

/// Removes a chapter's download after it's marked read, when the settings say to, plus the
/// chosen number of chapters before it, unless they're bookmarked or in an excluded category.
pub fn remove_after_read(
    source: &Source,
    manga: &Value,
    chapter: &Value,
    store: &crate::store::Store,
) {
    let prefs = store.prefs();
    if !prefs.remove_after_read {
        return;
    }
    let Some(series) = store.get(&source.id, manga["url"].as_str().unwrap_or_default()) else {
        return;
    };
    let title = series.download_title();
    let idx = series
        .chapters
        .iter()
        .position(|c| c["url"] == chapter["url"])
        .unwrap_or(usize::MAX);
    // The just-read chapter and the ones before it in the list, newest first.
    for c in series
        .chapters
        .iter()
        .skip(idx)
        .take(1 + prefs.remove_after_read_offset.max(0) as usize)
    {
        let url = c["url"].as_str().unwrap_or_default();
        if !prefs.remove_bookmarked && series.bookmarks.contains(url) {
            continue;
        }
        if prefs
            .remove_exclude_categories
            .iter()
            .any(|&c| crate::store::in_category(&series.categories, c))
        {
            continue;
        }
        delete(source, title, c);
    }
}

/// A series with chapters on disk, as found by `scan`.
pub struct Found {
    /// The series folder
    pub dir: PathBuf,
    pub source_dir: String,
    pub title: String,
    pub names: HashSet<String>,
    /// The series details and chapters saved beside the files when they were downloaded.
    pub saved: Value,
}

/// Every series in the downloads folder that has a finished chapter, by title.
pub fn scan() -> Vec<Found> {
    let Some(root) = dir() else { return vec![] };
    let subdirs = |p: &Path| -> Vec<PathBuf> {
        std::fs::read_dir(p)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect()
    };
    let name = |p: &Path| {
        p.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_string()
    };
    let mut found: Vec<Found> = subdirs(&root)
        .into_iter()
        .flat_map(|source| {
            subdirs(&source)
                .into_iter()
                .map(move |series| (source.clone(), series))
        })
        .filter_map(|(source, series)| {
            let names = chapter_names(&series);
            let saved: Value = std::fs::read(series.join(SIDECAR))
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or_default();
            (!names.is_empty()).then(|| Found {
                dir: series.clone(),
                source_dir: name(&source),
                title: saved["manga"]["title"]
                    .as_str()
                    .map_or_else(|| name(&series), str::to_string),
                names,
                saved,
            })
        })
        .collect();
    found.sort_by_key(|f| f.title.to_lowercase());
    found
}

/// Keeps the series' details and its downloaded chapters next to the files, so they can be browsed without the extension.
fn remember(job: &Job) {
    let Some(dir) = series_dir(&job.source, &job.title) else {
        return;
    };
    let path = dir.join(SIDECAR);
    let mut saved: Value = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_else(|| json!({}));
    saved["manga"] = job.manga.clone();
    let chapters = saved["chapters"].as_array().cloned().unwrap_or_default();
    let mut chapters: Vec<Value> = chapters
        .into_iter()
        .filter(|c| c["url"] != job.chapter["url"])
        .collect();
    chapters.push(job.chapter.clone());
    saved["chapters"] = Value::Array(chapters);
    let _ = std::fs::write(path, saved.to_string());
}

/// Clears the unpacked archives left by the last run.
pub fn clear_scratch() {
    let _ = std::fs::remove_dir_all(extract_root());
}

#[derive(Clone)]
pub struct Job {
    pub source: Source,
    pub title: String,
    pub manga: Value,
    pub chapter: Value,
}

impl Job {
    pub fn url(&self) -> String {
        self.chapter["url"].as_str().unwrap_or_default().to_string()
    }
}

#[derive(Clone, PartialEq)]
pub enum State {
    Queued,
    /// Pages done out of the total.
    Running(usize, usize),
    Failed(String),
}

/// A chapter being downloaded.
struct Running {
    url: String,
    source: String,
    folder: Option<PathBuf>,
    /// Some of its pages are still waiting for a slot
    starting: bool,
}

/// Runs at most one chapter per source at a time, and up to `limit` distinct sources at once.
fn can_start(running: &[Running], source: &str, limit: usize) -> bool {
    let sources: HashSet<&str> = running.iter().map(|r| r.source.as_str()).collect();
    !sources.contains(source) && sources.len() < limit
}

/// The download queue. Runs at most one chapter per source at a time, and up to the configured source limit concurrently.
/// Each source has its own page slots. The speed limit, when set, paces the pages.
pub struct Downloads {
    /// Held here so the position survives the reader covering this screen
    scroll: gpui::ScrollHandle,
    pub queue: VecDeque<Job>,
    pub states: HashMap<String, State>,
    pub completed_gen: u64,
    pub last_completed: Option<(String, String, String)>,
    /// These sit at the front of the queue
    running: Vec<Running>,
    slots: HashMap<String, (usize, Arc<Semaphore>)>,
    /// Saved queue entries waiting for their extension source to finish loading.
    pending_restore: Vec<PersistedJob>,
    /// Holds the queue: `next` won't start another chapter until resumed. The ones in flight finish.
    paused: bool,
    /// Running chapters that were cancelled.
    cancelled: HashSet<String>,
}

/// KiB per second to download, or 0 for no limit.
static SPEED: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

pub fn set_speed(limit: i64) {
    SPEED.store(limit, std::sync::atomic::Ordering::Relaxed);
}

struct Shared(Entity<Downloads>);
impl Global for Shared {}

pub fn init(cx: &mut App) {
    clear_scratch();
    let entity = cx.new(|_| Downloads {
        scroll: Default::default(),
        queue: VecDeque::new(),
        states: HashMap::new(),
        completed_gen: 0,
        last_completed: None,
        running: vec![],
        slots: HashMap::new(),
        pending_restore: Vec::new(),
        paused: false,
        cancelled: HashSet::new(),
    });
    cx.set_global(Shared(entity));
}

pub fn get(cx: &App) -> Entity<Downloads> {
    cx.global::<Shared>().0.clone()
}

impl Downloads {
    pub fn touches_series(&self, source_id: &str, title: &str) -> bool {
        self.queue
            .iter()
            .any(|j| j.source.id == source_id && j.title == title)
    }

    /// Loads the saved download queue from disk; jobs resume as their sources finish loading.
    pub fn load_saved(&mut self) {
        let Some(path) = QUEUE_PATH.read().unwrap().clone() else {
            return;
        };
        let saved = load_queue_from(&path);
        self.paused = saved.paused;
        self.pending_restore = saved.jobs;
    }

    /// Rehydrates persisted jobs whose sources are now available.
    pub fn restore_for_sources(&mut self, sources: &[Source], cx: &mut Context<Self>) {
        if self.pending_restore.is_empty() {
            return;
        }
        let by_id: HashMap<&str, &Source> = sources
            .iter()
            .filter(|s| s.installed)
            .map(|s| (s.id.as_str(), s))
            .collect();
        let mut remaining = Vec::new();
        let mut restored = false;
        for entry in std::mem::take(&mut self.pending_restore) {
            if let Some(source) = by_id.get(entry.source_id.as_str()) {
                let url = entry.chapter["url"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
                if !url.is_empty() && !self.queue.iter().any(|j| j.url() == url) {
                    let state = match entry.failed {
                        Some(msg) => State::Failed(msg),
                        None => State::Queued,
                    };
                    self.states.insert(url, state);
                    self.queue.push_back(Job {
                        source: (*source).clone(),
                        title: entry.title,
                        manga: entry.manga,
                        chapter: entry.chapter,
                    });
                    restored = true;
                }
            } else {
                remaining.push(entry);
            }
        }
        self.pending_restore = remaining;
        if restored {
            self.persist();
            cx.notify();
            self.next(cx);
        }
    }

    fn persist(&self) {
        let Some(path) = QUEUE_PATH.read().unwrap().clone() else {
            return;
        };
        let mut jobs: Vec<PersistedJob> = self
            .queue
            .iter()
            .filter_map(|job| {
                let url = job.url();
                if self.cancelled.contains(&url) {
                    return None;
                }
                let failed = match self.states.get(&url) {
                    Some(State::Failed(msg)) => Some(msg.clone()),
                    _ => None,
                };
                Some(PersistedJob {
                    source_id: job.source.id.clone(),
                    title: job.title.clone(),
                    manga: job.manga.clone(),
                    chapter: job.chapter.clone(),
                    failed,
                })
            })
            .collect();
        jobs.extend(self.pending_restore.iter().cloned());
        save_queue_to(
            &path,
            &PersistedQueue {
                paused: self.paused,
                jobs,
            },
        );
    }

    /// Applies the legacy slot count as a source limit fallback.
    pub fn set_slots(&mut self, slots: u32, cx: &mut Context<Self>) {
        let clamped = slots.clamp(1, 5);
        SOURCES.store(clamped, Ordering::Relaxed);
        cx.notify();
        self.next(cx);
    }

    pub fn enqueue(&mut self, jobs: Vec<Job>, cx: &mut Context<Self>) {
        let mut waiting: HashSet<String> = self.queue.iter().map(Job::url).collect();
        for job in jobs {
            let url = job.url();
            if !waiting.insert(url.clone()) {
                continue;
            }
            self.states.insert(url, State::Queued);
            self.queue.push_back(job);
        }
        self.persist();
        cx.notify();
        self.next(cx);
    }

    pub fn cancel(&mut self, url: &str, cx: &mut Context<Self>) {
        if let Some(i) = self.queue.iter().position(|j| j.url() == url) {
            if self.running.iter().any(|r| r.url == url) {
                self.cancelled.insert(url.to_string());
            } else {
                self.queue.remove(i);
            }
        }
        self.states.remove(url);
        self.persist();
        cx.notify();
    }

    pub fn cancel_all(&mut self, cx: &mut Context<Self>) {
        self.pending_restore.clear();
        let urls: Vec<String> = self.queue.iter().map(Job::url).collect();
        for url in urls {
            self.cancel(&url, cx);
        }
        self.persist();
    }

    /// Puts a queued chapter next in line, after the ones already downloading.
    pub fn move_to_top(&mut self, url: &str, cx: &mut Context<Self>) {
        if self.running.iter().any(|r| r.url == url) {
            return;
        }
        if let Some(i) = self.queue.iter().position(|j| j.url() == url) {
            let at = self
                .queue
                .iter()
                .filter(|j| {
                    let u = j.url();
                    self.running.iter().any(|r| r.url == u)
                })
                .count();
            if i <= at {
                return;
            }
            let job = self.queue.remove(i).unwrap();
            self.queue.insert(at, job);
            self.persist();
            cx.notify();
        }
    }

    /// Puts a queued chapter at the back of the queue.
    pub fn move_to_bottom(&mut self, url: &str, cx: &mut Context<Self>) {
        if self.running.iter().any(|r| r.url == url) {
            return;
        }
        if let Some(i) = self.queue.iter().position(|j| j.url() == url) {
            let job = self.queue.remove(i).unwrap();
            self.queue.push_back(job);
            self.persist();
            cx.notify();
        }
    }

    /// Stops the queue from starting new chapters; the ones already downloading finish.
    pub fn pause(&mut self, cx: &mut Context<Self>) {
        self.paused = true;
        self.persist();
        cx.notify();
    }

    pub fn resume(&mut self, cx: &mut Context<Self>) {
        self.paused = false;
        self.persist();
        cx.notify();
        self.next(cx);
    }

    /// Puts failed chapters back in line.
    pub fn retry(&mut self, cx: &mut Context<Self>) {
        for job in &self.queue {
            if matches!(self.states.get(&job.url()), Some(State::Failed(_))) {
                self.states.insert(job.url(), State::Queued);
            }
        }
        self.persist();
        cx.notify();
        self.next(cx);
    }

    /// The first waiting chapter that may start now: sequential per source, up to the source limit.
    fn ready(&self) -> Option<(usize, Running)> {
        if self.paused {
            return None;
        }
        let limit = SOURCES.load(Ordering::Relaxed) as usize;
        let active_sources: HashSet<&str> =
            self.running.iter().map(|r| r.source.as_str()).collect();
        if active_sources.len() >= limit {
            return None;
        }
        let offset = self.running.len();
        let items: Vec<(String, String)> = self
            .queue
            .iter()
            .skip(offset)
            .map(|j| (j.url(), j.source.id.clone()))
            .collect();
        let rel = pick_next_index_by_source(
            &items,
            |url| self.states.get(url) == Some(&State::Queued),
            &active_sources,
        )?;
        let i = offset + rel;
        let job = &self.queue[i];
        let url = job.url();
        if !can_start(&self.running, &job.source.id, limit) {
            return None;
        }
        // Two chapters with one name would mix their pages
        let folder =
            series_dir(&job.source, &job.title).map(|d| d.join(chapter_name(&job.chapter)));
        (!self.running.iter().any(|r| r.folder == folder)).then(|| {
            (
                i,
                Running {
                    url,
                    source: job.source.id.clone(),
                    folder,
                    starting: true,
                },
            )
        })
    }

    pub fn next(&mut self, cx: &mut Context<Self>) {
        while let Some((i, running)) = self.ready() {
            self.start(i, running, cx);
        }
    }

    fn start(&mut self, i: usize, running: Running, cx: &mut Context<Self>) {
        let Some(job) = self.queue.remove(i) else {
            return;
        };
        self.states.insert(job.url(), State::Running(0, 0));
        self.queue.insert(self.running.len(), job.clone());
        self.running.push(running);
        let limit = PAGES.load(Ordering::Relaxed) as usize;
        let slots = self
            .slots
            .entry(job.source.id.clone())
            .or_insert_with(|| (limit, Arc::new(Semaphore::new(limit))));
        // A changed limit applies from the next chapter
        if slots.0 != limit {
            *slots = (limit, Arc::new(Semaphore::new(limit)));
        }
        let slots = slots.1.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let url = job.url();
            let result = download(&job, &slots, &this, cx).await;
            let _ = this.update(cx, |this, cx| {
                this.running.retain(|r| r.url != url);
                let cancelled = this.cancelled.remove(&url);
                match result {
                    Ok(()) => {
                        this.queue.retain(|j| j.url() != url);
                        this.states.remove(&url);
                        this.completed_gen += 1;
                        DISK_GEN.fetch_add(1, Ordering::Relaxed);
                        this.last_completed = Some((
                            job.source.id.clone(),
                            job.title.clone(),
                            chapter_name(&job.chapter),
                        ));
                    }
                    Err(_) if cancelled => {
                        this.queue.retain(|j| j.url() != url);
                        delete(&job.source, &job.title, &job.chapter);
                    }
                    Err(e) => {
                        this.states.insert(url, State::Failed(e));
                    }
                }
                this.persist();
                cx.notify();
                this.next(cx);
            });
        })
        .detach();
    }
}

/// Runs each page once it gets a slot, until one fails.
async fn in_slots<F: Future<Output = Result<(), String>>>(
    slots: &Arc<Semaphore>,
    pages: impl Iterator<Item = F>,
    stop: impl Fn() -> bool,
    started: impl FnOnce(),
) -> Result<(), String> {
    let mut active = FuturesUnordered::new();
    let mut result = Ok(());
    'pages: for page in pages {
        let mut slot = std::pin::pin!(slots.acquire_arc());
        let slot = loop {
            if active.is_empty() {
                break slot.await;
            }
            match futures::future::select(slot.as_mut(), active.next()).await {
                Either::Left((slot, _)) => break slot,
                Either::Right((Some(Err(e)), _)) => {
                    result = Err(e);
                    break 'pages;
                }
                Either::Right(_) => {}
            }
        };
        if stop() {
            break;
        }
        active.push(async move {
            let _slot = slot;
            page.await
        });
    }
    started();
    loop {
        // The other pages would each open the check again
        if result.as_ref().is_err_and(|e| e == crate::CHECK_CLOSED) {
            return result;
        }
        match active.next().await {
            Some(page) => result = result.and(page),
            None => return result,
        }
    }
}

async fn save_page(
    job: &Job,
    page: &Value,
    tmp: &Path,
    stem: &str,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    let bytes = match crate::page_cache::get(&page.to_string()) {
        Some(bytes) => bytes,
        None => {
            let path = job
                .source
                .call(cx, "download", json!({ "page": page }))
                .await?;
            let path = PathBuf::from(path.as_str().ok_or("no file from host")?);
            // Pages from the local folder are the user's files; leave them where they are.
            let ephemeral = job.source.id != crate::local::ID;
            cx.background_executor()
                .spawn(async move {
                    let bytes = std::fs::read(&path).map_err(|e| e.to_string());
                    if ephemeral {
                        let _ = std::fs::remove_file(&path);
                    }
                    bytes
                })
                .await?
        }
    };
    let limit = SPEED.load(std::sync::atomic::Ordering::Relaxed);
    if limit > 0 {
        cx.background_executor()
            .timer(std::time::Duration::from_secs_f64(
                bytes.len() as f64 / (limit as f64 * 1024.0),
            ))
            .await;
    }
    let ext = image::guess_format(&bytes)
        .ok()
        .and_then(|f| f.extensions_str().first().copied())
        .ok_or("A page isn't an image")?;
    let file = tmp.join(format!("{stem}.{ext}"));
    cx.background_executor()
        .spawn(async move { std::fs::write(file, bytes) })
        .await
        .map_err(|e| e.to_string())
}

async fn download(
    job: &Job,
    slots: &Arc<Semaphore>,
    this: &gpui::WeakEntity<Downloads>,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    let dir = series_dir(&job.source, &job.title).ok_or("No downloads folder")?;
    let name = chapter_name(&job.chapter);
    let done = dir.join(&name);
    if done.is_dir() || downloaded_in(&dir).has(&job.chapter) {
        return Ok(());
    }
    let tmp = dir.join(format!("{name}{TMP}"));
    std::fs::create_dir_all(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    let pages = job
        .source
        .call(cx, "pages", json!({ "chapter": job.chapter }))
        .await?;
    let pages = pages.as_array().cloned().unwrap_or_default();
    if pages.is_empty() {
        return Err("This chapter has no pages".into());
    }
    let digits = pages.len().to_string().len().max(3);
    let url = job.url();
    // A retry keeps the pages it already has.
    let have: HashSet<String> = std::fs::read_dir(&tmp)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some(e.path().file_stem()?.to_str()?.to_string()))
        .collect();
    let total = pages.len();
    let missing: Vec<(String, Value)> = pages
        .into_iter()
        .enumerate()
        .map(|(i, page)| (format!("{:0digits$}", i + 1), page))
        .filter(|(stem, _)| !have.contains(stem))
        .collect();
    let done_pages = std::cell::Cell::new(total - missing.len());
    let app = cx.clone();
    let cancelled = || {
        this.read_with(&app, |d, _| d.cancelled.contains(&url))
            .unwrap_or(true)
    };
    let jobs = missing.into_iter().map(|(stem, page)| {
        let (mut cx, tmp, url, done_pages, cancelled) =
            (app.clone(), &tmp, &url, &done_pages, &cancelled);
        async move {
            save_page(job, &page, tmp, &stem, &mut cx).await?;
            done_pages.set(done_pages.get() + 1);
            if !cancelled() {
                let _ = this.update(&mut cx, |d, cx| {
                    d.states
                        .insert(url.clone(), State::Running(done_pages.get(), total));
                    cx.notify();
                });
            }
            Ok(())
        }
    });
    let started = || {
        let _ = this.update(&mut app.clone(), |d, cx| {
            if let Some(r) = d.running.iter_mut().find(|r| r.url == url) {
                r.starting = false;
            }
            d.next(cx);
        });
    };
    in_slots(slots, jobs, cancelled, started).await?;
    if cancelled() {
        return Err("Cancelled".into());
    }
    if CBZ.load(Ordering::Relaxed) {
        let (part, archive) = (
            dir.join(format!("{name}.cbz.part")),
            dir.join(format!("{name}.cbz")),
        );
        let tmp_clone = tmp.clone();
        cx.background_executor()
            .spawn(async move {
                pack(&tmp_clone, &part)?;
                std::fs::rename(&part, &archive).map_err(|e| e.to_string())?;
                let _ = std::fs::remove_dir_all(&tmp_clone);
                Ok::<_, String>(())
            })
            .await?;
    } else {
        std::fs::rename(&tmp, &done).map_err(|e| e.to_string())?;
    }
    remember(job);
    Ok(())
}

/// Downloads a single chapter outside the GPUI app loop using a caller-supplied host RPC closure.
pub(crate) async fn download_headless<F, Fut>(
    job: &Job,
    should_stop: impl Fn() -> bool,
    mut call: F,
) -> Result<(), String>
where
    F: FnMut(&'static str, Value) -> Fut,
    Fut: std::future::Future<Output = Result<Value, String>>,
{
    let dir = series_dir(&job.source, &job.title).ok_or("No downloads folder")?;
    let name = chapter_name(&job.chapter);
    let done = dir.join(&name);
    if done.is_dir() || downloaded_in(&dir).has(&job.chapter) {
        return Ok(());
    }
    let tmp = dir.join(format!("{name}{TMP}"));
    std::fs::create_dir_all(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    let pages = call("pages", json!({ "chapter": job.chapter })).await?;
    let pages = pages.as_array().cloned().unwrap_or_default();
    if pages.is_empty() {
        return Err("This chapter has no pages".into());
    }
    let digits = pages.len().to_string().len().max(3);
    for (i, page) in pages.iter().enumerate() {
        if should_stop() {
            delete(&job.source, &job.title, &job.chapter);
            return Err("Stopped".into());
        }
        let stem = format!("{:0digits$}", i + 1);
        let have = std::fs::read_dir(&tmp)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .any(|e| e.path().file_stem().is_some_and(|s| s == stem.as_str()));
        if !have {
            let bytes = match crate::page_cache::get(&page.to_string()) {
                Some(bytes) => bytes,
                None => {
                    let path = call("download", json!({ "page": page })).await?;
                    let path = PathBuf::from(path.as_str().ok_or("no file from host")?);
                    let ephemeral = job.source.id != crate::local::ID;
                    let bytes = std::fs::read(&path).map_err(|e| e.to_string());
                    if ephemeral {
                        let _ = std::fs::remove_file(&path);
                    }
                    bytes?
                }
            };
            let limit = SPEED.load(std::sync::atomic::Ordering::Relaxed);
            if limit > 0 {
                std::thread::sleep(std::time::Duration::from_secs_f64(
                    bytes.len() as f64 / (limit as f64 * 1024.0),
                ));
            }
            let ext = image::guess_format(&bytes)
                .ok()
                .and_then(|f| f.extensions_str().first().copied())
                .ok_or("A page isn't an image")?;
            std::fs::write(tmp.join(format!("{stem}.{ext}")), bytes).map_err(|e| e.to_string())?;
        }
    }
    if should_stop() {
        delete(&job.source, &job.title, &job.chapter);
        return Err("Stopped".into());
    }
    if CBZ.load(Ordering::Relaxed) {
        let (part, archive) = (
            dir.join(format!("{name}.cbz.part")),
            dir.join(format!("{name}.cbz")),
        );
        pack(&tmp, &part)?;
        std::fs::rename(&part, &archive).map_err(|e| e.to_string())?;
        let _ = std::fs::remove_dir_all(&tmp);
    } else {
        std::fs::rename(&tmp, &done).map_err(|e| e.to_string())?;
    }
    remember(job);
    Ok(())
}

impl gpui::Render for Downloads {
    fn render(&mut self, _: &mut gpui::Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        use crate::{heading, u};
        use gpui::{
            InteractiveElement, ParentElement, StatefulInteractiveElement, Styled, div,
            prelude::FluentBuilder, relative, rgb,
        };
        let failed = self
            .states
            .values()
            .filter(|s| matches!(s, State::Failed(_)))
            .count();
        let note = match (self.queue.len(), failed) {
            (0, _) => "nothing queued".to_string(),
            (n, 0) if self.paused => format!("{n} in queue · paused"),
            (n, 0) => format!("{n} in queue"),
            (n, f) if self.paused => format!("{n} in queue · {f} failed · paused"),
            (n, f) => format!("{n} in queue · {f} failed"),
        };
        let button = |id: &'static str, label: &'static str| {
            let touch = crate::density().is_touch();
            let icon_only = touch && label.chars().count() == 1;
            div()
                .id(id)
                .when(icon_only, |d| {
                    d.size(u(40.)).rounded_full().text_size(u(15.))
                })
                .when(touch && !icon_only, |d| {
                    d.h(u(40.))
                        .min_w(u(40.))
                        .px(u(16.))
                        .rounded_full()
                        .text_size(u(13.))
                })
                .when(!touch, |d| {
                    d.h(u(32.)).px(u(14.)).rounded(u(16.)).text_size(u(13.))
                })
                .border_1()
                .border_color(rgb(crate::theme().outline))
                .flex()
                .items_center()
                .justify_center()
                .text_color(rgb(crate::theme().on_surface_variant))
                .cursor_pointer()
                .hover(|s| {
                    s.bg(rgb(crate::theme().surface_container_highest))
                        .text_color(rgb(crate::theme().on_surface))
                })
                .child(label)
        };
        let rows = self.queue.iter().enumerate().map(|(i, job)| {
            let url = job.url();
            let (text, fraction, color) = match self.states.get(&url) {
                // Cancelled, with its last pages still coming in
                None => ("Stopping".to_string(), 0., crate::theme().on_surface_faint),
                Some(State::Queued) => ("Waiting".to_string(), 0., crate::theme().on_surface_faint),
                Some(State::Running(d, n)) => (
                    format!("{d} of {n} pages"),
                    *d as f32 / (*n).max(1) as f32,
                    crate::theme().on_surface_variant,
                ),
                Some(State::Failed(e)) => (e.clone(), 0., crate::theme().warning),
            };
            div()
                .py(u(12.))
                .flex()
                .items_center()
                .gap_4()
                .border_b_1()
                .border_color(rgb(crate::theme().outline_variant))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(u(6.))
                        .child(
                            div()
                                .flex()
                                .items_baseline()
                                .gap_3()
                                .child(
                                    div()
                                        .flex_none()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .child(job.title.clone()),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(rgb(crate::theme().on_surface_variant))
                                        .child(
                                            job.chapter["name"]
                                                .as_str()
                                                .unwrap_or("Chapter")
                                                .to_string(),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .h(u(3.))
                                .rounded(u(2.))
                                .bg(rgb(crate::theme().outline))
                                .child(
                                    div()
                                        .h_full()
                                        .rounded(u(2.))
                                        .w(relative(fraction))
                                        .bg(rgb(crate::theme().primary)),
                                ),
                        )
                        .child(
                            div()
                                .truncate()
                                .font_family(crate::fonts::mono())
                                .text_size(u(11.))
                                .text_color(rgb(color))
                                .child(text),
                        ),
                )
                .child({
                    let u = url.clone();
                    button("top", "↑")
                        .id(("top", i))
                        .on_click(cx.listener(move |this, _, _, cx| this.move_to_top(&u, cx)))
                })
                .child({
                    let u = url.clone();
                    button("bottom", "↓")
                        .id(("bottom", i))
                        .on_click(cx.listener(move |this, _, _, cx| this.move_to_bottom(&u, cx)))
                })
                .child(
                    button("cancel", "Cancel")
                        .id(("cancel", i))
                        .on_click(cx.listener(move |this, _, _, cx| this.cancel(&url, cx))),
                )
        });
        let empty = self.queue.is_empty();
        div()
            .relative()
            .size_full()
            .child(
                div()
                    .id("downloads")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .px(u(40.))
                    .pt(u(32.))
                    .pb(u(40.))
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .gap_3()
                            .child(div().flex_1().child(heading("Downloads", note)))
                            .when(failed > 0, |d| d.child(button("retry", "Retry failed").on_click(cx.listener(|this, _, _, cx| this.retry(cx)))))
                            .when(!empty, |d| d.child(button("pause", if self.paused { "Resume" } else { "Pause" }).on_click(cx.listener(|this, _, _, cx| {
                                if this.paused { this.resume(cx) } else { this.pause(cx) }
                            }))))
                            .when(!empty, |d| d.child(button("cancel-all", "Cancel all").on_click(cx.listener(|this, _, _, cx| this.cancel_all(cx)))))
                            .child(button("open-folder", "Open folder").on_click(|_, _, cx| {
                                if let Some(dir) = dir() {
                                    let _ = std::fs::create_dir_all(&dir);
                                    cx.open_with_system(&dir);
                                }
                            })),
                    )
                    .child(div().pt(u(20.)).children(rows))
                    .when(empty, |d| {
                        d.child(div().pt(u(8.)).text_color(rgb(crate::theme().on_surface_variant)).child("Download chapters from a series' page: right-click a chapter, or use Download unread. They're kept in Mihon's folder layout."))
                    }),
            )
            .child(crate::scrollbar::vertical(
                "downloads-sb",
                crate::scrollbar::ScrollTarget::Handle(self.scroll.clone()),
                gpui::px(0.),
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_match_mihons() {
        assert_eq!(
            valid_name(" ..Re:Zero? / Part 2.. ", 240),
            "Re_Zero_ _ Part 2"
        );
        assert_eq!(valid_name("...", 240), "(invalid)");
        assert_eq!(valid_name("ééé", 4), "éé");
        assert_eq!(
            chapter_name(&json!({ "name": "Ch. 1", "scanlator": "Team" })),
            "Team_Ch. 1"
        );
        assert_eq!(
            chapter_name(&json!({ "name": "Ch. 1", "scanlator": "" })),
            "Ch. 1"
        );
        assert_eq!(chapter_name(&json!({ "name": " " })), "Chapter");
    }

    #[test]
    fn chapter_hash_appends_suffix_and_matches_both_variants() {
        let ch = json!({ "name": "Ch. 1", "url": "/chapter/abc" });
        let plain = chapter_name_plain(&ch);
        let hashed = chapter_name_hashed(&ch);
        assert_eq!(plain, "Ch. 1");
        assert_eq!(hashed.len(), plain.len() + 7);
        assert!(hashed.starts_with("Ch. 1_"));
        assert!(
            hashed[plain.len() + 1..]
                .chars()
                .all(|c| c.is_ascii_hexdigit())
        );

        let no_url = json!({ "name": "Ch. 2" });
        assert_eq!(chapter_name_hashed(&no_url), "Ch. 2");

        let plain_set = Downloaded::from_names(HashSet::from([plain.clone()]));
        let hashed_set = Downloaded::from_names(HashSet::from([hashed.clone()]));
        assert!(has_chapter(&plain_set, &ch));
        assert!(has_chapter(&hashed_set, &ch));
        assert_eq!(matching_name(&hashed_set.names, &ch), Some(hashed));
    }

    #[test]
    fn downloaded_matches_by_sidecar_url_when_scanlator_changes() {
        let root = std::env::temp_dir().join(format!("nano-sidecar-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();

        let cbz = root.join("1r0n, 149S_Vol. 1.cbz");
        std::fs::write(&cbz, b"dummy").unwrap();
        let saved = json!({
            "manga": { "title": "Goodnight Punpun" },
            "chapters": [
                { "url": "/torrent/1575006/1/vol-1", "name": "Vol. 1", "scanlator": "1r0n, 149S" }
            ]
        });
        std::fs::write(root.join(SIDECAR), saved.to_string()).unwrap();

        let dl = downloaded_in(&root);
        assert_eq!(dl.len(), 1);
        let refreshed = json!({ "url": "/torrent/1575006/1/vol-1", "name": "Vol. 1", "scanlator": "1r0n, 134S" });
        let stable =
            json!({ "url": "/torrent/1575006/1/vol-1", "name": "Vol. 1", "scanlator": "1r0n" });
        let other =
            json!({ "url": "/torrent/1575006/2/vol-2", "name": "Vol. 2", "scanlator": "1r0n" });
        assert!(dl.has(&refreshed));
        assert!(dl.has(&stable));
        assert!(!dl.has(&other));
        assert_eq!(
            dl.matching(&refreshed).as_deref(),
            Some("1r0n, 149S_Vol. 1")
        );

        delete_in(&root, &refreshed);
        assert!(!cbz.exists());
        let after: Value =
            serde_json::from_slice(&std::fs::read(root.join(SIDECAR)).unwrap()).unwrap();
        assert_eq!(after["chapters"].as_array().unwrap().len(), 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn per_source_scheduler_runs_one_chapter_per_source() {
        let items = vec![
            ("u1".to_string(), "srcA".to_string()),
            ("u2".to_string(), "srcA".to_string()),
            ("u3".to_string(), "srcB".to_string()),
        ];
        let mut states = HashMap::from([
            ("u1", State::Queued),
            ("u2", State::Queued),
            ("u3", State::Queued),
        ]);
        let mut active: HashSet<&str> = HashSet::new();

        let first =
            pick_next_index_by_source(&items, |u| states.get(u) == Some(&State::Queued), &active);
        assert_eq!(first, Some(0));
        states.insert("u1", State::Running(0, 0));
        active.insert("srcA");

        let second =
            pick_next_index_by_source(&items, |u| states.get(u) == Some(&State::Queued), &active);
        assert_eq!(second, Some(2));
        states.insert("u3", State::Running(0, 0));
        active.insert("srcB");

        let third =
            pick_next_index_by_source(&items, |u| states.get(u) == Some(&State::Queued), &active);
        assert_eq!(third, None);

        active.remove("srcA");
        let fourth =
            pick_next_index_by_source(&items, |u| states.get(u) == Some(&State::Queued), &active);
        assert_eq!(fourth, Some(1));
    }

    #[test]
    fn persisted_queue_round_trips_and_clears_when_empty() {
        let path =
            std::env::temp_dir().join(format!("nano-queue-test-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let queue = PersistedQueue {
            paused: false,
            jobs: vec![
                PersistedJob {
                    source_id: "srcA".into(),
                    title: "Series".into(),
                    manga: json!({ "url": "/s", "title": "Series" }),
                    chapter: json!({ "url": "/c1", "name": "Ch. 1" }),
                    failed: None,
                },
                PersistedJob {
                    source_id: "srcA".into(),
                    title: "Series".into(),
                    manga: json!({ "url": "/s", "title": "Series" }),
                    chapter: json!({ "url": "/c2", "name": "Ch. 2" }),
                    failed: Some("boom".into()),
                },
            ],
        };
        save_queue_to(&path, &queue);
        assert_eq!(load_queue_from(&path), queue);

        save_queue_to(&path, &PersistedQueue::default());
        assert!(!path.exists());
    }

    #[test]
    fn a_source_runs_one_chapter_at_a_time_up_to_source_limit() {
        let run = |source: &str, starting| Running {
            url: String::new(),
            source: source.into(),
            folder: None,
            starting,
        };
        assert!(can_start(&[], "a", 1));
        assert!(!can_start(&[run("a", true)], "a", 5));
        assert!(!can_start(&[run("a", false)], "a", 5));
        assert!(can_start(&[run("a", true)], "b", 2));
        assert!(!can_start(&[run("a", false)], "b", 1));
        let many: Vec<Running> = (0..50).map(|i| run(&i.to_string(), true)).collect();
        assert!(can_start(&many, "a", sources_limit(Some(0)) as usize));
        assert!(!can_start(&many, "a", sources_limit(None) as usize));
    }

    /// Lets the other pages run.
    async fn turn() {
        let mut waited = false;
        futures::future::poll_fn(|cx| {
            if std::mem::replace(&mut waited, true) {
                return std::task::Poll::Ready(());
            }
            cx.waker().wake_by_ref();
            std::task::Poll::Pending
        })
        .await
    }

    /// Gives the result, pages finished and most at once.
    fn run_pages(
        slots: usize,
        pages: Vec<Result<(), String>>,
        stop_after: usize,
    ) -> (Result<(), String>, usize, usize) {
        use std::cell::Cell;
        let (now, most, done, started) =
            (Cell::new(0), Cell::new(0), Cell::new(0), Cell::new(false));
        let jobs = pages.into_iter().map(|result| {
            let (now, most, done) = (&now, &most, &done);
            async move {
                now.set(now.get() + 1);
                most.set(most.get().max(now.get()));
                if result.is_ok() {
                    for _ in 0..3 {
                        turn().await;
                    }
                }
                now.set(now.get() - 1);
                done.set(done.get() + result.is_ok() as usize);
                result
            }
        });
        let slots = Arc::new(Semaphore::new(slots));
        let result = futures::executor::block_on(in_slots(
            &slots,
            jobs,
            || done.get() >= stop_after,
            || started.set(true),
        ));
        assert!(started.get());
        (result, done.get(), most.get())
    }

    #[test]
    fn pages_share_the_slots() {
        assert_eq!(run_pages(5, vec![Ok(()); 12], 99), (Ok(()), 12, 5));
        assert_eq!(run_pages(1, vec![Ok(()); 4], 99), (Ok(()), 4, 1));
        assert_eq!(run_pages(5, vec![], 99), (Ok(()), 0, 0));
    }

    #[test]
    fn a_failure_or_cancel_stops_new_pages() {
        let mut pages = vec![Ok(()); 20];
        pages[1] = Err("HTTP error 404".to_string());
        // Pages already coming in still finish
        let (result, done, _) = run_pages(3, pages.clone(), 99);
        assert_eq!(result, Err("HTTP error 404".to_string()));
        assert!((1..=3).contains(&done), "{done}");
        // A closed check drops them, so it doesn't open again
        pages[1] = Err(crate::CHECK_CLOSED.to_string());
        assert_eq!(
            run_pages(3, pages, 99),
            (Err(crate::CHECK_CLOSED.to_string()), 0, 2)
        );
        let (result, done, _) = run_pages(3, vec![Ok(()); 20], 4);
        assert!(result.is_ok() && (4..=7).contains(&done), "{done}");
    }

    #[test]
    fn archive_round_trips() {
        let root = std::env::temp_dir().join(format!("nano-test-{}", std::process::id()));
        let pages = root.join("pages");
        std::fs::create_dir_all(&pages).unwrap();
        std::fs::write(pages.join("10.jpg"), b"ten").unwrap();
        std::fs::write(pages.join("2.png"), b"two").unwrap();
        let read = |files: Vec<PathBuf>| {
            files
                .iter()
                .map(|p| std::fs::read(p).unwrap())
                .collect::<Vec<_>>()
        };
        assert_eq!(read(images_in(&pages).unwrap()), [b"two", b"ten"]);
        let cbz = root.join("Ch. 1.cbz");
        pack(&pages, &cbz).unwrap();
        assert_eq!(
            chapter_names(&root),
            HashSet::from(["Ch. 1".to_string(), "pages".to_string()])
        );
        let out = extract(&cbz).unwrap();
        assert_eq!(read(out), [b"two", b"ten"]);
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(extract_root());
    }
}
