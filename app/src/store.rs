//! What Nano remembers between runs, in one JSON file saved a second after each change.

use gpui::Context;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

mod db;

mod arc_vec {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::sync::Arc;

    pub fn serialize<S: Serializer, T: Serialize>(
        v: &Arc<Vec<T>>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        v.as_slice().serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
        d: D,
    ) -> Result<Arc<Vec<T>>, D::Error> {
        Vec::<T>::deserialize(d).map(Arc::new)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stats {
    pub unread: usize,
    pub unread_chapters: usize,
    pub caught_up: bool,
    pub read_fraction: Option<f32>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Series {
    pub source: String,
    pub source_name: String,
    pub manga: Value,
    pub in_library: bool,
    pub added_at: i64,
    #[serde(with = "arc_vec")]
    pub chapters: Arc<Vec<Value>>,
    pub progress: Option<Progress>,
    /// Hidden scanlators (or languages, on multi-language sources).
    #[serde(default)]
    pub hidden_scanlators: Vec<String>,
    /// Whether the user has customized scanlator filters (otherwise all scanlators show).
    #[serde(default)]
    pub scanlators_chosen: bool,
    #[serde(default)]
    pub sync: Option<crate::sync::Meta>,
    /// Same as `sync`, for the old whole-library file.
    #[serde(default)]
    pub sync1: Option<crate::sync::Meta>,
    /// Chapters marked read (true) or unread (false) by hand, by url. They win over what the progress implies.
    #[serde(default)]
    pub marks: std::collections::BTreeMap<String, bool>,
    /// Bookmarked chapters, by url.
    #[serde(default)]
    pub bookmarks: std::collections::BTreeSet<String>,
    /// Bookmarked pages, apart from the chapter bookmarks above.
    #[serde(default)]
    pub page_bookmarks: Vec<PageBookmark>,
    /// The categories it's in, by their `order`, as Mihon's backup does.
    #[serde(default)]
    pub categories: Vec<i64>,
    /// Tracker entries, as Mihon's backup keeps them.
    #[serde(default)]
    pub tracks: Vec<Track>,
    //
    #[serde(default)]
    pub independent_chapters: bool,
    /// Timestamp of the last explicit history clear, so sync does not resurrect older progress.
    #[serde(default)]
    pub history_cleared_at: i64,
    #[serde(default)]
    pub chapter_progress: std::collections::BTreeMap<String, ChapterProgress>,
    #[serde(default)]
    pub reading_mode: SeriesReadingMode,
    #[serde(default)]
    pub custom_info: Option<CustomSeriesInfo>,
    /// Local filename inside `<data_dir>/custom_covers/` chosen by the user to replace the series cover.
    #[serde(default)]
    pub custom_cover: Option<String>,
    /// Set by zooming in the reader, over the default
    #[serde(default)]
    pub reader_zoom: Option<f32>,
    /// Always or never download new chapters
    #[serde(default)]
    pub auto_download: Option<bool>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
pub struct CustomLink {
    pub label: String,
    pub url: String,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct CustomSeriesInfo {
    pub title: Option<String>,
    pub author: Option<String>,
    pub artist: Option<String>,
    pub description: Option<String>,
    pub genre: Option<Vec<String>>,
    pub status: Option<i64>,
    pub links: Vec<CustomLink>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_artist: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_genre: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_status: Option<i64>,
}

pub fn parse_genre_list(v: &Value) -> Vec<String> {
    let raw: Vec<String> = match v {
        Value::Array(items) => items
            .iter()
            .filter_map(|x| x.as_str())
            .map(str::to_string)
            .collect(),
        Value::String(s) => s.split(',').map(str::to_string).collect(),
        _ => Vec::new(),
    };
    let mut out = Vec::new();
    for item in raw {
        let trimmed = item.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !out
            .iter()
            .any(|existing: &String| existing.eq_ignore_ascii_case(trimmed))
        {
            out.push(trimmed.to_string());
        }
    }
    out
}

pub fn normalize_custom_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("javascript:") || lower.starts_with("data:") || lower.starts_with("file:")
    {
        return None;
    }
    let candidate = if let Some(rest) = lower.strip_prefix("http://") {
        let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
        if host.is_empty() {
            return None;
        }
        trimmed.to_string()
    } else if let Some(rest) = lower.strip_prefix("https://") {
        let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
        if host.is_empty() {
            return None;
        }
        trimmed.to_string()
    } else if trimmed.contains("://") {
        return None;
    } else {
        let host = trimmed.split(['/', '?', '#']).next().unwrap_or_default();
        if !host.contains('.') || host.starts_with('.') || host.ends_with('.') {
            return None;
        }
        format!("https://{trimmed}")
    };
    Some(candidate)
}

pub fn default_link_label(url: &str) -> String {
    let stripped = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    let host = stripped
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default()
        .split(':')
        .next()
        .unwrap_or_default();
    let clean = host
        .strip_prefix("www.")
        .or_else(|| host.strip_prefix("WWW."))
        .unwrap_or(host);
    if clean.is_empty() {
        url.to_string()
    } else {
        clean.to_string()
    }
}

impl CustomSeriesInfo {
    pub fn is_empty(&self) -> bool {
        self.title.is_none()
            && self.author.is_none()
            && self.artist.is_none()
            && self.description.is_none()
            && self.genre.is_none()
            && self.status.is_none()
            && self.links.is_empty()
    }

    pub fn apply_to(&self, manga: &mut Value) {
        if !manga.is_object() {
            *manga = Value::Object(Default::default());
        }
        let Some(obj) = manga.as_object_mut() else {
            return;
        };
        if let Some(title) = &self.title {
            obj.insert("title".into(), Value::String(title.clone()));
        }
        if let Some(author) = &self.author {
            obj.insert("author".into(), Value::String(author.clone()));
        }
        if let Some(artist) = &self.artist {
            obj.insert("artist".into(), Value::String(artist.clone()));
        }
        if let Some(description) = &self.description {
            obj.insert("description".into(), Value::String(description.clone()));
        }
        if let Some(genre) = &self.genre {
            obj.insert("genre".into(), Value::String(genre.join(", ")));
        }
        if let Some(status) = self.status {
            obj.insert("status".into(), Value::Number(status.into()));
        }
    }

    pub fn restore_source(&self, manga: &mut Value) {
        let Some(obj) = manga.as_object_mut() else {
            return;
        };
        if let Some(v) = &self.source_title {
            obj.insert("title".into(), Value::String(v.clone()));
        }
        if let Some(v) = &self.source_author {
            obj.insert("author".into(), Value::String(v.clone()));
        }
        if let Some(v) = &self.source_artist {
            obj.insert("artist".into(), Value::String(v.clone()));
        }
        if let Some(v) = &self.source_description {
            obj.insert("description".into(), Value::String(v.clone()));
        }
        if let Some(v) = &self.source_genre {
            obj.insert("genre".into(), v.clone());
        }
        if let Some(v) = self.source_status {
            obj.insert("status".into(), Value::Number(v.into()));
        }
    }

    fn capture_source_from(&mut self, manga: &Value) {
        self.source_title = Some(manga["title"].as_str().unwrap_or_default().to_string());
        self.source_author = Some(manga["author"].as_str().unwrap_or_default().to_string());
        self.source_artist = Some(manga["artist"].as_str().unwrap_or_default().to_string());
        self.source_description = Some(
            manga["description"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
        );
        self.source_genre = Some(if manga["genre"].is_null() {
            Value::String(String::new())
        } else {
            manga["genre"].clone()
        });
        self.source_status = Some(manga["status"].as_i64().unwrap_or(0));
    }
}

#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum SeriesReadingMode {
    #[default]
    Default,
    Ltr,
    Rtl,
    Vertical,
}

/// A series on a tracker. Mihon's BackupTracking fields, so sync carries them unchanged.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
#[serde(default)]
pub struct Track {
    /// Mihon's tracker id: 1 MyAnimeList, 2 AniList, 3 Kitsu, 7 MangaUpdates, 11 MangaBaka.
    pub tracker: i64,
    /// AniList's or Kitsu's list entry id. The others have none.
    pub library_id: i64,
    pub media_id: i64,
    pub url: String,
    pub title: String,
    pub last_read: f32,
    pub total: i64,
    /// 0 to 10 on MyAnimeList and MangaUpdates, 2 to 20 on Kitsu, 0 to 100 on AniList and MangaBaka.
    pub score: f32,
    pub status: i64,
    pub started: i64,
    pub finished: i64,
    pub private: bool,
}

/// A library shelf. Mihon's backup fields, so phones and Nano agree on them through sync.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Category {
    pub name: String,
    pub order: i64,
    #[serde(default)]
    pub flags: i64,
    #[serde(default)]
    pub uid: i64,
    #[serde(default)]
    pub version: i64,
    /// Seconds, 0 until first sent. Phones drop a new category without it.
    #[serde(default)]
    pub modified: i64,
}

/// Sentinel key for the built-in Default (uncategorized) category in local preferences
/// (per-category sorts, update/download include/exclude, NSFW). Custom category orders are >= 0.
pub const DEFAULT_CATEGORY: i64 = -1;
/// Sentinel key for the built-in All tab in local display-order preferences.
pub const ALL_CATEGORY: i64 = -2;

/// Whether a series' category list belongs to `category` (`DEFAULT_CATEGORY` matches uncategorized series).
pub fn in_category(series_categories: &[i64], category: i64) -> bool {
    if category == DEFAULT_CATEGORY {
        series_categories.is_empty()
    } else {
        series_categories.contains(&category)
    }
}

/// Whether a series passes category include/exclude filters (supporting `DEFAULT_CATEGORY`).
pub fn matches_category_scope(series_categories: &[i64], include: &[i64], exclude: &[i64]) -> bool {
    let included = include.is_empty() || include.iter().any(|&c| in_category(series_categories, c));
    let excluded = exclude.iter().any(|&c| in_category(series_categories, c));
    included && !excluded
}

/// A single page the reader saved. `page` counts from 0 inside its chapter.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct PageBookmark {
    pub chapter_url: String,
    pub chapter_name: String,
    pub page: usize,
    pub at: i64,
    #[serde(default)]
    pub top: f32,
}

impl PageBookmark {
    pub(crate) fn same_page(&self, other: &PageBookmark) -> bool {
        self.chapter_url == other.chapter_url && self.page == other.page
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
pub struct Progress {
    pub chapter_url: String,
    pub chapter_name: String,
    pub page: usize,
    pub pages: usize,
    pub at: i64,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug, Default)]
pub struct ChapterProgress {
    pub page: usize,
    pub pages: usize,
}

impl ChapterProgress {
    pub fn fraction(&self) -> f32 {
        if self.pages == 0 {
            0.
        } else {
            ((self.page + 1) as f32 / self.pages as f32).min(1.)
        }
    }

    pub fn partial(&self) -> bool {
        self.pages > 0 && self.page + 1 < self.pages
    }
}

impl Series {
    pub fn new(source: String, source_name: String, manga: Value) -> Self {
        Series {
            source,
            source_name,
            manga,
            in_library: false,
            added_at: 0,
            chapters: Arc::default(),
            progress: None,
            hidden_scanlators: vec![],
            scanlators_chosen: false,
            sync: None,
            sync1: None,
            marks: Default::default(),
            bookmarks: Default::default(),
            page_bookmarks: vec![],
            categories: vec![],
            tracks: vec![],
            independent_chapters: true,
            history_cleared_at: 0,
            chapter_progress: Default::default(),
            reading_mode: SeriesReadingMode::Default,
            custom_info: None,
            custom_cover: None,
            reader_zoom: None,
            auto_download: None,
        }
    }

    /// Whether anything on this device still needs the series.
    fn kept_locally(&self) -> bool {
        self.in_library
            || self.progress.is_some()
            || !self.marks.is_empty()
            || !self.bookmarks.is_empty()
            || self.reading_mode != SeriesReadingMode::Default
            || self.custom_info.is_some()
            || !self.page_bookmarks.is_empty()
    }

    /// In the library, read, or with an unsynced change.
    pub(crate) fn kept(&self) -> bool {
        self.kept_locally() || crate::sync::unsent(self) || crate::sync::unsent_v1(self)
    }

    /// Cover-only records are deliberate, but only while their file is still there.
    fn retained(&self) -> bool {
        self.kept()
            || self
                .custom_cover
                .as_deref()
                .is_some_and(crate::covers::has_custom)
    }

    pub fn url(&self) -> &str {
        self.manga["url"].as_str().unwrap_or_default()
    }

    /// Its new address, if the site changed it.
    pub fn site_url(&self) -> Option<&str> {
        self.manga["siteUrl"].as_str()
    }

    pub fn title(&self) -> &str {
        self.manga["title"].as_str().unwrap_or("Untitled")
    }

    pub fn download_title(&self) -> &str {
        self.custom_info
            .as_ref()
            .and_then(|c| c.source_title.as_deref())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| self.title())
    }

    pub fn source_title(&self) -> String {
        self.custom_info
            .as_ref()
            .and_then(|c| c.source_title.clone())
            .unwrap_or_else(|| self.manga["title"].as_str().unwrap_or_default().to_string())
    }

    pub fn source_author(&self) -> String {
        self.custom_info
            .as_ref()
            .and_then(|c| c.source_author.clone())
            .unwrap_or_else(|| {
                self.manga["author"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            })
    }

    pub fn source_artist(&self) -> String {
        self.custom_info
            .as_ref()
            .and_then(|c| c.source_artist.clone())
            .unwrap_or_else(|| {
                self.manga["artist"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            })
    }

    pub fn source_description(&self) -> String {
        self.custom_info
            .as_ref()
            .and_then(|c| c.source_description.clone())
            .unwrap_or_else(|| {
                self.manga["description"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            })
    }

    pub fn source_genres(&self) -> Vec<String> {
        let v = self
            .custom_info
            .as_ref()
            .and_then(|c| c.source_genre.as_ref())
            .unwrap_or(&self.manga["genre"]);
        parse_genre_list(v)
    }

    pub fn source_status(&self) -> i64 {
        self.custom_info
            .as_ref()
            .and_then(|c| c.source_status)
            .unwrap_or_else(|| self.manga["status"].as_i64().unwrap_or(0))
    }

    pub fn set_custom_info(&mut self, draft: CustomSeriesInfo) {
        let (src_title, src_author, src_artist, src_desc, src_genres, src_status) = (
            self.source_title(),
            self.source_author(),
            self.source_artist(),
            self.source_description(),
            self.source_genres(),
            self.source_status(),
        );
        let src_genre_val = self
            .custom_info
            .as_ref()
            .and_then(|c| c.source_genre.clone())
            .unwrap_or_else(|| {
                if self.manga["genre"].is_null() {
                    Value::String(String::new())
                } else {
                    self.manga["genre"].clone()
                }
            });
        if let Some(prev) = self.custom_info.take() {
            prev.restore_source(&mut self.manga);
        }

        let norm_text = |v: Option<String>, src: &str, non_empty_only: bool| -> Option<String> {
            let trimmed = v?.trim().to_string();
            if (non_empty_only && trimmed.is_empty()) || trimmed == src.trim() {
                None
            } else {
                Some(trimmed)
            }
        };

        let title = norm_text(draft.title, &src_title, true);
        let author = norm_text(draft.author, &src_author, false);
        let artist = norm_text(draft.artist, &src_artist, false);
        let description = norm_text(draft.description, &src_desc, false);
        let genre = draft.genre.and_then(|list| {
            let mut cleaned = Vec::new();
            for item in list {
                let t = item.trim();
                if !t.is_empty() && !cleaned.iter().any(|e: &String| e.eq_ignore_ascii_case(t)) {
                    cleaned.push(t.to_string());
                }
            }
            if cleaned == src_genres {
                None
            } else {
                Some(cleaned)
            }
        });
        let status = draft.status.filter(|&s| s != src_status);
        let links: Vec<CustomLink> = draft
            .links
            .into_iter()
            .filter_map(|l| {
                let url = normalize_custom_url(&l.url)?;
                let label = l.label.trim();
                let label = if label.is_empty() {
                    default_link_label(&url)
                } else {
                    label.to_string()
                };
                Some(CustomLink { label, url })
            })
            .collect();

        let normalized = CustomSeriesInfo {
            title,
            author,
            artist,
            description,
            genre,
            status,
            links,
            source_title: Some(src_title),
            source_author: Some(src_author),
            source_artist: Some(src_artist),
            source_description: Some(src_desc),
            source_genre: Some(src_genre_val),
            source_status: Some(src_status),
        };
        if normalized.is_empty() {
            self.custom_info = None;
        } else {
            normalized.apply_to(&mut self.manga);
            self.custom_info = Some(normalized);
        }
    }

    #[cfg(test)]
    pub fn reset_custom_info(&mut self) {
        if let Some(ci) = self.custom_info.take() {
            ci.restore_source(&mut self.manga);
        }
    }

    pub fn apply_source_manga(&mut self, fresh: Value) {
        if let Some(ci) = self.custom_info.as_mut() {
            ci.capture_source_from(&fresh);
            self.manga = fresh;
            ci.apply_to(&mut self.manga);
        } else {
            self.manga = fresh;
        }
    }

    pub fn apply_source_fields(&mut self, fresh: &serde_json::Map<String, Value>) {
        if !self.manga.is_object() {
            self.manga = Value::Object(Default::default());
        }
        if let Some(ci) = self.custom_info.as_mut() {
            if let Some(title) = fresh
                .get("title")
                .and_then(|t| t.as_str())
                .map(str::trim)
                .filter(|t| !t.is_empty())
            {
                ci.source_title = Some(title.to_string());
            }
            for (key, slot) in [
                ("author", &mut ci.source_author),
                ("artist", &mut ci.source_artist),
                ("description", &mut ci.source_description),
            ] {
                if let Some(s) = fresh
                    .get(key)
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                {
                    *slot = Some(s.to_string());
                }
            }
            if let Some(val) = fresh.get("genre").filter(|v| !v.is_null())
                && val.as_str().is_none_or(|s| !s.trim().is_empty())
            {
                ci.source_genre = Some(val.clone());
            }
            if let Some(status) = fresh.get("status").and_then(|v| v.as_i64()) {
                ci.source_status = Some(status);
            }
        }
        if let Some(obj) = self.manga.as_object_mut() {
            if let Some(title) = fresh
                .get("title")
                .and_then(|t| t.as_str())
                .map(str::trim)
                .filter(|t| !t.is_empty())
            {
                obj.insert("title".into(), Value::String(title.to_string()));
            }
            for key in [
                "thumbnailUrl",
                "artist",
                "author",
                "description",
                "genre",
                "status",
            ] {
                if let Some(val) = fresh.get(key).filter(|val| !val.is_null())
                    && val.as_str().is_none_or(|s| !s.trim().is_empty())
                {
                    obj.insert(key.into(), val.clone());
                }
            }
        }
        if let Some(ci) = &self.custom_info {
            ci.apply_to(&mut self.manga);
        }
    }

    pub fn visible(&self) -> Vec<Value> {
        if self.scanlators_chosen {
            visible_chapters(&self.chapters, &self.hidden_scanlators)
        } else {
            default_visible(
                &self.chapters,
                self.progress.as_ref().map(|p| p.chapter_url.as_str()),
                &self.marks,
            )
        }
    }

    /// One group's release of each number, a read one first.
    pub fn counted(&self) -> Vec<Value> {
        self.counted_by(false)
    }

    /// `counted`, or as if hidden scanlators had nothing out.
    pub fn counted_by(&self, skip_hidden: bool) -> Vec<Value> {
        if !self.scanlators_chosen {
            return self.visible();
        }
        let shown = |c: &Value| !self.hidden_scanlators.iter().any(|h| h == scanlator(c));
        let numbers: Vec<Option<i64>> = self.chapters.iter().map(number_key).collect();
        let flags = self.read_flags(&self.chapters);
        let reading = self.progress.as_ref().map(|p| p.chapter_url.as_str());

        // Each group's rank for a number, where the lowest wins
        type Rank = (bool, bool, bool, usize);
        let mut ranks: std::collections::HashMap<(i64, &str), Rank> = Default::default();
        for (i, c) in self.chapters.iter().enumerate() {
            let Some(n) = numbers[i] else { continue };
            if skip_hidden && !shown(c) {
                continue;
            }
            let rank = ranks
                .entry((n, scanlator(c)))
                .or_insert((false, !shown(c), true, i));
            // One group can use a number twice, for parts
            rank.0 |= !flags[i];
            rank.2 &= c["url"].as_str() != reading;
        }
        let mut best: std::collections::HashMap<i64, (&str, Rank)> = Default::default();
        for ((n, group), rank) in ranks {
            let top = best.entry(n).or_insert((group, rank));
            if rank < top.1 {
                *top = (group, rank);
            }
        }
        let counts = |(c, n): &(&Value, &Option<i64>)| match n {
            Some(n) => best.get(n).is_some_and(|(group, _)| *group == scanlator(c)),
            None => shown(c),
        };
        self.chapters
            .iter()
            .zip(&numbers)
            .filter(counts)
            .map(|(c, _)| c.clone())
            .collect()
    }

    pub fn reading_index(&self) -> Option<usize> {
        let p = self.progress.as_ref()?;
        self.visible()
            .iter()
            .position(|c| c["url"] == p.chapter_url.as_str())
    }

    /// How far through the series you are, from 0 to 1. The current chapter counts by page. Kept to check `stats_of` against.
    #[cfg(test)]
    pub fn read_fraction(&self) -> Option<f32> {
        let p = self.progress.as_ref()?;
        let list = self.counted();
        let total = list.len();
        if total == 0 {
            return None;
        }
        let flags = self.read_flags(&list);
        let read_count = flags.iter().filter(|r| **r).count() as f32;
        let current_partial = match list.iter().position(|c| c["url"] == p.chapter_url.as_str()) {
            Some(i) if !flags[i] && p.pages > 0 => ((p.page + 1) as f32 / p.pages as f32).min(1.),
            _ => 0.,
        };
        Some(((read_count + current_partial) / total as f32).min(1.))
    }

    /// Whether each chapter in `list` (newest first) is read: older than the one being read, finished, or marked by hand.
    pub fn read_flags(&self, list: &[Value]) -> Vec<bool> {
        list.iter()
            .map(|c| self.marks.get(c["url"].as_str().unwrap_or_default()) == Some(&true))
            .collect()
    }
    /// Whether each chapter counts as new: newer than the one being read, or marked unread.
    /// An unstarted series has nothing new, so its whole list isn't a backlog.
    /// Whether each chapter counts as new: explicitly marked unread, or unread and newer than the latest read chapter.
    /// An unstarted series without manual unread marks has nothing new, so its whole list isn't a backlog.
    pub fn new_flags(&self, list: &[Value]) -> Vec<bool> {
        let flags = self.read_flags(list);
        let latest_read = flags.iter().position(|r| *r);
        list.iter()
            .enumerate()
            .map(|(i, c)| {
                let url = c["url"].as_str().unwrap_or_default();
                self.marks.get(url) == Some(&false)
                    || latest_read.is_some_and(|r| i < r && !flags[i])
            })
            .collect()
    }

    #[cfg(test)]
    pub fn caught_up(&self) -> bool {
        let list = self.counted();
        (self.progress.is_some() || !self.marks.is_empty())
            && !list.is_empty()
            && self.read_flags(&list).iter().all(|r| *r)
    }

    pub fn unread(&self) -> usize {
        self.new_flags(&self.counted())
            .iter()
            .filter(|n| **n)
            .count()
    }

    #[cfg(test)]
    pub fn unread_chapters(&self) -> usize {
        let list = self.counted();
        let read = self.read_flags(&list).into_iter().filter(|r| *r).count();
        list.len() - read
    }

    /// What the library shows for this series.
    pub fn stats(&self) -> Stats {
        self.stats_of(&self.counted())
    }

    /// Single-pass unread, caught-up, and progress fraction over an already-filtered slice.
    pub fn stats_of(&self, list: &[Value]) -> Stats {
        let mark = |c: &Value| {
            self.marks
                .get(c["url"].as_str().unwrap_or_default())
                .copied()
        };
        let latest_read = list.iter().position(|c| mark(c) == Some(true));
        let (mut read_count, mut unread) = (0usize, 0usize);
        for (i, c) in list.iter().enumerate() {
            match mark(c) {
                Some(true) => read_count += 1,
                Some(false) => unread += 1,
                None => unread += latest_read.is_some_and(|r| i < r) as usize,
            }
        }
        let caught_up = (self.progress.is_some() || !self.marks.is_empty())
            && !list.is_empty()
            && read_count == list.len();
        let read_fraction = self
            .progress
            .as_ref()
            .filter(|_| !list.is_empty())
            .map(|p| {
                let partial = match list.iter().position(|c| c["url"] == p.chapter_url.as_str()) {
                    Some(i) if mark(&list[i]) != Some(true) && p.pages > 0 => {
                        ((p.page + 1) as f32 / p.pages as f32).min(1.)
                    }
                    _ => 0.,
                };
                ((read_count as f32 + partial) / list.len() as f32).min(1.)
            });
        Stats {
            unread,
            unread_chapters: list.len() - read_count,
            caught_up,
            read_fraction,
        }
    }

    /// Marks chapters read or unread by hand.
    pub fn mark(&mut self, urls: &[String], read: bool) {
        for url in urls {
            self.marks.insert(url.clone(), read);
            self.chapter_progress.remove(url);
        }
    }

    pub fn set_progress(&mut self, p: Progress) {
        let pages = if p.pages > 0 {
            p.pages
        } else {
            self.chapter_progress
                .get(&p.chapter_url)
                .map_or(0, |old| old.pages)
        };
        self.chapter_progress.insert(
            p.chapter_url.clone(),
            ChapterProgress {
                page: p.page,
                pages,
            },
        );
        self.progress = Some(p);
    }

    pub fn clear_progress(&mut self) {
        self.progress = None;
        self.chapter_progress.clear();
    }

    pub fn resume_page(&self, url: &str) -> usize {
        if self.marks.get(url) == Some(&true) {
            return 0;
        }
        self.chapter_progress
            .get(url)
            .filter(|p| p.partial())
            .map_or(0, |p| p.page)
    }

    /// Where Continue reading lands in `list`, which is newest first
    pub fn resume_at(&self, list: &[Value]) -> Option<(usize, usize)> {
        let Some(p) = &self.progress else {
            return Some((list.len().checked_sub(1)?, 0));
        };
        let url = |c: &Value| c["url"].as_str().unwrap_or_default().to_string();
        if let Some(i) = list.iter().position(|c| url(c) == p.chapter_url) {
            return Some((i, p.page));
        }
        // The saved chapter isn't listed, so go on to the next unread one after it and never back
        let at = self.chapters.iter().position(|c| url(c) == p.chapter_url)?;
        self.chapters[..at]
            .iter()
            .rev()
            .filter(|c| self.marks.get(&url(c)) != Some(&true))
            .find_map(|c| list.iter().position(|l| url(l) == url(c)))
            .map(|i| (i, 0))
    }

    pub fn seed_chapter_progress(&mut self) {
        if !self.chapter_progress.is_empty() {
            return;
        }
        if let Some(p) = &self.progress
            && self.marks.get(&p.chapter_url) != Some(&false)
        {
            self.chapter_progress.insert(
                p.chapter_url.clone(),
                ChapterProgress {
                    page: p.page,
                    pages: p.pages,
                },
            );
        }
    }

    /// Migrates legacy linear `progress` into explicit per-chapter `marks` once.
    pub fn migrate_read_marks(&mut self) {
        if self.independent_chapters {
            return;
        }
        self.independent_chapters = true;
        let Some(p) = &self.progress else { return };
        let mut list = self.visible();
        if !list.iter().any(|c| c["url"] == p.chapter_url.as_str()) {
            list = self.chapters.to_vec();
        }
        let Some(r) = list.iter().position(|c| c["url"] == p.chapter_url.as_str()) else {
            return;
        };
        let finished = p.pages > 0 && p.page + 1 >= p.pages;
        for (i, c) in list.iter().enumerate() {
            if i > r || (i == r && finished) {
                if let Some(url) = c["url"].as_str().filter(|u| !u.is_empty()) {
                    self.marks.entry(url.to_string()).or_insert(true);
                }
            }
        }
    }

    /// The highest chapter number read, which is what trackers count. Falls back to how many chapters are read.
    pub fn read_number(&self) -> f32 {
        let mut list = self.visible();
        if self
            .progress
            .as_ref()
            .is_some_and(|p| !list.iter().any(|c| c["url"] == p.chapter_url.as_str()))
        {
            list = (*self.chapters).clone();
        }
        let flags = self.read_flags(&list);
        let read: Vec<&Value> = list
            .iter()
            .zip(flags)
            .filter(|(_, r)| *r)
            .map(|(c, _)| c)
            .collect();
        let highest = read
            .iter()
            .filter_map(|c| crate::migrate::chapter_number(c))
            .fold(0., f64::max) as f32;
        match highest {
            n if n > 0. => n,
            _ if !read.is_empty() => read.len() as f32,
            _ => self
                .progress
                .as_ref()
                .and_then(|p| crate::migrate::name_number(&p.chapter_name))
                .unwrap_or(0.) as f32,
        }
    }

    /// Saves the page, or removes it if it was saved. True when it was added.
    /// The same page always removes, wherever it's reading at.
    pub fn toggle_page_bookmark(&mut self, mark: PageBookmark) -> bool {
        match self.page_bookmarks.iter().position(|b| b.same_page(&mark)) {
            Some(i) => {
                self.page_bookmarks.remove(i);
                false
            }
            None => {
                self.page_bookmarks.push(mark);
                true
            }
        }
    }

    /// The bookmark on this exact page, if there is one.
    pub fn page_bookmark(&self, chapter_url: &str, page: usize) -> Option<&PageBookmark> {
        self.page_bookmarks
            .iter()
            .find(|b| b.chapter_url == chapter_url && b.page == page)
    }

    pub fn toggle_bookmark(&mut self, url: &str) {
        if !self.bookmarks.remove(url) {
            self.bookmarks.insert(url.to_string());
        }
    }

    fn last_active(&self) -> i64 {
        self.progress
            .as_ref()
            .map_or(self.added_at, |p| p.at.max(self.added_at))
    }

    /// The series' track scores averaged, each normalized to 0–100, or -1.0 when it has none.
    /// Zero scores are ignored, as an unrated track has no opinion.
    pub fn tracker_score(&self) -> f64 {
        let scores: Vec<f64> = self
            .tracks
            .iter()
            .filter_map(|t| {
                let score = t.score as f64;
                if score <= 0.0 {
                    return None;
                }
                Some(match t.tracker {
                    1 | 7 => score * 10.0, // MyAnimeList, MangaUpdates: 0–10
                    3 => score * 5.0,      // Kitsu: 2–20
                    2 | 11 => score,       // AniList, MangaBaka: 0–100
                    _ => score * 10.0,     // any other tracker: assume 0–10
                })
            })
            .collect();
        if scores.is_empty() {
            -1.0
        } else {
            scores.iter().sum::<f64>() / scores.len() as f64
        }
    }
}

/// Finds a series by its saved or its new address.
fn find_series(series: &[Series], source: &str, url: &str) -> Option<usize> {
    let exact = series
        .iter()
        .position(|s| s.source == source && s.url() == url);
    if exact.is_some_and(|ix| series[ix].in_library || series[ix].progress.is_some()) {
        return exact;
    }
    series
        .iter()
        .position(|s| s.source == source && s.site_url() == Some(url))
        .or(exact)
}

fn chapter_url(c: &Value) -> &str {
    c["url"].as_str().unwrap_or_default()
}

/// The part of an address a rename leaves alone.
fn tail(url: &str) -> &str {
    url.trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default()
}

fn release(c: &Value) -> Option<(i64, &str)> {
    crate::migrate::chapter_number(c).map(|n| ((n * 1000.).round() as i64, scanlator(c)))
}

/// Compares chapters by number, group and date.
fn same_chapters(old: &[Value], new: &[Value]) -> bool {
    const MONTH: i64 = 31 * 24 * 3600 * 1000;
    let mut dates: HashMap<(i64, &str), Vec<i64>> = HashMap::new();
    for c in new {
        if let Some(r) = release(c) {
            dates
                .entry(r)
                .or_default()
                .push(c["dateUpload"].as_i64().unwrap_or(0));
        }
    }
    let known: Vec<_> = old
        .iter()
        .filter_map(|c| Some((release(c)?, c["dateUpload"].as_i64().unwrap_or(0))))
        .collect();
    let near = |a: i64, b: i64| a <= 0 || b <= 0 || (a - b).abs() <= MONTH;
    let found = known
        .iter()
        .filter(|(r, at)| {
            dates
                .get(r)
                .is_some_and(|d| d.iter().any(|&d| near(d, *at)))
        })
        .count();
    known.len() >= 3 && found * 10 >= known.len() * 9
}

/// Pairs old chapter addresses with their new ones.
fn moved_chapters(s: &Series, new: &[Value]) -> HashMap<String, String> {
    let listed: std::collections::HashSet<&str> = new.iter().map(chapter_url).collect();
    let (mut tails, mut releases): (HashMap<&str, Vec<&str>>, HashMap<_, &str>) =
        Default::default();
    for c in new {
        tails
            .entry(tail(chapter_url(c)))
            .or_default()
            .push(chapter_url(c));
        if let Some(r) = release(c) {
            releases.entry(r).or_insert(chapter_url(c));
        }
    }
    let saved: HashMap<&str, &Value> = s.chapters.iter().map(|c| (chapter_url(c), c)).collect();
    let used = s
        .marks
        .keys()
        .chain(&s.bookmarks)
        .chain(s.page_bookmarks.iter().map(|b| &b.chapter_url))
        .chain(s.chapter_progress.keys())
        .chain(s.progress.as_ref().map(|p| &p.chapter_url));
    let gone = saved
        .keys()
        .copied()
        .chain(used.map(String::as_str))
        .filter(|u| !u.is_empty() && !listed.contains(u));
    gone.filter_map(|u| {
        let by_tail = tails.get(tail(u)).filter(|l| l.len() == 1).map(|l| l[0]);
        let to = by_tail.or_else(|| releases.get(&release(saved.get(u)?)?).copied())?;
        Some((u.to_string(), to.to_string()))
    })
    .collect()
}

/// Remaps what a rename moved, so the caller can move the files that follow it.
fn move_chapters(s: &mut Series, new: &[Value]) -> HashMap<String, String> {
    let moved = moved_chapters(s, new);
    for (from, to) in &moved {
        if let Some(read) = s.marks.remove(from) {
            s.marks
                .entry(to.clone())
                .and_modify(|r| *r |= read)
                .or_insert(read);
        }
        if s.bookmarks.remove(from) {
            s.bookmarks.insert(to.clone());
        }
        if let Some(p) = s.chapter_progress.remove(from) {
            s.chapter_progress.entry(to.clone()).or_insert(p);
        }
    }
    for b in &mut s.page_bookmarks {
        if let Some(to) = moved.get(&b.chapter_url) {
            b.chapter_url = to.clone();
        }
    }
    let mut seen = std::collections::HashSet::new();
    s.page_bookmarks
        .retain(|b| seen.insert((b.chapter_url.clone(), b.page)));
    if let Some(p) = &mut s.progress
        && let Some(to) = moved.get(&p.chapter_url)
    {
        p.chapter_url = to.clone();
    }
    if s.chapters
        .iter()
        .any(|c| moved.contains_key(chapter_url(c)))
    {
        for c in Arc::make_mut(&mut s.chapters) {
            if let Some(to) = moved.get(chapter_url(c)) {
                c["url"] = to.clone().into();
            }
        }
    }
    moved
}

/// Merges a second record of the same series.
fn join(s: &mut Series, other: &Series, new: &[Value]) {
    let mut other = other.clone();
    move_chapters(&mut other, new);
    for (url, read) in other.marks {
        s.marks
            .entry(url)
            .and_modify(|r| *r |= read)
            .or_insert(read);
    }
    s.bookmarks.extend(other.bookmarks);
    for b in other.page_bookmarks {
        if !s.page_bookmarks.iter().any(|mine| mine.same_page(&b)) {
            s.page_bookmarks.push(b);
        }
    }
    for (url, p) in other.chapter_progress {
        s.chapter_progress.entry(url).or_insert(p);
    }
    if let Some(p) = other
        .progress
        .filter(|p| s.progress.as_ref().is_none_or(|mine| p.at > mine.at))
    {
        s.set_progress(p);
    }
    for t in other.tracks {
        if !s.tracks.iter().any(|mine| mine.tracker == t.tracker) {
            s.tracks.push(t);
        }
    }
    for c in other.categories {
        if !s.categories.contains(&c) {
            s.categories.push(c);
        }
    }
    s.custom_cover = s.custom_cover.take().or(other.custom_cover);
    s.reader_zoom = s.reader_zoom.or(other.reader_zoom);
    s.auto_download = s.auto_download.or(other.auto_download);
    if other.in_library && !s.in_library {
        (s.in_library, s.added_at) = (true, other.added_at);
    }
}

fn follow_rename(
    series: &mut [Series],
    source: &str,
    url: &str,
    site: Option<&str>,
    chapters: &[Value],
) -> bool {
    let Some(ix) = series
        .iter()
        .position(|s| s.source == source && s.url() == url)
    else {
        return false;
    };
    let Some(site) =
        site.filter(|site| *site != url && same_chapters(&series[ix].chapters, chapters))
    else {
        if let Some(m) = series[ix].manga.as_object_mut() {
            m.remove("siteUrl");
        }
        return false;
    };
    let moved = move_chapters(&mut series[ix], chapters);
    series[ix].manga["siteUrl"] = site.into();
    let other = series.iter().position(|s| {
        s.source == source && s.url() == site && (s.in_library || s.progress.is_some())
    });
    if let Some(other) = other.filter(|&o| same_chapters(&series[o].chapters, chapters)) {
        let gone = &mut series[other];
        let copy = gone.clone();
        gone.custom_cover = None;
        // A synced one stays until the removal syncs
        gone.in_library = false;
        gone.clear_progress();
        gone.page_bookmarks.clear();
        if gone.sync.is_none() && gone.sync1.is_none() {
            gone.marks.clear();
            gone.bookmarks.clear();
        }
        join(&mut series[ix], &copy, chapters);
    }
    // The pages' thumbnails follow their chapters to the new addresses
    crate::thumbs::remap(&series[ix].source, &moved, &series[ix].page_bookmarks);
    true
}

/// Whether the extension saved its own data here.
pub fn has_memo(memo: &Value) -> bool {
    memo.as_object().is_some_and(|m| !m.is_empty())
}

/// `saved` with the id from `found`, if they differ.
pub fn with_found_id(saved: &Value, found: &Value) -> Option<Value> {
    let memo = Some(&found["memo"]).filter(|m| has_memo(m) && **m != saved["memo"])?;
    let mut manga = saved.clone();
    manga["memo"] = memo.clone();
    Some(manga)
}

pub fn scanlator(c: &Value) -> &str {
    c["scanlator"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or("Unknown")
}

pub fn scanlator_counts(chapters: &[Value]) -> Vec<(String, usize)> {
    let mut groups: Vec<(String, usize)> = vec![];
    for c in chapters {
        let s = scanlator(c);
        match groups.iter_mut().find(|(g, _)| g == s) {
            Some((_, n)) => *n += 1,
            None => groups.push((s.to_string(), 1)),
        }
    }
    groups.sort_by_key(|(g, n)| (std::cmp::Reverse(*n), g.clone()));
    groups
}

/// A chapter's number as a whole one, so it can be compared.
fn number_key(c: &Value) -> Option<i64> {
    crate::migrate::chapter_number(c).map(|n| (n * 1000.).round() as i64)
}

/// The language in names like "[en] Group", from MangaDex.
fn group_language(group: &str) -> Option<&str> {
    let (tag, _) = group.strip_prefix('[')?.split_once(']')?;
    let lang = tag.split('-').next()?;
    ((2..=3).contains(&lang.len()) && lang.bytes().all(|b| b.is_ascii_lowercase())).then_some(tag)
}

/// Until the user picks, one main group with its gaps filled by others.
pub fn default_visible(
    chapters: &[Value],
    reading: Option<&str>,
    marks: &std::collections::BTreeMap<String, bool>,
) -> Vec<Value> {
    use std::collections::{HashMap, HashSet};
    let is_read = |c: &Value| {
        c["url"]
            .as_str()
            .is_some_and(|u| marks.get(u) == Some(&true))
    };
    let is_reading = |c: &Value| reading.is_some() && c["url"].as_str() == reading;
    let groups = scanlator_counts(chapters);
    let mut history: HashMap<&str, (usize, bool)> = HashMap::new();
    for c in chapters {
        let h = history.entry(scanlator(c)).or_default();
        h.0 += is_read(c) as usize;
        h.1 |= is_reading(c);
    }
    // The most read group, then the one being read, then the biggest
    let Some(main) = groups
        .iter()
        .rev()
        .map(|(g, _)| g.as_str())
        .max_by_key(|g| history[g])
    else {
        return vec![];
    };

    let mut numbers: HashMap<&str, HashSet<i64>> = HashMap::new();
    let mut read_by: HashMap<i64, Vec<&str>> = HashMap::new();
    for c in chapters
        .iter()
        .filter(|c| group_language(scanlator(c)) == group_language(main))
    {
        let Some(n) = number_key(c) else { continue };
        numbers.entry(scanlator(c)).or_default().insert(n);
        if is_read(c) {
            read_by.entry(n).or_default().push(scanlator(c));
        }
    }
    let mut pick: HashMap<i64, &str> = HashMap::new();
    let mut next = Some(main);
    while let Some(group) = next {
        for n in numbers.remove(group).unwrap_or_default() {
            pick.entry(n).or_insert(group);
        }
        // Whichever group fills the most gaps goes next
        next = groups
            .iter()
            .rev()
            .filter_map(|(g, _)| {
                Some((
                    numbers
                        .get(g.as_str())?
                        .iter()
                        .filter(|n| !pick.contains_key(n))
                        .count(),
                    g.as_str(),
                ))
            })
            .filter(|(gaps, _)| *gaps > 0)
            .max_by_key(|(gaps, _)| *gaps)
            .map(|(_, g)| g);
    }
    // A release that was read stands in for an unread one
    for (n, by) in read_by {
        if !by.contains(&pick[&n]) {
            pick.insert(n, by[0]);
        }
    }
    if let Some(c) = chapters.iter().find(|c| is_reading(c))
        && let Some(n) = number_key(c)
    {
        pick.insert(n, scanlator(c));
    }

    let (mut list, others): (Vec<&Value>, Vec<&Value>) = chapters
        .iter()
        .filter(|c| match number_key(c) {
            Some(n) => pick.get(&n) == Some(&scanlator(c)),
            None => scanlator(c) == main || is_reading(c),
        })
        .partition(|c| scanlator(c) == main);
    // Late uploads still go where their number belongs
    for c in others {
        let n = number_key(c);
        let at = list
            .iter()
            .rposition(|o| number_key(o).is_some_and(|o| Some(o) >= n))
            .map_or(0, |i| i + 1);
        list.insert(at, c);
    }
    list.into_iter().cloned().collect()
}

pub fn visible_chapters(chapters: &[Value], hidden: &[String]) -> Vec<Value> {
    chapters
        .iter()
        .filter(|c| !hidden.iter().any(|h| h == scanlator(c)))
        .cloned()
        .collect()
}

/// Plain settings with no side effects, changed through `edit_prefs`.
#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Density {
    #[default]
    Touch,
    Touch7,
    Classic,
}

impl Density {
    pub fn is_touch(self) -> bool {
        matches!(self, Self::Touch | Self::Touch7)
    }
}

#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum ScrubberPosition {
    #[default]
    Auto,
    Bottom,
    Left,
    Right,
}

#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum ReaderBarPosition {
    #[default]
    Bottom,
    Top,
    Left,
    Right,
}

impl ReaderBarPosition {
    pub fn is_vertical(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }
}

#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum PageNumberPosition {
    BottomLeft,
    #[default]
    BottomCenter,
    BottomRight,
    TopLeft,
    TopCenter,
    TopRight,
}

pub const READER_BAR_WIDTH_MIN: u16 = 65;
pub const READER_BAR_WIDTH_MAX: u16 = 1200;
pub const READER_BAR_HEIGHT_MIN: u16 = 36;
pub const READER_BAR_HEIGHT_MAX: u16 = 900;

pub fn reader_bar_size_bounds(pos: ReaderBarPosition) -> (u16, u16, u16, u16) {
    if pos.is_vertical() {
        (READER_BAR_WIDTH_MIN, 260, 220, READER_BAR_HEIGHT_MAX)
    } else {
        (240, READER_BAR_WIDTH_MAX, READER_BAR_HEIGHT_MIN, 120)
    }
}

pub fn snap_reader_bar_width(v: i32) -> u16 {
    ((v + 2) / 5 * 5).clamp(READER_BAR_WIDTH_MIN as i32, READER_BAR_WIDTH_MAX as i32) as u16
}

pub fn snap_reader_bar_height(v: i32) -> u16 {
    ((v + 2) / 4 * 4).clamp(READER_BAR_HEIGHT_MIN as i32, READER_BAR_HEIGHT_MAX as i32) as u16
}

pub fn format_reader_bar_size(w: u16, h: u16) -> String {
    match (w, h) {
        (0, 0) => "Auto".into(),
        (w, 0) => format!("{w} px × Auto"),
        (0, h) => format!("Auto × {h} px"),
        (w, h) => format!("{w} × {h} px"),
    }
}

#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum TapZonePreset {
    #[default]
    RightAndLeft,
    Edge,
    LShaped,
    Kindle,
    Disabled,
    /// Custom freeform tap zone rectangles stored in `Prefs::custom_tap_zones` (also reads legacy 3×3 grids).
    Custom,
}

#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum TapInvert {
    #[default]
    None,
    Horizontal,
    Vertical,
    Both,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum ReaderBarButton {
    Chapters,
    ReadingMode,
    PageLayout,
    PageGap,
    Zoom,
}

#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum ReaderBackground {
    #[default]
    Theme,
    Black,
    Gray,
    White,
    Automatic,
}

#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum ImageScale {
    #[default]
    FitScreen,
    FitWidth,
    FitHeight,
    Original,
}

#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum AutoTrackOnMarkRead {
    #[default]
    Never,
    Ask,
    Always,
}

#[derive(Serialize, Deserialize, Default, Clone, PartialEq, Eq, Debug)]
pub struct CustomTheme {
    #[serde(default)]
    pub base: String,
    #[serde(default)]
    pub primary: String,
    #[serde(default)]
    pub container: String,
    #[serde(default)]
    pub badges: String,
}

impl CustomTheme {
    /// Returns true when no element has been selected or entered yet.
    pub fn is_empty(&self) -> bool {
        self.base.is_empty()
            && self.primary.is_empty()
            && self.container.is_empty()
            && self.badges.is_empty()
    }

    /// Returns true when every element points to the same built-in preset theme.
    pub fn is_uniform_preset(&self) -> bool {
        !self.base.is_empty()
            && !self.base.starts_with('#')
            && self.base == self.primary
            && self.base == self.container
            && self.base == self.badges
    }

    /// Seeds all four elements from the given built-in preset theme id.
    pub fn seed_from(&mut self, theme_id: &str) {
        self.base = theme_id.to_string();
        self.primary = theme_id.to_string();
        self.container = theme_id.to_string();
        self.badges = theme_id.to_string();
    }

    pub fn slot(&self, idx: usize) -> &str {
        match idx {
            0 => &self.base,
            1 => &self.primary,
            2 => &self.container,
            _ => &self.badges,
        }
    }

    pub fn set_slot(&mut self, idx: usize, val: String) {
        match idx {
            0 => self.base = val,
            1 => self.primary = val,
            2 => self.container = val,
            _ => self.badges = val,
        }
    }
}

#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum ColorBlendMode {
    #[default]
    Default,
    Multiply,
    Screen,
    Overlay,
    Lighten,
    Darken,
}

#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Eq, Debug)]
pub struct ReaderFilter {
    #[serde(default)]
    pub custom_brightness: bool,
    /// -75..=100: negative dims via black overlay, positive brightens decoded page images.
    #[serde(default)]
    pub brightness: i8,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub r: u8,
    #[serde(default)]
    pub g: u8,
    #[serde(default)]
    pub b: u8,
    #[serde(default)]
    pub a: u8,
    #[serde(default)]
    pub blend_mode: ColorBlendMode,
    #[serde(default)]
    pub grayscale: bool,
    #[serde(default)]
    pub inverted: bool,
}

impl ReaderFilter {
    /// Whether page decoding needs to alter image pixels (positive brightness, blend modes, or invert).
    pub fn needs_pixel_pass(self) -> bool {
        self.inverted
            || (self.custom_brightness && self.brightness > 0)
            || (self.enabled && self.a > 0 && self.blend_mode != ColorBlendMode::Default)
    }
}

/// How the library is ordered.
#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum LibrarySort {
    #[default]
    LastRead,
    LatestChapter,
    MostNew,
    UnreadChapters,
    Title,
    TotalChapters,
    LastUpdate,
    DateAdded,
    TrackerScore,
    Random,
}

/// How the library groups its series. `Default` keeps the flat, category-tab layout.
#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum LibraryGroup {
    #[default]
    Default,
    Source,
    Tag,
    Status,
    TrackStatus,
    Ungrouped,
}

/// How the library lays out its cards.
#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum LibraryDisplayMode {
    #[default]
    ComfortableGrid,
    CompactGrid,
    CoverOnlyGrid,
    List,
}

/// Which badges appear on library series covers and rows.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(default)]
pub struct LibraryBadges {
    pub unread: bool,
    pub downloaded: bool,
    pub local: bool,
    pub language: bool,
}

impl Default for LibraryBadges {
    fn default() -> Self {
        Self {
            unread: true,
            downloaded: false,
            local: true,
            language: false,
        }
    }
}

/// A three-way library filter: leave it alone, keep only matches, or drop matches.
#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum TriState {
    #[default]
    Ignore,
    Include,
    Exclude,
}

impl TriState {
    /// Whether a series whose trait is `matched` passes this filter.
    pub fn allows(self, matched: bool) -> bool {
        match self {
            TriState::Ignore => true,
            TriState::Include => matched,
            TriState::Exclude => !matched,
        }
    }
}

/// The library's tri-state filters.
#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Eq, Debug)]
pub struct LibraryFilters {
    pub downloaded: TriState,
    pub unread: TriState,
    pub started: TriState,
    pub bookmarked: TriState,
    pub completed: TriState,
    pub tracked: TriState,
    #[serde(default)]
    pub suggestive: TriState,
}

impl LibraryFilters {
    /// How many filters are set (not Ignore).
    pub fn active(&self) -> usize {
        [
            self.downloaded,
            self.unread,
            self.started,
            self.bookmarked,
            self.completed,
            self.tracked,
            self.suggestive,
        ]
        .iter()
        .filter(|s| **s != TriState::Ignore)
        .count()
    }
}

impl Prefs {
    /// Height percentage used by the vertical edge scrubber (`0` resolves to `75`).
    pub fn scrubber_height(&self) -> u8 {
        if self.scrubber_height_pct == 0 {
            75
        } else {
            self.scrubber_height_pct.clamp(40, 100)
        }
    }

    /// Whether a configurable reader bottom bar group is visible.
    pub fn reader_bar_shows(&self, btn: ReaderBarButton) -> bool {
        !self.reader_bar_hidden.contains(&btn)
    }

    /// Tap zone preset for long strip (vertical) reading mode; defaults to Disabled.
    pub fn vertical_tap_zones(&self) -> TapZonePreset {
        self.vertical_tap_zones.unwrap_or(TapZonePreset::Disabled)
    }
}

#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum DohProvider {
    #[default]
    Off,
    Cloudflare,
    Google,
    Quad9,
    AdGuard,
    Custom,
}

pub fn parse_bootstrap_ips(raw: &str) -> Vec<String> {
    raw.split(|c: char| c == ',' || c.is_whitespace())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

impl DohProvider {
    pub fn preset_config(&self, custom_url: &str, custom_bootstrap: &str) -> (String, Vec<String>) {
        match self {
            DohProvider::Off => (String::new(), Vec::new()),
            DohProvider::Cloudflare => (
                "https://cloudflare-dns.com/dns-query".into(),
                vec!["1.1.1.1".into(), "1.0.0.1".into()],
            ),
            DohProvider::Google => (
                "https://dns.google/dns-query".into(),
                vec!["8.8.8.8".into(), "8.8.4.4".into()],
            ),
            DohProvider::Quad9 => (
                "https://dns.quad9.net/dns-query".into(),
                vec!["9.9.9.9".into(), "149.112.112.112".into()],
            ),
            DohProvider::AdGuard => (
                "https://dns.adguard-dns.com/dns-query".into(),
                vec!["94.140.14.14".into(), "94.140.15.15".into()],
            ),
            DohProvider::Custom => (
                custom_url.trim().to_string(),
                parse_bootstrap_ips(custom_bootstrap),
            ),
        }
    }
}

#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum SourceRating {
    #[default]
    Normal,
    Mixed,
    Nsfw,
}

#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum ContentFilter {
    Safe,
    #[default]
    Mixed,
    All,
}

impl ContentFilter {
    pub fn allows(self, nsfw: bool, mixed: bool) -> bool {
        match self {
            ContentFilter::Safe => !nsfw && !mixed,
            ContentFilter::Mixed => !nsfw,
            ContentFilter::All => true,
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_solver_timeout() -> u32 {
    60
}

fn default_torrserver_port() -> u16 {
    crate::torrserver::DEFAULT_PORT
}

#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum ZoomStartPosition {
    #[default]
    Automatic,
    Left,
    Right,
    Center,
}

#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum FlashColor {
    #[default]
    Black,
    White,
    WhiteAndBlack,
}

fn default_flash_duration() -> u32 {
    250
}

fn default_flash_interval() -> u32 {
    1
}

fn default_wheel_sensitivity() -> u8 {
    100
}

fn default_preload_size() -> u8 {
    4
}

fn default_autoscroll_tenths() -> u8 {
    30
}

#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum PageLayout {
    #[default]
    Single,
    Double,
    Automatic,
}

#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum DoubleTapAnimSpeed {
    #[default]
    Normal,
    Fast,
    Off,
}

impl DoubleTapAnimSpeed {
    pub fn duration_secs(self) -> f32 {
        match self {
            DoubleTapAnimSpeed::Normal => 0.50,
            DoubleTapAnimSpeed::Fast => 0.25,
            DoubleTapAnimSpeed::Off => 0.0,
        }
    }
}

fn locale_is_japanese(locale: &str) -> bool {
    let first = locale
        .split(':')
        .find(|s| !s.trim().is_empty())
        .unwrap_or_default()
        .trim();
    let lang = first.split(['_', '-', '.', '@']).next().unwrap_or_default();
    lang.eq_ignore_ascii_case("ja") || lang.eq_ignore_ascii_case("jpn")
}

/// True when the system locale is Japanese (`ja*`).
pub fn system_is_japanese() -> bool {
    for key in ["LC_ALL", "LC_MESSAGES", "LANGUAGE", "LANG"] {
        if let Ok(val) = std::env::var(key)
            && !val.trim().is_empty()
        {
            return locale_is_japanese(&val);
        }
    }
    false
}

pub fn default_sidebar_icons() -> bool {
    !system_is_japanese()
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Prefs {
    /// Unset means sized for this machine.
    #[serde(default)]
    pub host_heap_mb: Option<u32>,
    #[serde(default)]
    pub density: Density,
    #[serde(default)]
    pub theme_mode: ThemeMode,
    #[serde(default)]
    pub app_theme: String,
    #[serde(default)]
    pub pure_black: bool,
    #[serde(default)]
    pub custom_theme: CustomTheme,
    #[serde(default)]
    pub reader_filter: ReaderFilter,
    #[serde(default)]
    pub reader_background: ReaderBackground,
    #[serde(default)]
    pub show_page_number: bool,
    #[serde(default)]
    pub page_number_position: PageNumberPosition,
    #[serde(default)]
    pub image_scale: ImageScale,
    /// Horizontal margin on each side in vertical mode as a percentage (0..=25).
    #[serde(default)]
    pub webtoon_side_padding: u8,
    #[serde(default)]
    pub vertical_reader: bool,
    /// Paged mode turns pages right to left, as most manga reads.
    #[serde(default = "default_true")]
    pub right_to_left: bool,
    /// Paged mode shows two pages side by side when neither is a wide spread.
    #[serde(default)]
    pub double_page: bool,
    /// Paged layout mode: single page, double page, or automatic (based on window orientation).
    #[serde(default)]
    pub page_layout: PageLayout,
    /// Swaps left/right order inside double-page spreads.
    #[serde(default)]
    pub invert_double_pages: bool,
    /// When zoomed in, tapping or pressing turn keys pans across the page before turning.
    #[serde(default = "default_true")]
    pub navigate_to_pan: bool,
    /// Animation speed for double-tap zoom transitions.
    #[serde(default)]
    pub double_tap_anim_speed: DoubleTapAnimSpeed,
    /// How many upcoming pages stay decoded ahead of the current page (`4..=20`).
    #[serde(default = "default_preload_size")]
    pub preload_size: u8,
    /// Place exported/saved pages in a subfolder named after the series.
    #[serde(default)]
    pub folder_per_manga: bool,
    /// Show a brief reading mode toast when opening the reader.
    #[serde(default = "default_true")]
    pub show_reading_mode: bool,
    /// Double-tap to zoom in long-strip mode.
    #[serde(default = "default_true")]
    pub webtoon_double_tap_zoom: bool,
    /// Prevent zooming below 100% width in long-strip mode.
    #[serde(default)]
    pub webtoon_disable_zoom_out: bool,
    /// Split wide pages vertically in long-strip mode.
    #[serde(default)]
    pub split_wide_vertical: bool,
    /// Invert split half order in long-strip mode.
    #[serde(default)]
    pub split_wide_vertical_invert: bool,
    /// Automatically switch tall strips and webtoon metadata series to long-strip mode.
    #[serde(default = "default_true")]
    pub detect_webtoons: bool,
    /// Auto-scroll step or viewport pass interval in tenths of a second (`5..=150`).
    #[serde(default = "default_autoscroll_tenths")]
    pub autoscroll_interval_tenths: u8,
    /// Smoothly scroll in long-strip mode while auto-scrolling.
    #[serde(default = "default_true")]
    pub smooth_auto_scroll: bool,
    /// Space in px between side-by-side pages (double mode) and stacked pages (vertical mode).
    #[serde(default)]
    pub page_gap: u32,
    /// Default page zoom, for series without their own
    #[serde(default)]
    pub reader_zoom: Option<f32>,
    /// How far the reader's wheel goes, in percent
    #[serde(default)]
    pub wheel_percent: Option<u32>,
    /// Hidden scanlators' chapters don't count as new or read
    #[serde(default)]
    pub skip_hidden_scanlators: bool,
    #[serde(default)]
    pub scrubber_position: ScrubberPosition,
    /// Vertical edge scrubber height as a percentage (0 = default 75, clamped 40..=100).
    #[serde(default)]
    pub scrubber_height_pct: u8,
    #[serde(default)]
    pub tap_zones: TapZonePreset,
    #[serde(default)]
    pub tap_zones_seen: bool,
    #[serde(default)]
    pub vertical_tap_zones: Option<TapZonePreset>,
    #[serde(default)]
    pub tap_invert: TapInvert,
    #[serde(default)]
    pub vertical_tap_invert: TapInvert,
    #[serde(default)]
    pub tap_zones_always_show: bool,
    /// Custom tap zones serialized as `"r:kind:l,t,r,b;..."` (or a legacy 9-cell `p`/`n`/`m` grid).
    #[serde(default)]
    pub custom_tap_zones: String,
    /// Paged single-page mode shows wide spreads one half at a time.
    #[serde(default)]
    pub split_wide_pages: bool,
    /// Shows the other half of a split spread first.
    #[serde(default)]
    pub split_wide_invert: bool,
    /// Trims plain white or black page margins in paged mode.
    #[serde(default)]
    pub crop_borders_paged: bool,
    /// Trims plain white or black page margins in long strip mode.
    #[serde(default)]
    pub crop_borders_vertical: bool,
    /// Lets the screen dim and lock while the reader is open (it's kept on by default).
    #[serde(default)]
    pub allow_screen_sleep: bool,
    /// Advancing skips chapters already marked read.
    #[serde(default)]
    pub skip_read: bool,
    /// Advancing skips chapters hidden by the active series chapter filter.
    #[serde(default = "default_true")]
    pub skip_filtered: bool,
    /// Advancing skips chapters with a repeated number.
    #[serde(default)]
    pub skip_dupe: bool,
    /// In paged mode, scroll wheel turns pages smoothly when unzoomed.
    #[serde(default)]
    pub wheel_turn_pages: bool,
    /// Scroll wheel page-turn sensitivity percentage (`25..=200`, default `100`).
    #[serde(default = "default_wheel_sensitivity")]
    pub wheel_turn_sensitivity: u8,
    /// Reverses scroll wheel page-turn direction.
    #[serde(default)]
    pub wheel_turn_invert: bool,
    /// Animate horizontal slide transitions between pages in paged mode.
    #[serde(default = "default_true")]
    pub page_transitions: bool,
    /// Always show a chapter transition card between chapters in paged mode.
    #[serde(default = "default_true")]
    pub show_chapter_transition: bool,
    #[serde(default)]
    pub reader_bar_position: ReaderBarPosition,
    /// Custom reader toolbar width in logical pixels (`0` = automatic).
    #[serde(default)]
    pub reader_bar_width: u16,
    /// Custom reader toolbar height in logical pixels (`0` = automatic).
    #[serde(default)]
    pub reader_bar_height: u16,
    /// Custom vertical (Left/Right) reader toolbar width in logical pixels (`0` = automatic).
    #[serde(default)]
    pub reader_bar_vertical_width: u16,
    /// Custom vertical (Left/Right) reader toolbar height in logical pixels (`0` = automatic).
    #[serde(default)]
    pub reader_bar_vertical_height: u16,
    #[serde(default)]
    pub reader_bar_hidden: Vec<ReaderBarButton>,
    #[serde(default)]
    pub sidebar_collapsed: bool,
    /// Sidebar nav rows show icons in place of the kanji labels.
    #[serde(default = "default_sidebar_icons")]
    pub sidebar_icons: bool,
    /// Reopens the window maximized if it was closed that way.
    #[serde(default)]
    pub window_maximized: bool,
    /// Position and size of the windowed window, as x, y, width, height.
    #[serde(default)]
    pub window_rect: Option<[f32; 4]>,
    /// Pick the library category from the dial instead of the tab strip.
    #[serde(default)]
    pub category_dial: bool,
    /// Each category keeps its own library sort instead of sharing the global one.
    #[serde(default)]
    pub categorized_display: bool,
    #[serde(default)]
    pub auto_download: bool,
    /// Deletes a chapter's download when it's marked read.
    #[serde(default)]
    pub remove_after_read: bool,
    /// Deletes bookmarked chapters too, when remove_after_read is on.
    #[serde(default)]
    pub remove_bookmarked: bool,
    /// Categories whose downloads are kept, even when remove_after_read is on.
    #[serde(default)]
    pub remove_exclude_categories: Vec<i64>,
    /// How many chapters before the read one to also remove, when remove_after_read is on.
    #[serde(default)]
    pub remove_after_read_offset: i64,
    /// Downloads only unread chapters, when auto-download is on.
    #[serde(default)]
    pub auto_download_unread_only: bool,
    /// Pushes each linked tracker's progress after reading.
    #[serde(default)]
    pub auto_update_track: bool,
    /// Automatically updates or prompts linked trackers when manually marking chapters read.
    #[serde(default)]
    pub auto_update_track_on_mark_read: AutoTrackOnMarkRead,
    /// Disables fetching latest remote progress before pushing tracker updates.
    #[serde(default)]
    pub no_smart_track_sync: bool,
    /// Automatically links signed-in trackers on exact title match when adding a series.
    #[serde(default)]
    pub track_on_add: bool,
    /// Categories auto-download is limited to; empty means every category.
    #[serde(default)]
    pub auto_download_include: Vec<i64>,
    /// Categories auto-download never touches.
    #[serde(default)]
    pub auto_download_exclude: Vec<i64>,
    /// Only for series in `auto_categories`
    #[serde(default)]
    pub auto_by_category: bool,
    #[serde(default)]
    pub auto_categories: Vec<i64>,
    /// Chapters downloading at once; 0 means one.
    #[serde(default)]
    pub download_slots: u32,
    /// Download cap in KiB/s, 0 for none.
    #[serde(default)]
    pub download_speed_limit: i64,
    /// Number of upcoming unread chapters to queue when reading a downloaded chapter; 0 is off.
    #[serde(default)]
    pub download_ahead: u32,
    /// Appends a short hash of the chapter URL to downloaded folder and CBZ names.
    #[serde(default)]
    pub download_filename_hash: bool,
    #[serde(default)]
    pub fonts: std::collections::HashMap<String, String>,
    #[serde(default)]
    pub reader_fullscreen: bool,
    #[serde(default)]
    pub chapters_oldest_first: bool,
    #[serde(default)]
    pub updates_off: bool,
    /// Library update interval in hours; 0 checks every launch.
    #[serde(default)]
    pub library_update_interval_hours: i64,
    /// When the library last checked for new chapters.
    #[serde(default)]
    pub library_update_check: i64,
    /// Categories the library update is limited to; empty means every category.
    #[serde(default)]
    pub library_update_include: Vec<i64>,
    /// Categories the library update never touches.
    #[serde(default)]
    pub library_update_exclude: Vec<i64>,
    /// Skip checking series that already have unread chapters.
    #[serde(default)]
    pub update_skip_unread: bool,
    /// Skip checking series that haven't been started yet.
    #[serde(default)]
    pub update_skip_unstarted: bool,
    /// Skip checking series whose publication status is Completed.
    #[serde(default)]
    pub update_skip_completed: bool,
    /// Hides the unread updates badge on the Updates sidebar tab.
    #[serde(default)]
    pub hide_updates_badge: bool,
    /// No cover behind the series header.
    #[serde(default)]
    pub hide_cover_hero: bool,
    /// The source's icon in the bottom right of Library covers
    #[serde(default)]
    pub cover_source_icon: bool,
    #[serde(default)]
    pub last_update_check: i64,
    #[serde(default)]
    pub dismissed_update: String,
    #[serde(default)]
    pub ext_updates_off: bool,
    #[serde(default)]
    pub last_ext_update_check: i64,
    #[serde(default)]
    pub source_order: Vec<String>,
    /// Packages of the extensions kept at the top of the sidebar and the installed list
    #[serde(default)]
    pub pinned: Vec<String>,
    /// What a migration leaves behind, and whether it deletes the old downloads
    #[serde(default)]
    pub migrate_skip_chapters: bool,
    #[serde(default)]
    pub migrate_skip_categories: bool,
    #[serde(default)]
    pub migrate_delete_downloads: bool,
    /// Empty means the default folder inside Nano's data.
    #[serde(default)]
    pub download_dir: String,
    #[serde(default)]
    pub download_format: crate::downloads::Format,
    /// Sources, and pages from each, downloaded at once
    #[serde(default)]
    pub download_sources: Option<u32>,
    #[serde(default)]
    pub download_pages: Option<u32>,
    /// When the library was last checked for chapters
    #[serde(default)]
    pub last_chapter_check: i64,
    /// Only check for chapters from the button
    #[serde(default)]
    pub launch_check_off: bool,
    /// Source ids and category orders left out of every check
    #[serde(default)]
    pub paused_sources: Vec<String>,
    #[serde(default)]
    pub paused_categories: Vec<i64>,
    /// Where NSFW sources are hidden.
    #[serde(default)]
    pub nsfw: Nsfw,
    /// Ids of the sources the repos flag as NSFW, remembered so they stay hidden after their extension is removed.
    #[serde(default)]
    pub nsfw_sources: Vec<String>,
    /// Same, for sources in extensions that mix 18+ content in with the rest.
    #[serde(default)]
    pub mixed_sources: Vec<String>,
    /// User-chosen per-source content rating overrides (`source_id -> rating`), taking precedence over repo flags.
    #[serde(default)]
    pub source_ratings: std::collections::HashMap<String, SourceRating>,
    /// Categories marked NSFW, by their `order`.
    #[serde(default)]
    pub nsfw_categories: Vec<i64>,
    /// The library sort mode.
    #[serde(default)]
    pub library_sort: LibrarySort,
    /// How the library groups its series.
    #[serde(default)]
    pub library_group: LibraryGroup,
    /// Sorts ascending; false keeps the newest first.
    #[serde(default)]
    pub library_sort_asc: bool,
    /// A sort (type and ascending) per category, keyed by its `order`. Used only when `categorized_display` is on.
    #[serde(default)]
    pub category_sorts: std::collections::HashMap<i64, (LibrarySort, bool)>,
    /// Local display order of library tabs (`ALL_CATEGORY`, `DEFAULT_CATEGORY`, and custom category
    /// order slots). Empty uses `[All, Default, ...custom]`.
    #[serde(default)]
    pub category_tab_order: Vec<i64>,
    /// Seed for the Random sort, refreshed each time it's picked.
    #[serde(default)]
    pub library_random_seed: i64,
    /// The library's tri-state filters.
    #[serde(default)]
    pub library_filters: LibraryFilters,
    /// Card or row layout for the library grid/list.
    #[serde(default)]
    pub library_display_mode: LibraryDisplayMode,
    /// Which cover/row badges appear on library series.
    #[serde(default)]
    pub library_badges: LibraryBadges,
    /// Shows quick source buttons in the Library header beside the series and unread count.
    #[serde(default)]
    pub library_source_buttons: bool,
    /// Limits Library header source buttons to pinned sources when `library_source_buttons` is enabled.
    #[serde(default)]
    pub library_source_buttons_pinned_only: bool,
    /// Hides the Continue Reading bar at the top of the Library.
    #[serde(default)]
    pub hide_continue_reading: bool,
    /// Initial screen or category id to open on launch (`""` = Library All).
    #[serde(default)]
    pub start_on: String,
    /// Displays only custom names for Komga sources (`Komga (Custom)` -> `Custom`).
    #[serde(default)]
    pub hide_komga_source_name: bool,
    /// Pauses history, read marks, and tracker syncing across all sources.
    #[serde(default)]
    pub incognito: bool,
    /// Source IDs hidden from Browse, sidebar, and global search.
    #[serde(default)]
    pub disabled_sources: Vec<String>,
    /// Repo URLs skipped when loading or refreshing extension indexes.
    #[serde(default)]
    pub disabled_repos: Vec<String>,
    /// Extension package names with per-extension incognito mode active.
    #[serde(default)]
    pub incognito_extensions: Vec<String>,
    /// Extension package names whose trust was revoked.
    #[serde(default)]
    pub untrusted_extensions: Vec<String>,
    /// Enables verbose/HTTP debug logging inside the in-app log viewer.
    #[serde(default)]
    pub verbose_logging: bool,
    /// Overrides the extension host's default HTTP User-Agent string when non-empty.
    #[serde(default)]
    pub custom_user_agent: String,
    /// DNS-over-HTTPS provider preset for the extension host.
    #[serde(default)]
    pub doh_provider: DohProvider,
    /// Custom RFC 8484 DNS-over-HTTPS endpoint URL used when `doh_provider == DohProvider::Custom`.
    #[serde(default)]
    pub doh_custom_url: String,
    /// Comma/space-separated bootstrap IP addresses for custom DoH lookup.
    #[serde(default)]
    pub doh_bootstrap: String,
    /// Enables trying FlareSolverr/Byparr before falling back to the challenge webview.
    #[serde(default = "default_true")]
    pub solver_enabled: bool,
    /// Timeout in seconds sent to FlareSolverr/Byparr (`15..=300`).
    #[serde(default = "default_solver_timeout")]
    pub solver_timeout_secs: u32,
    /// Enables auto-starting the built-in TorrServer process when an extension requests it.
    #[serde(default = "default_true")]
    pub torrserver_enabled: bool,
    /// Loopback HTTP port used by the built-in TorrServer process (`1024..=65535`).
    #[serde(default = "default_torrserver_port")]
    pub torrserver_port: u16,
    /// Tri-state content filter for extension repos and catalog (`Safe`, `Mixed`, `All`).
    #[serde(default)]
    pub content_filter: ContentFilter,
    /// When enabled, also applies `content_filter` to already-installed sources and extensions.
    #[serde(default)]
    pub content_filter_installed: bool,
    /// Where zoomed paged images start on each page turn.
    #[serde(default)]
    pub zoom_start: ZoomStartPosition,
    /// Flash the screen briefly on page turns (for e-ink displays).
    #[serde(default)]
    pub flash_on_page_change: bool,
    /// Duration of the e-ink page-turn flash in milliseconds (`100..=1000`).
    #[serde(default = "default_flash_duration")]
    pub flash_duration_ms: u32,
    /// How often (every N page turns) the e-ink flash triggers (`1..=10`).
    #[serde(default = "default_flash_interval")]
    pub flash_interval: u32,
    /// Color sequence used for the e-ink page-turn flash.
    #[serde(default)]
    pub flash_color: FlashColor,
    /// Allow long-press / right-click on a reader page to open the page actions menu.
    #[serde(default = "default_true")]
    pub long_tap_menu: bool,
    /// Folder where reader page/spread exports are written. Empty defaults to the user's Downloads folder.
    #[serde(default)]
    pub export_dir: String,
    /// Skip background library update ticks when system CPU pressure is high (for example during a game).
    #[serde(default = "default_true")]
    pub background_skip_busy: bool,
    /// Start a SyncYomi sync when returning to the Nano-Tail window.
    #[serde(default)]
    pub sync_on_focus: bool,
    /// Show a desktop notification when library update checks find new chapters.
    #[serde(default)]
    pub update_notifications: bool,
    /// Keep Nano-Tail running in the system tray when closing the main window.
    #[serde(default)]
    pub close_to_tray: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            host_heap_mb: Default::default(),
            reader_zoom: None,
            wheel_percent: None,
            skip_hidden_scanlators: false,
            density: Default::default(),
            theme_mode: Default::default(),
            app_theme: Default::default(),
            pure_black: Default::default(),
            custom_theme: Default::default(),
            reader_filter: Default::default(),
            reader_background: Default::default(),
            show_page_number: Default::default(),
            page_number_position: Default::default(),
            image_scale: Default::default(),
            webtoon_side_padding: Default::default(),
            vertical_reader: Default::default(),
            right_to_left: true,
            double_page: Default::default(),
            page_layout: PageLayout::Single,
            invert_double_pages: false,
            navigate_to_pan: true,
            double_tap_anim_speed: DoubleTapAnimSpeed::Normal,
            preload_size: 4,
            folder_per_manga: false,
            show_reading_mode: true,
            webtoon_double_tap_zoom: true,
            webtoon_disable_zoom_out: false,
            split_wide_vertical: false,
            split_wide_vertical_invert: false,
            detect_webtoons: true,
            autoscroll_interval_tenths: 30,
            smooth_auto_scroll: true,
            page_gap: Default::default(),
            scrubber_position: Default::default(),
            scrubber_height_pct: Default::default(),
            tap_zones: Default::default(),
            tap_zones_seen: Default::default(),
            vertical_tap_zones: Default::default(),
            tap_invert: Default::default(),
            vertical_tap_invert: Default::default(),
            tap_zones_always_show: Default::default(),
            custom_tap_zones: Default::default(),
            split_wide_pages: Default::default(),
            split_wide_invert: Default::default(),
            crop_borders_paged: Default::default(),
            crop_borders_vertical: Default::default(),
            allow_screen_sleep: Default::default(),
            skip_read: Default::default(),
            skip_filtered: true,
            skip_dupe: Default::default(),
            wheel_turn_pages: Default::default(),
            wheel_turn_sensitivity: 100,
            wheel_turn_invert: Default::default(),
            page_transitions: true,
            show_chapter_transition: true,
            reader_bar_position: Default::default(),
            reader_bar_width: 0,
            reader_bar_height: 0,
            reader_bar_vertical_width: 0,
            reader_bar_vertical_height: 0,
            reader_bar_hidden: Default::default(),
            sidebar_collapsed: Default::default(),
            sidebar_icons: default_sidebar_icons(),
            window_maximized: Default::default(),
            window_rect: Default::default(),
            category_dial: Default::default(),
            categorized_display: Default::default(),
            auto_download: Default::default(),
            remove_after_read: Default::default(),
            remove_bookmarked: Default::default(),
            remove_exclude_categories: Default::default(),
            remove_after_read_offset: Default::default(),
            auto_download_unread_only: Default::default(),
            auto_update_track: Default::default(),
            auto_update_track_on_mark_read: Default::default(),
            no_smart_track_sync: Default::default(),
            track_on_add: Default::default(),
            auto_download_include: Default::default(),
            auto_download_exclude: Default::default(),
            auto_by_category: false,
            auto_categories: Default::default(),
            download_slots: Default::default(),
            download_speed_limit: Default::default(),
            download_ahead: Default::default(),
            download_filename_hash: Default::default(),
            fonts: Default::default(),
            reader_fullscreen: Default::default(),
            chapters_oldest_first: Default::default(),
            hide_cover_hero: Default::default(),
            cover_source_icon: false,
            updates_off: Default::default(),
            ext_updates_off: false,
            library_update_interval_hours: Default::default(),
            library_update_check: Default::default(),
            library_update_include: Default::default(),
            library_update_exclude: Default::default(),
            update_skip_unread: Default::default(),
            update_skip_unstarted: Default::default(),
            update_skip_completed: Default::default(),
            hide_updates_badge: Default::default(),
            last_update_check: Default::default(),
            last_ext_update_check: Default::default(),
            dismissed_update: Default::default(),
            source_order: Default::default(),
            pinned: Default::default(),
            migrate_skip_chapters: Default::default(),
            migrate_skip_categories: Default::default(),
            migrate_delete_downloads: Default::default(),
            download_dir: Default::default(),
            download_format: Default::default(),
            download_sources: None,
            download_pages: None,
            last_chapter_check: 0,
            launch_check_off: false,
            paused_sources: Default::default(),
            paused_categories: Default::default(),
            nsfw: Default::default(),
            nsfw_sources: Default::default(),
            mixed_sources: Default::default(),
            source_ratings: Default::default(),
            nsfw_categories: Default::default(),
            library_sort: Default::default(),
            library_group: Default::default(),
            library_sort_asc: Default::default(),
            category_sorts: Default::default(),
            category_tab_order: Default::default(),
            library_random_seed: Default::default(),
            library_filters: Default::default(),
            library_display_mode: Default::default(),
            library_badges: Default::default(),
            library_source_buttons: false,
            library_source_buttons_pinned_only: false,
            hide_continue_reading: false,
            start_on: String::new(),
            hide_komga_source_name: false,
            incognito: Default::default(),
            disabled_sources: Default::default(),
            disabled_repos: Default::default(),
            incognito_extensions: Default::default(),
            untrusted_extensions: Default::default(),
            verbose_logging: Default::default(),
            custom_user_agent: Default::default(),
            doh_provider: Default::default(),
            doh_custom_url: Default::default(),
            doh_bootstrap: Default::default(),
            solver_enabled: true,
            solver_timeout_secs: 60,
            torrserver_enabled: true,
            torrserver_port: crate::torrserver::DEFAULT_PORT,
            content_filter: ContentFilter::Mixed,
            content_filter_installed: false,
            zoom_start: ZoomStartPosition::Automatic,
            flash_on_page_change: false,
            flash_duration_ms: 250,
            flash_interval: 1,
            flash_color: FlashColor::Black,
            long_tap_menu: true,
            export_dir: Default::default(),
            background_skip_busy: true,
            sync_on_focus: false,
            update_notifications: false,
            close_to_tray: false,
        }
    }
}

pub fn default_export_dir() -> PathBuf {
    std::env::var_os("XDG_DOWNLOAD_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|h| h.join("Downloads")))
        .unwrap_or_else(|| crate::data_dir().join("saved"))
}

pub fn resolve_export_dir(configured: &str) -> PathBuf {
    resolve_export_dir_with(
        configured,
        std::env::home_dir().as_deref(),
        default_export_dir(),
    )
}

fn resolve_export_dir_with(configured: &str, home: Option<&Path>, default: PathBuf) -> PathBuf {
    let trimmed = configured.trim();
    if trimmed.is_empty() {
        return default;
    }
    if trimmed == "~" {
        return home.map(Path::to_path_buf).unwrap_or(default);
    }
    if let Some(rest) = trimmed
        .strip_prefix("~/")
        .or_else(|| trimmed.strip_prefix("~\\"))
        && let Some(h) = home
    {
        return h.join(rest);
    }
    crate::portable::resolve(trimmed)
}

impl Prefs {
    pub fn set_reader_bar_position(&mut self, pos: ReaderBarPosition) {
        self.reader_bar_position = pos;
    }

    pub fn reader_bar_size(&self) -> (u16, u16) {
        if self.reader_bar_position.is_vertical() {
            (
                self.reader_bar_vertical_width,
                self.reader_bar_vertical_height,
            )
        } else {
            (self.reader_bar_width, self.reader_bar_height)
        }
    }

    pub fn set_reader_bar_width(&mut self, w: u16) {
        if self.reader_bar_position.is_vertical() {
            self.reader_bar_vertical_width = w;
        } else {
            self.reader_bar_width = w;
        }
    }

    pub fn set_reader_bar_height(&mut self, h: u16) {
        if self.reader_bar_position.is_vertical() {
            self.reader_bar_vertical_height = h;
        } else {
            self.reader_bar_height = h;
        }
    }

    pub fn reset_reader_bar_size(&mut self) {
        if self.reader_bar_position.is_vertical() {
            self.reader_bar_vertical_width = 0;
            self.reader_bar_vertical_height = 0;
        } else {
            self.reader_bar_width = 0;
            self.reader_bar_height = 0;
        }
    }

    pub fn reader_bar_size_for_position(&self) -> (Option<f32>, Option<f32>) {
        let (w_min, w_max, h_min, h_max) = reader_bar_size_bounds(self.reader_bar_position);
        let (raw_w, raw_h) = self.reader_bar_size();
        let w = (raw_w >= w_min && raw_w <= w_max).then_some(raw_w as f32);
        let h = (raw_h >= h_min && raw_h <= h_max).then_some(raw_h as f32);
        (w, h)
    }

    #[cfg(test)]
    pub fn reader_bar_width_px(&self) -> Option<f32> {
        (self.reader_bar_width > 0).then(|| {
            self.reader_bar_width
                .clamp(READER_BAR_WIDTH_MIN, READER_BAR_WIDTH_MAX) as f32
        })
    }

    #[cfg(test)]
    pub fn reader_bar_height_px(&self) -> Option<f32> {
        (self.reader_bar_height > 0).then(|| {
            self.reader_bar_height
                .clamp(READER_BAR_HEIGHT_MIN, READER_BAR_HEIGHT_MAX) as f32
        })
    }

    pub fn wheel_sensitivity(&self) -> u8 {
        if self.wheel_turn_sensitivity == 0 {
            100
        } else {
            self.wheel_turn_sensitivity.clamp(25, 200)
        }
    }

    pub fn preload_size_clamped(&self) -> u8 {
        if self.preload_size == 0 {
            4
        } else {
            self.preload_size.clamp(4, 20)
        }
    }

    pub fn autoscroll_interval_secs(&self) -> f32 {
        let tenths = if self.autoscroll_interval_tenths == 0 {
            30
        } else {
            self.autoscroll_interval_tenths
        };
        tenths.clamp(5, 150) as f32 / 10.0
    }

    pub fn toggle_pin(&mut self, pkg: &str) {
        flip(&mut self.pinned, pkg.into());
    }

    /// Whether checks for new chapters leave this series out
    pub fn pauses(&self, s: &Series) -> bool {
        self.paused_sources.contains(&s.source)
            || s.categories
                .iter()
                .any(|c| self.paused_categories.contains(c))
    }

    /// Whether a series' new chapters download by themselves
    pub fn downloads(&self, s: &Series) -> bool {
        s.auto_download
            .unwrap_or_else(|| self.auto_downloads(&s.categories))
    }

    /// The same, before the series' own choice
    pub fn auto_downloads(&self, categories: &[i64]) -> bool {
        let categories = if categories.is_empty() {
            &[NO_CATEGORY]
        } else {
            categories
        };
        self.auto_download
            && (!self.auto_by_category
                || categories.iter().any(|c| self.auto_categories.contains(c)))
    }

    pub fn toggle_source_disabled(&mut self, id: &str) {
        match self.disabled_sources.iter().position(|s| s == id) {
            Some(i) => _ = self.disabled_sources.remove(i),
            None => self.disabled_sources.push(id.into()),
        }
    }

    pub fn set_source_disabled(&mut self, id: &str, disabled: bool) {
        if disabled {
            if !self.disabled_sources.iter().any(|s| s == id) {
                self.disabled_sources.push(id.into());
            }
        } else {
            self.disabled_sources.retain(|s| s != id);
        }
    }

    pub fn effective_source_rating(&self, source: &str) -> SourceRating {
        if let Some(&rating) = self.source_ratings.get(source) {
            return rating;
        }
        if self.nsfw_sources.iter().any(|s| s == source) {
            SourceRating::Nsfw
        } else if self.mixed_sources.iter().any(|s| s == source) {
            SourceRating::Mixed
        } else {
            SourceRating::Normal
        }
    }

    pub fn set_source_rating(&mut self, source: &str, rating: SourceRating) {
        self.source_ratings.insert(source.to_string(), rating);
    }

    pub fn toggle_repo_disabled(&mut self, url: &str) {
        match self.disabled_repos.iter().position(|r| r == url) {
            Some(i) => _ = self.disabled_repos.remove(i),
            None => self.disabled_repos.push(url.into()),
        }
    }

    pub fn toggle_incognito_ext(&mut self, pkg: &str) {
        match self.incognito_extensions.iter().position(|p| p == pkg) {
            Some(i) => _ = self.incognito_extensions.remove(i),
            None => self.incognito_extensions.push(pkg.into()),
        }
    }

    pub fn is_incognito(&self, pkg: Option<&str>) -> bool {
        self.incognito
            || pkg
                .is_some_and(|p| !p.is_empty() && self.incognito_extensions.iter().any(|x| x == p))
    }

    pub fn set_untrusted(&mut self, pkg: &str, untrusted: bool) {
        if untrusted {
            if !self.untrusted_extensions.iter().any(|p| p == pkg) {
                self.untrusted_extensions.push(pkg.into());
            }
        } else {
            self.untrusted_extensions.retain(|p| p != pkg);
        }
    }
}

/// Stands for series without a category, matching `DEFAULT_CATEGORY` for order-keyed categories.
pub const NO_CATEGORY: i64 = DEFAULT_CATEGORY;

/// Adds it, or takes it out if it's there.
pub fn flip<T: PartialEq>(list: &mut Vec<T>, item: T) {
    match list.iter().position(|i| *i == item) {
        Some(i) => _ = list.remove(i),
        None => list.push(item),
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Area {
    Library,
    Updates,
    History,
    Downloaded,
    Sources,
    Extensions,
    Bookmarks,
}

/// One switch per place NSFW can show up.
#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Nsfw {
    /// Hides everywhere, whatever the switches below say.
    pub all: bool,
    /// Counts sources from extensions that mix in 18+ content as NSFW too.
    pub mixed: bool,
    pub library: bool,
    pub updates: bool,
    pub history: bool,
    pub downloaded: bool,
    pub sources: bool,
    pub extensions: bool,
    pub bookmarks: bool,
}

impl Default for Nsfw {
    fn default() -> Self {
        Nsfw {
            all: false,
            mixed: true,
            library: false,
            updates: false,
            history: false,
            downloaded: false,
            sources: false,
            extensions: false,
            bookmarks: false,
        }
    }
}

impl Nsfw {
    pub fn get(&self, area: Area) -> bool {
        self.all
            || match area {
                Area::Library => self.library,
                Area::Updates => self.updates,
                Area::History => self.history,
                Area::Downloaded => self.downloaded,
                Area::Sources => self.sources,
                Area::Extensions => self.extensions,
                Area::Bookmarks => self.bookmarks,
            }
    }
}

#[derive(Serialize, Deserialize, Default, Clone)]
struct Data {
    #[serde(default)]
    series: Vec<Series>,
    #[serde(default)]
    languages: std::collections::HashMap<String, Vec<String>>,
    #[serde(default)]
    sites: std::collections::HashMap<String, Vec<String>>,
    #[serde(default)]
    zoom: Option<f32>,
    #[serde(default)]
    solver_url: String,
    #[serde(default)]
    page_cache_mb: Option<u32>,
    #[serde(flatten)]
    prefs: Prefs,
    #[serde(default)]
    sync: crate::sync::Config,
    #[serde(default)]
    repos: Vec<crate::extensions::Repo>,
    #[serde(default)]
    categories: Vec<Category>,
    /// Categories were added, renamed or removed here since the last sync.
    #[serde(default)]
    categories_changed: bool,
    /// Names deleted here, so a sync doesn't bring them back. Mihon's backup has no way to say "deleted".
    #[serde(default)]
    deleted_categories: Vec<String>,
    /// Server category UIDs deleted here, sent in `X-Sync-Deleted-Categories` until acknowledged.
    #[serde(default)]
    pending_deleted_category_uids: Vec<i64>,
    /// Categories (by `order`) whose new name the server lacks.
    #[serde(default)]
    renamed_categories: Vec<i64>,
    /// Tracker sign-ins, by Mihon's tracker id.
    #[serde(default)]
    trackers: std::collections::BTreeMap<i64, crate::track::Login>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SyncToastKind {
    Syncing,
    Done,
    Error,
}

#[derive(Clone)]
pub struct SyncToast {
    pub id: u64,
    pub kind: SyncToastKind,
    pub text: String,
}

#[derive(Clone)]
pub enum SyncStatus {
    Idle,
    Syncing(&'static str),
    Done(i64),
    Failed(String),
}

pub struct Store {
    path: PathBuf,
    db: Arc<Mutex<db::Db>>,
    history_undo_gen: u64,
    /// What was just removed from the library, for Undo, and when
    library_undo: Vec<Series>,
    library_undo_at: Instant,
    group_note: Option<GroupNote>,
    group_note_at: Instant,
    data: Data,
    saving: bool,
    dirty: bool,
    pub sync_status: SyncStatus,
    pub sync_run: u64,
    pub sync_toast: Option<SyncToast>,
    sync_toast_seq: u64,
    /// A sync was asked for while one was running
    sync_again: bool,
    /// Monotonic counter incremented on local category mutations so in-flight syncs don't clear newer changes.
    categories_gen: u64,
    /// Cached SyncYomi server capabilities for `(host, key)`.
    sync_caps: Option<(String, String, crate::sync::ServerCaps)>,
    /// The last tracker update that failed, shown on the series page.
    pub track_error: Option<String>,
    pub update: Option<crate::update::Update>,
    pub update_note: &'static str,
    history_undo: Vec<HistoryEntry>,
}

/// How long a removal can be undone
const UNDO_FOR: Duration = Duration::from_secs(8);

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

impl Store {
    /// Builds the database from a JSON copy of the library, and sets that file aside when it was the live one.
    fn rebuild_from(src: &Path, db_path: &Path, db: &mut db::Db, set_aside: bool) -> Option<Data> {
        let mut data = std::fs::read(src).ok().and_then(|b| {
            serde_json::from_slice::<Data>(&b)
                .map_err(|e| eprintln!("{}: {e}", src.display()))
                .ok()
        })?;
        for s in &mut data.series {
            s.migrate_read_marks();
            s.seed_chapter_progress();
        }
        // Built beside the real file and moved in once complete, so a crash can't leave half a library.
        let staging = db_path.with_extension("db.new");
        let _ = std::fs::remove_file(&staging);
        let built = {
            let mut tmp = db::Db::new(staging.clone());
            tmp.save(data.clone())
        };
        if let Err(e) = built {
            eprintln!("{}: {e}", staging.display());
            return Some(data);
        }
        if std::fs::rename(&staging, db_path).is_err() {
            return Some(data);
        }
        match db.load() {
            Ok(Some(stored)) => {
                if set_aside {
                    let _ = std::fs::rename(src, src.with_extension("json.pre-sqlite"));
                }
                Some(stored)
            }
            _ => Some(data),
        }
    }

    /// Puts the last good database back, copying it over the missing one.
    fn restore_backup(db_path: &Path, db: &mut db::Db) -> Option<Data> {
        let backup = db_path.with_extension("db.bak");
        std::fs::copy(&backup, db_path).ok()?;
        *db = db::Db::new(db_path.to_path_buf());
        match db.load() {
            Ok(Some(data)) => {
                eprintln!("{} restored from {}", db_path.display(), backup.display());
                Some(data)
            }
            _ => {
                *db = db::Db::new(db_path.to_path_buf());
                let _ = std::fs::remove_file(db_path);
                None
            }
        }
    }

    /// With no usable database, takes the library from the first copy that reads: library.json, the last backup, the copy kept at the upgrade.
    fn recover(path: &Path, db_path: &Path, db: &mut db::Db) -> Data {
        Self::rebuild_from(path, db_path, db, true)
            .or_else(|| Self::restore_backup(db_path, db))
            .or_else(|| {
                Self::rebuild_from(&path.with_extension("json.pre-sqlite"), db_path, db, false)
            })
            .unwrap_or_default()
    }

    /// Keeps an unreadable database, and its write-ahead log so that is not applied to the next one.
    fn set_aside(db_path: &Path) {
        for (from, to) in [
            ("db", "db.broken"),
            ("db-wal", "db.broken-wal"),
            ("db-shm", "db.broken-shm"),
        ] {
            let to = db_path.with_extension(to);
            let _ = std::fs::remove_file(&to);
            let _ = std::fs::rename(db_path.with_extension(from), to);
        }
    }

    /// A fresh copy of the database once per launch, so a bad one costs the last session and not the library.
    fn keep_a_backup(db_path: &Path) {
        let (from, to) = (db_path.to_path_buf(), db_path.with_extension("db.bak"));
        let run = move || {
            if let Err(e) = db::backup(&from, &to) {
                eprintln!("backup {}: {e}", to.display());
            }
        };
        if cfg!(test) {
            run();
        } else {
            std::thread::spawn(run);
        }
    }

    /// Ask before `load`, which would set a newer library aside.
    pub fn too_new(path: &Path) -> bool {
        db::too_new(&path.with_extension("db"))
    }

    pub fn load(path: PathBuf) -> Self {
        let db_path = path.with_extension("db");
        let mut db = db::Db::new(db_path.clone());
        let (mut data, loaded): (Data, bool) = match db.load() {
            Ok(Some(data)) => (data, true),
            Ok(None) => (Self::recover(&path, &db_path, &mut db), false),
            Err(e) => {
                eprintln!("{}: {e}", db_path.display());
                db = db::Db::new(db_path.clone());
                Self::set_aside(&db_path);
                (Self::recover(&path, &db_path, &mut db), false)
            }
        };
        if db_path.exists() {
            Self::keep_a_backup(&db_path);
        }
        for s in &mut data.series {
            s.migrate_read_marks();
        }
        if Self::dedup_category_orders(&mut data.categories) && db_path.exists() {
            let _ = db.save(data.clone());
        }
        if loaded && crate::covers::custom_dir_ready() {
            data.series.retain(Series::retained);
            let referenced: std::collections::HashSet<String> = data
                .series
                .iter()
                .filter_map(|s| s.custom_cover.clone())
                .collect();
            crate::covers::prune_custom_covers(&referenced);
        }
        if loaded {
            let keep: Vec<PathBuf> = data
                .series
                .iter()
                .flat_map(|s| {
                    s.page_bookmarks
                        .iter()
                        .filter_map(|b| crate::thumbs::path(&s.source, &b.chapter_url, b.page))
                })
                .collect();
            std::thread::spawn(move || crate::thumbs::prune(&keep));
        }
        Store {
            history_undo_gen: 0,
            library_undo: vec![],
            library_undo_at: Instant::now(),
            group_note: None,
            group_note_at: Instant::now(),
            path,
            db: Arc::new(Mutex::new(db)),
            data,
            saving: false,
            dirty: false,
            sync_again: false,
            categories_gen: 0,
            sync_caps: None,
            sync_status: SyncStatus::Idle,
            sync_run: 0,
            sync_toast: None,
            sync_toast_seq: 0,
            track_error: None,
            update: None,
            update_note: "",
            history_undo: vec![],
        }
    }

    /// Persists background update timestamps and chapter lists without touching reading state or sync snapshots.
    pub(crate) fn save_background_update(
        data_dir: &Path,
        checked_at: i64,
        updated_chapters: &[(String, String, Vec<Value>)],
    ) -> Result<(), String> {
        db::save_background_update(&data_dir.join("library.db"), checked_at, updated_chapters)
            .map_err(|e| e.to_string())
    }

    pub fn get(&self, source: &str, url: &str) -> Option<&Series> {
        find_series(&self.data.series, source, url).map(|ix| &self.data.series[ix])
    }

    /// None puts the series back on the default zoom.
    pub fn set_reader_zoom(
        &mut self,
        source: &str,
        url: &str,
        zoom: Option<f32>,
        cx: &mut Context<Self>,
    ) {
        if let Some(ix) = find_series(&self.data.series, source, url) {
            self.data.series[ix].reader_zoom = zoom;
            self.save_soon(cx);
            cx.notify();
        }
    }

    /// None goes back to following Settings.
    pub fn set_auto_download(
        &mut self,
        source: &str,
        url: &str,
        choice: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        if let Some(ix) = find_series(&self.data.series, source, url) {
            self.data.series[ix].auto_download = choice;
            self.save_soon(cx);
            cx.notify();
        }
    }

    /// False when it isn't the same series.
    pub fn follow_rename(
        &mut self,
        source: &str,
        url: &str,
        site: Option<&str>,
        chapters: &[Value],
        cx: &mut Context<Self>,
    ) -> bool {
        if site.is_none() && self.get(source, url).is_none_or(|s| s.site_url().is_none()) {
            return false;
        }
        self.edit_series(cx, |series| {
            follow_rename(series, source, url, site, chapters)
        })
    }

    /// Whether series from this source stay out of `area`.
    pub fn hides(&self, area: Area, source: &str) -> bool {
        let p = &self.data.prefs;
        let rating = p.effective_source_rating(source);
        let is_nsfw = rating == SourceRating::Nsfw;
        let is_mixed = rating == SourceRating::Mixed;
        let by_nsfw = p.nsfw.get(area) && (is_nsfw || (p.nsfw.mixed && is_mixed));
        let by_content = p.content_filter_installed
            && matches!(area, Area::Sources | Area::Extensions)
            && !p.content_filter.allows(is_nsfw, is_mixed);
        by_nsfw || by_content
    }

    /// Whether a series stays out of `area`, because of its source or because it's in a category marked NSFW.
    pub fn hides_series(&self, area: Area, s: &Series) -> bool {
        let p = &self.data.prefs;
        self.hides(area, &s.source)
            || (p.nsfw.get(area)
                && p.nsfw_categories
                    .iter()
                    .any(|&c| in_category(&s.categories, c)))
    }

    /// Whether the category's tab is left off the Library page.
    pub fn hides_category(&self, order: i64) -> bool {
        let p = &self.data.prefs;
        p.nsfw.get(Area::Library) && p.nsfw_categories.contains(&order)
    }

    pub fn library(&self) -> Vec<&Series> {
        let mut list: Vec<_> = self.data.series.iter().filter(|s| s.in_library).collect();
        list.sort_by_key(|s| -s.last_active());
        list
    }

    pub fn history(&self) -> Vec<&Series> {
        let mut list: Vec<_> = self
            .data
            .series
            .iter()
            .filter(|s| s.progress.is_some())
            .collect();
        list.sort_by_key(|s| -s.progress.as_ref().map_or(0, |p| p.at));
        list
    }

    pub fn update<T>(
        &mut self,
        source: &str,
        source_name: &str,
        manga: &Value,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Series) -> T,
    ) -> T {
        let url = manga["url"].as_str().unwrap_or_default();
        let ix = match find_series(&self.data.series, source, url) {
            Some(ix) => ix,
            None => {
                self.data.series.push(Series::new(
                    source.into(),
                    source_name.into(),
                    manga.clone(),
                ));
                self.data.series.len() - 1
            }
        };
        let before = self.data.series[ix].read_number();
        let before_progress = self.data.series[ix].progress.clone();
        let out = f(&mut self.data.series[ix]);
        let s = &mut self.data.series[ix];
        if s.progress.as_ref().map(|p| (&p.chapter_url, p.page, p.at))
            != before_progress
                .as_ref()
                .map(|p| (&p.chapter_url, p.page, p.at))
            && let Some(p) = s.progress.clone()
        {
            s.set_progress(p);
        }
        let after_progress = s.progress.clone();
        self.advance_tracks(ix, before, cx);
        if after_progress.is_some() && after_progress != before_progress {
            self.history_undo.clear();
        }
        self.data.series.retain(Series::retained);
        self.save_soon(cx);
        cx.notify();
        out
    }

    /// Tells the trackers when more has been read than `before`.
    fn advance_tracks(&mut self, ix: usize, before: f32, cx: &mut Context<Self>) {
        let s = &mut self.data.series[ix];
        let after = s.read_number();
        if after <= before {
            return;
        }
        let now = now_ms();
        let moved: Vec<Track> = s
            .tracks
            .iter_mut()
            .filter_map(|t| crate::track::advance(t, after, now).then(|| t.clone()))
            .collect();
        let key = (s.source.clone(), s.url().to_string());
        for t in moved {
            self.push_track(key.clone(), t, cx);
        }
    }

    pub fn dir(&self) -> std::path::PathBuf {
        self.path
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_default()
    }

    pub fn all_series(&self) -> &[Series] {
        &self.data.series
    }

    pub fn edit_series<T>(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Vec<Series>) -> T,
    ) -> T {
        let out = f(&mut self.data.series);
        self.data.series.retain(Series::retained);
        self.save_soon(cx);
        cx.notify();
        out
    }

    fn referenced_custom_covers(&self) -> std::collections::HashSet<String> {
        self.data
            .series
            .iter()
            .filter_map(|s| s.custom_cover.clone())
            .chain(
                self.library_undo
                    .iter()
                    .filter_map(|s| s.custom_cover.clone()),
            )
            .chain(
                self.history_undo
                    .iter()
                    .filter_map(|e| e.custom_cover().cloned()),
            )
            .collect()
    }

    pub fn remove_custom_cover_if_unused(&self, name: &str) {
        let referenced = self.referenced_custom_covers();
        if !referenced.contains(name) {
            crate::covers::remove_custom(name);
        }
    }

    pub fn library_undo(&self) -> &[Series] {
        &self.library_undo
    }

    /// Changes several series at once, by source and url.
    pub fn edit_group(
        &mut self,
        keys: &[(String, String)],
        cx: &mut Context<Self>,
        mut f: impl FnMut(&mut Series),
    ) {
        self.edit_series(cx, |series| {
            for (source, url) in keys {
                if let Some(ix) = find_series(series, source, url) {
                    f(&mut series[ix]);
                }
            }
        });
    }

    /// What was just done to several series.
    pub fn group_note(&self) -> Option<&GroupNote> {
        self.group_note.as_ref()
    }

    pub fn mark_group(&mut self, keys: &[(String, String)], read: bool, cx: &mut Context<Self>) {
        let mut marked = vec![];
        self.edit_group(keys, cx, |s| marked.extend(mark_all(s, read)));
        let how = if read { "read" } else { "unread" };
        let text = if marked.is_empty() {
            format!("Nothing to mark as {how}.")
        } else {
            format!("Marked {} as {how}.", series_count(marked.len()))
        };
        self.show_group_note(text, marked, cx);
    }

    pub fn show_group_note(&mut self, text: String, marked: Vec<Marked>, cx: &mut Context<Self>) {
        self.dismiss_group_note(cx);
        self.library_undo.clear();
        self.group_note = Some(GroupNote { text, marked });
        let stamp = Instant::now();
        self.group_note_at = stamp;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(UNDO_FOR).await;
            let _ = this.update(cx, |s, cx| {
                if s.group_note_at == stamp {
                    s.dismiss_group_note(cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub fn undo_group(&mut self, cx: &mut Context<Self>) {
        let Some(note) = self.group_note.take() else {
            return;
        };
        self.edit_series(cx, |series| {
            for m in note.marked {
                if let Some(ix) = find_series(series, &m.source, &m.url) {
                    m.restore(&mut series[ix]);
                }
            }
        });
    }

    /// Trackers never go back, so they wait for Undo to go.
    pub fn dismiss_group_note(&mut self, cx: &mut Context<Self>) {
        let Some(note) = self.group_note.take() else {
            return;
        };
        for m in note.marked {
            if let Some(ix) = find_series(&self.data.series, &m.source, &m.url) {
                self.advance_tracks(ix, m.read_number, cx);
            }
        }
        cx.notify();
    }

    pub fn remove_from_library(&mut self, keys: &[(String, String)], cx: &mut Context<Self>) {
        let now = now_ms();
        let mut removed = vec![];
        self.edit_group(keys, cx, |s| {
            if s.in_library {
                removed.push(s.clone());
                s.in_library = false;
                s.added_at = now;
            }
        });
        if removed.is_empty() {
            return;
        }
        self.dismiss_group_note(cx);
        self.library_undo.extend(removed);
        let stamp = Instant::now();
        self.library_undo_at = stamp;
        // A cover alone doesn't keep a removed series; Undo still has the file until it expires.
        self.edit_group(keys, cx, |s| {
            if !s.kept_locally() && s.custom_cover.is_some() {
                s.custom_cover = None;
            }
        });
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(UNDO_FOR).await;
            let _ = this.update(cx, |s, cx| {
                if s.library_undo_at == stamp {
                    s.dismiss_library_undo(cx);
                }
            });
        })
        .detach();
    }

    pub fn undo_library_removal(&mut self, cx: &mut Context<Self>) {
        let removed = std::mem::take(&mut self.library_undo);
        self.edit_series(cx, |series| restore_removed(series, removed));
    }

    pub fn dismiss_library_undo(&mut self, cx: &mut Context<Self>) {
        let old: Vec<String> = self
            .library_undo
            .drain(..)
            .filter_map(|s| s.custom_cover)
            .collect();
        for name in old {
            self.remove_custom_cover_if_unused(&name);
        }
        cx.notify();
    }

    pub fn history_undo(&self) -> &[HistoryEntry] {
        &self.history_undo
    }

    pub fn remove_from_history(&mut self, source: &str, url: &str, cx: &mut Context<Self>) {
        let at = now_ms();
        if let Some(entry) =
            self.edit_series(cx, |series| clear_progress_for(series, source, url, at))
        {
            self.history_undo.push(entry);
            self.schedule_undo_dismiss(cx);
        }
    }

    /// Clears reading progress from all series and appends lightweight snapshots for Undo.
    pub fn clear_history(&mut self, cx: &mut Context<Self>) {
        let at = now_ms();
        let cleared = self.edit_series(cx, |series| clear_all_progress(series, at));
        if !cleared.is_empty() {
            self.history_undo.extend(cleared);
            self.schedule_undo_dismiss(cx);
        }
    }

    /// Restores series progress from the current Undo snapshot without overwriting newer reading progress.
    pub fn undo_history(&mut self, cx: &mut Context<Self>) {
        if self.history_undo.is_empty() {
            return;
        }
        let saved = std::mem::take(&mut self.history_undo);
        self.edit_series(cx, |series| restore_progress_entries(series, saved));
    }

    pub fn dismiss_history_undo(&mut self, cx: &mut Context<Self>) {
        if !self.history_undo.is_empty() {
            let old: Vec<String> = self
                .history_undo
                .drain(..)
                .filter_map(|e| e.custom_cover().cloned())
                .collect();
            for name in old {
                self.remove_custom_cover_if_unused(&name);
            }
            cx.notify();
        }
    }

    fn schedule_undo_dismiss(&mut self, cx: &mut Context<Self>) {
        self.history_undo_gen = self.history_undo_gen.wrapping_add(1);
        let stamp = self.history_undo_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(UNDO_FOR).await;
            let _ = this.update(cx, |s, cx| {
                if s.history_undo_gen == stamp {
                    s.dismiss_history_undo(cx);
                }
            });
        })
        .detach();
    }

    pub fn sync_config(&self) -> &crate::sync::Config {
        &self.data.sync
    }

    /// A new server or key starts over.
    pub fn set_sync_account(&mut self, host: &str, key: &str, cx: &mut Context<Self>) {
        let (host, key) = (host.trim().trim_end_matches('/'), key.trim());
        if self.data.sync.host == host && self.data.sync.key == key {
            return;
        }
        self.data.sync.host = host.into();
        self.data.sync.key = key.into();
        self.data.sync.cursor = 0;
        self.data.sync.v1_etag.clear();
        self.sync_caps = None;
        self.edit_series(cx, |series| {
            series
                .iter_mut()
                .for_each(|s| (s.sync, s.sync1) = (None, None))
        });
    }

    pub fn set_v1_etag(&mut self, etag: String, cx: &mut Context<Self>) {
        self.data.sync.v1_etag = etag;
        self.save_soon(cx);
    }

    pub fn set_sync_cursor(&mut self, cursor: i64, cx: &mut Context<Self>) {
        self.data.sync.cursor = cursor;
        self.save_soon(cx);
    }

    /// Updates which data types SyncYomi syncs, resetting cursor/ETag if anything is re-enabled
    /// so the next sync reconciles missed changes cleanly.
    pub fn set_sync_options(
        &mut self,
        f: impl FnOnce(&mut crate::sync::SyncOptions),
        cx: &mut Context<Self>,
    ) {
        let before = self.data.sync.options;
        f(&mut self.data.sync.options);
        let after = self.data.sync.options;
        if before == after {
            return;
        }
        let re_enabled = (!before.library_entries && after.library_entries)
            || (!before.categories && after.categories)
            || (!before.sync_chapters() && after.sync_chapters())
            || (!before.sync_tracking() && after.sync_tracking())
            || (!before.sync_history() && after.sync_history());
        if re_enabled {
            self.data.sync.cursor = 0;
            self.data.sync.v1_etag.clear();
        }
        self.save_soon(cx);
    }

    pub fn start_sync(&mut self, cx: &mut Context<Self>) -> Option<crate::sync::Config> {
        let c = &mut self.data.sync;
        if c.host.is_empty() || c.key.is_empty() || !c.options.can_sync() {
            return None;
        }
        if matches!(self.sync_status, SyncStatus::Syncing(_)) {
            self.sync_again = true;
            return None;
        }
        if c.device_id.is_empty() {
            c.device_id = format!("nano-{:x}-{:x}", now_ms(), std::process::id());
        }
        self.sync_run = self.sync_run.wrapping_add(1);
        self.sync_status = SyncStatus::Syncing("Syncing…");
        cx.notify();
        Some(self.data.sync.clone())
    }

    pub fn set_sync_stage(&mut self, stage: &'static str, cx: &mut Context<Self>) {
        if matches!(self.sync_status, SyncStatus::Syncing(_)) {
            self.sync_status = SyncStatus::Syncing(stage);
            if let Some(toast) = &mut self.sync_toast
                && toast.kind == SyncToastKind::Syncing
            {
                toast.text = stage.to_string();
            }
            cx.notify();
        }
    }

    pub fn show_sync_toast(
        &mut self,
        kind: SyncToastKind,
        text: impl Into<String>,
        cx: &mut Context<Self>,
    ) -> u64 {
        self.sync_toast_seq = self.sync_toast_seq.wrapping_add(1);
        let id = self.sync_toast_seq;
        self.sync_toast = Some(SyncToast {
            id,
            kind,
            text: text.into(),
        });
        cx.notify();
        id
    }

    pub fn clear_sync_toast_if(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.sync_toast.as_ref().is_some_and(|t| t.id == id) {
            self.sync_toast = None;
            cx.notify();
        }
    }

    pub fn dismiss_sync_toast(&mut self, cx: &mut Context<Self>) {
        if self.sync_toast.take().is_some() {
            cx.notify();
        }
    }

    /// True when another sync was asked for in the meantime
    pub fn finish_sync(&mut self, result: Result<usize, String>, cx: &mut Context<Self>) -> bool {
        self.sync_status = match result {
            Ok(_) => SyncStatus::Done(now_ms()),
            Err(e) => SyncStatus::Failed(e),
        };
        cx.notify();
        std::mem::take(&mut self.sync_again)
    }

    pub fn zoom(&self) -> f32 {
        self.data.zoom.unwrap_or(1.)
    }

    pub fn set_zoom(&mut self, z: f32, cx: &mut Context<Self>) {
        self.data.zoom = Some(z);
        self.save_soon(cx);
    }

    pub fn repos(&self) -> &[crate::extensions::Repo] {
        &self.data.repos
    }

    pub fn enabled_repos(&self) -> Vec<crate::extensions::Repo> {
        self.data
            .repos
            .iter()
            .filter(|r| !self.data.prefs.disabled_repos.contains(&r.url))
            .cloned()
            .collect()
    }

    pub fn add_repo(&mut self, repo: crate::extensions::Repo, cx: &mut Context<Self>) {
        self.data.repos.retain(|r| r.url != repo.url);
        self.data.repos.push(repo);
        self.save_soon(cx);
    }

    pub fn remove_repo(&mut self, url: &str, cx: &mut Context<Self>) {
        self.data.repos.retain(|r| r.url != url);
        self.data.prefs.disabled_repos.retain(|u| u != url);
        self.save_soon(cx);
    }

    /// In display order.
    pub fn categories(&self) -> Vec<Category> {
        let mut list = self.data.categories.clone();
        list.sort_by_key(|c| c.order);
        list
    }

    pub fn add_category(&mut self, name: &str, cx: &mut Context<Self>) {
        let name = name.trim();
        if name.is_empty()
            || name.eq_ignore_ascii_case("default")
            || self
                .data
                .categories
                .iter()
                .any(|c| c.name.eq_ignore_ascii_case(name))
        {
            return;
        }
        let order = self
            .data
            .categories
            .iter()
            .map(|c| c.order)
            .max()
            .map_or(1, |o| o + 1);
        // Mihon gives each category a non-zero random uid for sync to match on.
        let uid = (now_ms() ^ ((std::process::id() as i64) << 20))
            .abs()
            .max(1);
        self.data
            .deleted_categories
            .retain(|n| !n.eq_ignore_ascii_case(name));
        self.data.categories.push(Category {
            name: name.into(),
            order,
            flags: 0,
            uid,
            version: 1,
            modified: 0,
        });
        self.data.categories_changed = true;
        self.categories_gen += 1;
        self.save_soon(cx);
        cx.notify();
    }

    pub fn category_name_taken(&self, order: i64, name: &str) -> bool {
        self.data
            .categories
            .iter()
            .any(|c| c.order != order && c.name.eq_ignore_ascii_case(name.trim()))
    }

    pub fn remove_category(&mut self, order: i64, cx: &mut Context<Self>) {
        self.drop_category(order);
        self.save_soon(cx);
        cx.notify();
    }

    pub fn rename_category(&mut self, order: i64, name: &str, cx: &mut Context<Self>) {
        if !self.set_category_name(order, name) {
            return;
        }
        self.save_soon(cx);
        cx.notify();
    }

    pub(crate) fn set_category_name(&mut self, order: i64, name: &str) -> bool {
        let name = name.trim();
        if name.is_empty()
            || name.eq_ignore_ascii_case("default")
            || self.category_name_taken(order, name)
        {
            return false;
        }
        let Some(category) = self.data.categories.iter_mut().find(|c| c.order == order) else {
            return false;
        };
        if category.name == name {
            return false;
        }
        let old = std::mem::replace(&mut category.name, name.into()).to_lowercase();
        let new_lower = name.to_lowercase();
        self.data
            .deleted_categories
            .retain(|n| !n.eq_ignore_ascii_case(&new_lower));
        // Without a uid the old name would come back from a sync.
        if category.uid == 0
            && old != new_lower
            && !self
                .data
                .deleted_categories
                .iter()
                .any(|n| n.eq_ignore_ascii_case(&old))
        {
            self.data.deleted_categories.push(old);
        }
        category.version = category.version.max(1) + 1;
        if !self.data.renamed_categories.contains(&order) {
            self.data.renamed_categories.push(order);
        }
        self.data.categories_changed = true;
        self.categories_gen += 1;
        true
    }

    pub(crate) fn drop_category(&mut self, order: i64) {
        if let Some(c) = self.data.categories.iter().find(|c| c.order == order) {
            if c.uid != 0 {
                if !self.data.pending_deleted_category_uids.contains(&c.uid) {
                    self.data.pending_deleted_category_uids.push(c.uid);
                }
            } else {
                if !self
                    .data
                    .deleted_categories
                    .iter()
                    .any(|n| n.eq_ignore_ascii_case(&c.name))
                {
                    self.data.deleted_categories.push(c.name.clone());
                }
            }
        }
        self.data.categories.retain(|c| c.order != order);
        let removed: std::collections::HashSet<i64> = [order].into_iter().collect();
        self.data.renamed_categories.retain(|o| *o != order);
        apply_category_order_changes(
            &mut self.data.series,
            &mut self.data.prefs,
            &Default::default(),
            &removed,
        );
        self.data.categories_changed = true;
        self.categories_gen += 1;
    }

    /// Moves the category with order `from_order` into the slot of `to_order`, keeping every
    /// series membership and category-scoped preference aligned via the returned old->new map.
    pub(crate) fn reorder_category_orders(
        &mut self,
        from_order: i64,
        to_order: i64,
    ) -> std::collections::HashMap<i64, i64> {
        let mut indices: Vec<usize> = (0..self.data.categories.len()).collect();
        indices.sort_by_key(|&i| self.data.categories[i].order);
        let old_orders: Vec<i64> = indices
            .iter()
            .map(|&i| self.data.categories[i].order)
            .collect();
        let Some(from_pos) = old_orders.iter().position(|&o| o == from_order) else {
            return Default::default();
        };
        let Some(to_pos) = old_orders.iter().position(|&o| o == to_order) else {
            return Default::default();
        };
        if from_pos == to_pos {
            return Default::default();
        }
        let moved = indices.remove(from_pos);
        indices.insert(to_pos, moved);
        let mut remap = std::collections::HashMap::with_capacity(indices.len());
        for (new_pos, idx) in indices.into_iter().enumerate() {
            let old_order = self.data.categories[idx].order;
            let new_order = old_orders[new_pos];
            remap.insert(old_order, new_order);
            if old_order != new_order {
                self.data.categories[idx].order = new_order;
                self.data.categories[idx].version = self.data.categories[idx].version.max(1) + 1;
            }
        }
        remap_category_orders(
            &mut self.data.renamed_categories,
            &remap,
            &Default::default(),
        );
        apply_category_order_changes(
            &mut self.data.series,
            &mut self.data.prefs,
            &remap,
            &Default::default(),
        );
        self.data.categories_changed = true;
        self.categories_gen += 1;
        remap
    }

    pub fn category_display_order(&self) -> Vec<i64> {
        let custom: Vec<i64> = self.categories().into_iter().map(|c| c.order).collect();
        if self.data.prefs.category_tab_order.is_empty() {
            let mut out = Vec::with_capacity(custom.len() + 2);
            out.push(ALL_CATEGORY);
            out.push(DEFAULT_CATEGORY);
            out.extend(custom);
            return out;
        }
        let mut custom_iter = custom.into_iter();
        let mut out = Vec::with_capacity(self.data.prefs.category_tab_order.len() + 2);
        let mut seen_all = false;
        let mut seen_default = false;
        for &entry in &self.data.prefs.category_tab_order {
            if entry == ALL_CATEGORY {
                if !seen_all {
                    out.push(ALL_CATEGORY);
                    seen_all = true;
                }
            } else if entry == DEFAULT_CATEGORY {
                if !seen_default {
                    out.push(DEFAULT_CATEGORY);
                    seen_default = true;
                }
            } else if let Some(next_custom) = custom_iter.next() {
                out.push(next_custom);
            }
        }
        if !seen_all {
            out.insert(0, ALL_CATEGORY);
        }
        if !seen_default {
            let pos = out
                .iter()
                .position(|&t| t == ALL_CATEGORY)
                .map_or(0, |p| p + 1);
            out.insert(pos, DEFAULT_CATEGORY);
        }
        out.extend(custom_iter);
        out
    }

    /// Moves a tab (`ALL_CATEGORY`, `DEFAULT_CATEGORY`, or custom `order >= 0`) into the slot of
    /// `to_tab`. Built-in tab moves stay local; relative custom category moves reorder server
    /// orders via `reorder_category_orders` and flag `sync_needed`.
    pub(crate) fn reorder_category_tab_orders(
        &mut self,
        from_tab: i64,
        to_tab: i64,
    ) -> (bool, std::collections::HashMap<i64, i64>, bool) {
        let mut order = self.category_display_order();
        let Some(from_pos) = order.iter().position(|&t| t == from_tab) else {
            return (false, Default::default(), false);
        };
        let Some(to_pos) = order.iter().position(|&t| t == to_tab) else {
            return (false, Default::default(), false);
        };
        if from_pos == to_pos {
            return (false, Default::default(), false);
        }
        let before_custom: Vec<i64> = order.iter().copied().filter(|&t| t >= 0).collect();
        let moved = order.remove(from_pos);
        order.insert(to_pos, moved);
        let after_custom: Vec<i64> = order.iter().copied().filter(|&t| t >= 0).collect();
        let (remap, sync_needed) = if before_custom != after_custom {
            let Some(new_custom_pos) = after_custom.iter().position(|&t| t == from_tab) else {
                return (false, Default::default(), false);
            };
            let target_order = before_custom[new_custom_pos];
            let remap = self.reorder_category_orders(from_tab, target_order);
            let sync_needed = !remap.is_empty();
            (remap, sync_needed)
        } else {
            (Default::default(), false)
        };
        let mut next_custom = self.categories().into_iter().map(|c| c.order);
        for slot in &mut order {
            if *slot >= 0
                && let Some(canonical) = next_custom.next()
            {
                *slot = canonical;
            }
        }
        self.data.prefs.category_tab_order = order;
        (true, remap, sync_needed)
    }

    pub fn reorder_category_tab(
        &mut self,
        from_tab: i64,
        to_tab: i64,
        cx: &mut Context<Self>,
    ) -> (std::collections::HashMap<i64, i64>, bool) {
        let (changed, remap, sync_needed) = self.reorder_category_tab_orders(from_tab, to_tab);
        if changed {
            self.save_soon(cx);
            cx.notify();
        }
        (remap, sync_needed)
    }

    pub(crate) fn categories_changed(&self) -> bool {
        self.data.categories_changed
    }

    #[cfg(test)]
    pub(crate) fn push_series_for_test(&mut self, s: Series) {
        self.data.series.push(s);
    }

    pub(crate) fn categories_gen(&self) -> u64 {
        self.categories_gen
    }

    pub(crate) fn pending_deleted_category_uids(&self) -> Vec<i64> {
        self.data.pending_deleted_category_uids.clone()
    }

    pub(crate) fn pending_deleted_category_names(&self) -> Vec<String> {
        self.data.deleted_categories.clone()
    }

    pub(crate) fn ack_categories_synced(
        &mut self,
        cat_gen: u64,
        deleted_uids: &[i64],
        deleted_names: &[String],
    ) {
        if !deleted_uids.is_empty() {
            self.data
                .pending_deleted_category_uids
                .retain(|u| !deleted_uids.contains(u));
        }
        if !deleted_names.is_empty() {
            self.data
                .deleted_categories
                .retain(|n| !deleted_names.iter().any(|ack| ack.eq_ignore_ascii_case(n)));
        }
        if self.categories_gen == cat_gen {
            self.data.renamed_categories.clear();
            self.data.categories_changed = false;
        }
    }

    pub(crate) fn cached_sync_caps(
        &self,
        host: &str,
        key: &str,
    ) -> Option<crate::sync::ServerCaps> {
        self.sync_caps
            .as_ref()
            .and_then(|(h, k, caps)| (h == host && k == key).then_some(*caps))
    }

    pub(crate) fn set_cached_sync_caps(
        &mut self,
        host: String,
        key: String,
        caps: crate::sync::ServerCaps,
    ) {
        self.sync_caps = Some((host, key, caps));
    }

    pub(crate) fn drop_categories_by_uid(&mut self, uids: &[i64]) {
        if uids.is_empty() {
            return;
        }
        self.data
            .pending_deleted_category_uids
            .retain(|u| !uids.contains(u));
        let removed: std::collections::HashSet<i64> = self
            .data
            .categories
            .iter()
            .filter(|c| c.uid != 0 && uids.contains(&c.uid))
            .map(|c| c.order)
            .collect();
        self.data
            .categories
            .retain(|c| c.uid == 0 || !uids.contains(&c.uid));
        if !removed.is_empty() {
            apply_category_order_changes(
                &mut self.data.series,
                &mut self.data.prefs,
                &Default::default(),
                &removed,
            );
        }
    }

    pub(crate) fn drop_categories_by_name(&mut self, names: &[String]) {
        if names.is_empty() {
            return;
        }
        self.data.deleted_categories.retain(|n| {
            !names
                .iter()
                .any(|drop_name| drop_name.eq_ignore_ascii_case(n))
        });
        let removed: std::collections::HashSet<i64> = self
            .data
            .categories
            .iter()
            .filter(|c| {
                names
                    .iter()
                    .any(|drop_name| drop_name.eq_ignore_ascii_case(&c.name))
            })
            .map(|c| c.order)
            .collect();
        self.data.categories.retain(|c| {
            !names
                .iter()
                .any(|drop_name| drop_name.eq_ignore_ascii_case(&c.name))
        });
        if !removed.is_empty() {
            apply_category_order_changes(
                &mut self.data.series,
                &mut self.data.prefs,
                &Default::default(),
                &removed,
            );
        }
    }

    fn dedup_category_orders(categories: &mut [Category]) -> bool {
        let mut best_for_order: std::collections::HashMap<i64, usize> =
            std::collections::HashMap::new();
        for (i, c) in categories.iter().enumerate() {
            if c.order < 0 {
                continue;
            }
            let rank = (c.uid != 0, c.version);
            match best_for_order.get(&c.order).copied() {
                Some(prev) if rank <= (categories[prev].uid != 0, categories[prev].version) => {}
                _ => {
                    best_for_order.insert(c.order, i);
                }
            }
        }
        let mut next_free = categories
            .iter()
            .map(|c| c.order)
            .max()
            .unwrap_or(-1)
            .max(-1)
            + 1;
        let mut changed = false;
        for (i, c) in categories.iter_mut().enumerate() {
            if c.order >= 0 && best_for_order.get(&c.order) == Some(&i) {
                continue;
            }
            c.order = next_free;
            next_free += 1;
            changed = true;
        }
        changed
    }

    /// Adopts the server's category list, matching first by UID+name, then by name, then by UID
    /// (for renames). Server order numbers win and series/sync snapshots remap alongside them.
    /// When `prune_missing` is true, local categories absent from `server` were deleted elsewhere.
    pub(crate) fn take_categories(&mut self, server: Vec<Category>, prune_missing: bool) {
        let mut filtered: Vec<Category> = server
            .into_iter()
            .filter(|c| {
                !(c.uid != 0 && self.data.pending_deleted_category_uids.contains(&c.uid))
                    && !(c.uid == 0
                        && self
                            .data
                            .deleted_categories
                            .iter()
                            .any(|n| n.eq_ignore_ascii_case(&c.name)))
            })
            .collect();
        Self::dedup_category_orders(&mut filtered);

        let local = std::mem::take(&mut self.data.categories);
        let mut matched_local: Vec<Option<usize>> = vec![None; filtered.len()];
        let mut used_local = vec![false; local.len()];

        // Pass 1: exact (UID, name) match.
        for (si, srv) in filtered.iter().enumerate() {
            if srv.uid != 0
                && let Some(li) = local.iter().enumerate().position(|(li, l)| {
                    !used_local[li] && l.uid == srv.uid && l.name.eq_ignore_ascii_case(&srv.name)
                })
            {
                matched_local[si] = Some(li);
                used_local[li] = true;
            }
        }
        // Pass 2: case-insensitive name match (converges divergent UIDs for the same category name).
        for (si, srv) in filtered.iter().enumerate() {
            if matched_local[si].is_none()
                && let Some(li) = local
                    .iter()
                    .enumerate()
                    .position(|(li, l)| !used_local[li] && l.name.eq_ignore_ascii_case(&srv.name))
            {
                matched_local[si] = Some(li);
                used_local[li] = true;
            }
        }
        // Pass 3: UID match for renamed categories.
        for (si, srv) in filtered.iter().enumerate() {
            if matched_local[si].is_none()
                && srv.uid != 0
                && let Some(li) = local
                    .iter()
                    .enumerate()
                    .position(|(li, l)| !used_local[li] && l.uid == srv.uid)
            {
                matched_local[si] = Some(li);
                used_local[li] = true;
            }
        }

        let mut next_categories = Vec::with_capacity(filtered.len() + local.len());
        let mut remap = std::collections::HashMap::new();
        for (si, mut srv) in filtered.into_iter().enumerate() {
            if let Some(li) = matched_local[si] {
                let old_order = local[li].order;
                // A new name not sent yet beats the server's.
                if self.data.renamed_categories.contains(&old_order) {
                    srv.name = local[li].name.clone();
                }
                if old_order != srv.order
                    && local.iter().filter(|l| l.order == old_order).count() == 1
                {
                    remap.insert(old_order, srv.order);
                }
            }
            next_categories.push(srv);
        }

        let mut removed = std::collections::HashSet::new();
        for (li, mut c) in local.into_iter().enumerate() {
            if used_local[li] {
                continue;
            }
            if prune_missing {
                removed.insert(c.order);
                continue;
            }
            if next_categories
                .iter()
                .any(|existing| existing.order == c.order)
            {
                let free = next_categories
                    .iter()
                    .map(|existing| existing.order)
                    .max()
                    .unwrap_or(-1)
                    .max(-1)
                    + 1;
                remap.insert(c.order, free);
                c.order = free;
                c.version = c.version.max(1) + 1;
                self.data.categories_changed = true;
                self.categories_gen += 1;
            }
            next_categories.push(c);
        }

        self.data.categories = next_categories;
        if !remap.is_empty() || !removed.is_empty() {
            apply_category_order_changes(
                &mut self.data.series,
                &mut self.data.prefs,
                &remap,
                &removed,
            );
        }
    }

    pub(crate) fn stamp_unstamped_categories(&mut self, modified: i64) {
        for c in &mut self.data.categories {
            if c.modified == 0 {
                c.modified = modified;
            }
        }
    }

    /// Categories from a backup file, sent on the next sync.
    pub(crate) fn restore_categories(&mut self, categories: Vec<Category>) {
        if !categories.is_empty() {
            // An old stamp would have the phone drop them again.
            self.take_categories(
                categories
                    .into_iter()
                    .map(|c| Category { modified: 0, ..c })
                    .collect(),
                false,
            );
            self.data.categories_changed = true;
            self.categories_gen += 1;
        }
    }

    pub fn login(&self, tracker: i64) -> Option<&crate::track::Login> {
        self.data.trackers.get(&tracker)
    }

    pub fn set_login(
        &mut self,
        tracker: i64,
        login: Option<crate::track::Login>,
        cx: &mut Context<Self>,
    ) {
        match login {
            Some(l) => self.data.trackers.insert(tracker, l),
            None => self.data.trackers.remove(&tracker),
        };
        self.save_soon(cx);
        cx.notify();
    }

    fn pending_track_chapter(series: &Series, signed_in: impl Fn(i64) -> bool) -> Option<f32> {
        let read = series.read_number();
        if read <= 0. {
            return None;
        }
        series
            .tracks
            .iter()
            .any(|t| signed_in(t.tracker) && t.last_read < read)
            .then_some(read)
    }

    /// Returns the series' highest read chapter number if any linked, signed-in tracker lags behind it.
    pub fn needs_track_update(&self, source: &str, url: &str) -> Option<f32> {
        let series = self.get(source, url)?;
        Self::pending_track_chapter(series, |id| self.login(id).is_some())
    }

    /// Pushes each linked tracker's progress after reading, when auto-update is on.
    pub fn sync_tracks(&mut self, source: &str, url: &str, cx: &mut Context<Self>) {
        if self.prefs().auto_update_track {
            self.sync_tracks_now(source, url, cx);
        }
    }

    /// Syncs linked trackers after manually marking chapters read, when set to Always.
    pub fn sync_tracks_on_mark_read(&mut self, source: &str, url: &str, cx: &mut Context<Self>) {
        if self.prefs().auto_update_track_on_mark_read == AutoTrackOnMarkRead::Always {
            self.sync_tracks_now(source, url, cx);
        }
    }

    /// Advances every linked, signed-in tracker that trails `read_number()`, using smart remote sync when enabled.
    pub fn sync_tracks_now(&mut self, source: &str, url: &str, cx: &mut Context<Self>) {
        let Some(series) = self.get(source, url) else {
            return;
        };
        let read = series.read_number();
        if read <= 0. {
            return;
        }
        let smart = !self.prefs().no_smart_track_sync;
        let key = (source.to_string(), url.to_string());
        for t in series.tracks.clone() {
            if t.last_read >= read {
                continue;
            }
            let Some(login) = self.login(t.tracker).cloned() else {
                continue;
            };
            let tracker = t.tracker;
            let key = key.clone();
            cx.spawn(async move |this, cx| {
                let mut t = t;
                let (fresh, result) = cx
                    .background_executor()
                    .spawn(async move {
                        crate::track::signed_in(tracker, login, move |l| {
                            crate::track::sync_progress(l, &mut t, read, now_ms(), smart)?;
                            Ok(t)
                        })
                    })
                    .await;
                let _ = this.update(cx, |store, cx| {
                    if let Some(l) = fresh {
                        store.set_login(tracker, Some(l), cx);
                    }
                    match result {
                        Ok(t) => {
                            store.put_track(&key, t, cx);
                            store.track_error = None;
                        }
                        Err(e) => {
                            eprintln!("{}: {e}", crate::track::name(tracker));
                            store.track_error =
                                Some(format!("{}: {e}", crate::track::name(tracker)));
                            cx.notify();
                        }
                    }
                });
            })
            .detach();
        }
    }

    /// Searches each unlinked, signed-in tracker for an exact title match and links it.
    pub fn auto_track(&mut self, source: &str, url: &str, cx: &mut Context<Self>) {
        if !self.prefs().track_on_add {
            return;
        }
        let Some(series) = self.get(source, url) else {
            return;
        };
        let title = series.title().to_string();
        if title.trim().is_empty() {
            return;
        }
        let read = series.read_number();
        let linked: Vec<i64> = series.tracks.iter().map(|t| t.tracker).collect();
        let todo: Vec<(i64, crate::track::Login)> = self
            .data
            .trackers
            .iter()
            .filter(|(id, _)| !linked.contains(id))
            .map(|(id, l)| (*id, l.clone()))
            .collect();
        let key = (source.to_string(), url.to_string());
        for (tracker, login) in todo {
            let (key, title) = (key.clone(), title.clone());
            cx.spawn(async move |this, cx| {
                let (fresh, result) = cx
                    .background_executor()
                    .spawn(async move {
                        crate::track::signed_in(tracker, login, move |l| {
                            let found = crate::track::search(tracker, l, &title)?;
                            match crate::track::best_exact_match(&found, &title) {
                                Some(m) => crate::track::bind(tracker, l, m, read).map(Some),
                                None => Ok(None),
                            }
                        })
                    })
                    .await;
                let _ = this.update(cx, |store, cx| {
                    if let Some(l) = fresh {
                        store.set_login(tracker, Some(l), cx);
                    }
                    if let Ok(Some(t)) = result {
                        store.put_track(&key, t, cx);
                    }
                });
            })
            .detach();
        }
    }

    /// Saves a track and sends it, refreshing the sign-in first if needed.
    pub fn push_track(&mut self, key: (String, String), mut t: Track, cx: &mut Context<Self>) {
        let Some(login) = self.login(t.tracker).cloned() else {
            return;
        };
        self.put_track(&key, t.clone(), cx);
        cx.spawn(async move |this, cx| {
            let tracker = t.tracker;
            let (fresh, result) = cx
                .background_executor()
                .spawn(async move {
                    crate::track::signed_in(tracker, login, move |l| {
                        crate::track::push(l, &mut t)?;
                        Ok(t)
                    })
                })
                .await;
            let _ = this.update(cx, |store, cx| {
                if let Some(l) = fresh {
                    store.set_login(tracker, Some(l), cx);
                }
                match result {
                    Ok(t) => {
                        store.put_track(&key, t, cx);
                        store.track_error = None;
                    }
                    Err(e) => {
                        eprintln!("{}: {e}", crate::track::name(tracker));
                        store.track_error = Some(format!("{}: {e}", crate::track::name(tracker)));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// Replaces or adds a series' entry for that tracker, or removes it when `t.media_id` is 0.
    pub fn put_track(&mut self, key: &(String, String), t: Track, cx: &mut Context<Self>) {
        self.edit_series(cx, |series| {
            if let Some(s) = series
                .iter_mut()
                .find(|s| s.source == key.0 && s.url() == key.1)
            {
                s.tracks.retain(|x| x.tracker != t.tracker);
                if t.media_id != 0 {
                    s.tracks.push(t);
                }
            }
        });
    }

    pub fn prefs(&self) -> &Prefs {
        &self.data.prefs
    }

    /// What the library shows for a series, by the settings.
    pub fn stats(&self, s: &Series) -> Stats {
        s.stats_of(&s.counted_by(self.data.prefs.skip_hidden_scanlators))
    }

    pub fn edit_prefs(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Prefs)) {
        f(&mut self.data.prefs);
        self.save_soon(cx);
        cx.notify();
    }

    /// Saves a prefs change without notifying, so the library can re-sort or re-filter without rebuilding its data.
    pub fn save_prefs(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Prefs)) {
        f(&mut self.data.prefs);
        self.save_soon(cx);
    }

    /// Saves window geometry without notifying, so dragging or resizing the window doesn't
    /// rebuild the screens behind it.
    pub fn set_window_state(
        &mut self,
        maximized: bool,
        rect: Option<[f32; 4]>,
        cx: &mut Context<Self>,
    ) {
        if self.data.prefs.window_maximized == maximized
            && (rect.is_none() || self.data.prefs.window_rect == rect)
        {
            return;
        }
        self.data.prefs.window_maximized = maximized;
        if let Some(rect) = rect {
            self.data.prefs.window_rect = Some(rect);
        }
        self.save_soon(cx);
    }

    pub fn solver_url(&self) -> &str {
        &self.data.solver_url
    }

    pub fn set_solver_url(&mut self, url: &str, cx: &mut Context<Self>) {
        if self.data.solver_url != url {
            self.data.solver_url = url.to_string();
            crate::solver::set_url(url);
            self.save_soon(cx);
        }
    }

    pub fn page_cache_mb(&self) -> u32 {
        self.data
            .page_cache_mb
            .unwrap_or(crate::page_cache::DEFAULT_MB)
    }

    pub fn set_page_cache_mb(&mut self, mb: u32, cx: &mut Context<Self>) {
        self.data.page_cache_mb = Some(mb);
        crate::page_cache::set_cap_mb(mb);
        self.save_soon(cx);
        cx.notify();
    }

    pub fn languages(&self, pkg: &str) -> Option<&Vec<String>> {
        self.data.languages.get(pkg)
    }

    pub fn set_languages(&mut self, pkg: &str, langs: Vec<String>, cx: &mut Context<Self>) {
        self.data.languages.insert(pkg.to_string(), langs);
        self.save_soon(cx);
        cx.notify();
    }

    pub fn sites(&self, pkg: &str) -> Option<&Vec<String>> {
        self.data.sites.get(pkg)
    }

    pub fn set_sites(&mut self, pkg: &str, sites: Vec<String>, cx: &mut Context<Self>) {
        self.data.sites.insert(pkg.to_string(), sites);
        self.save_soon(cx);
        cx.notify();
    }

    /// Resets every series' per-title reading mode override back to `Default`.
    pub fn reset_viewer_flags(&mut self, cx: &mut Context<Self>) -> usize {
        let count = reset_series_viewer_flags(&mut self.data.series);
        if count > 0 {
            self.save_soon(cx);
            cx.notify();
        }
        count
    }

    fn save_soon(&mut self, cx: &mut Context<Self>) {
        self.dirty = true;
        if self.saving {
            return;
        }
        self.saving = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let Ok(Some((db, snapshot))) = this.update(cx, |s, _| {
                    if !s.dirty {
                        s.saving = false;
                        return None;
                    }
                    s.dirty = false;
                    Some((s.db.clone(), s.data.clone()))
                }) else {
                    return;
                };
                cx.background_executor()
                    .spawn(async move {
                        let mut db = db.lock().unwrap_or_else(|e| e.into_inner());
                        if let Err(e) = db.save(snapshot) {
                            eprintln!("save: {e}");
                        }
                    })
                    .await;
                let more = this
                    .update(cx, |s, _| {
                        if s.dirty {
                            true
                        } else {
                            s.saving = false;
                            false
                        }
                    })
                    .unwrap_or(false);
                if !more {
                    break;
                }
            }
        })
        .detach();
    }
}

fn reset_series_viewer_flags(series: &mut [Series]) -> usize {
    let mut count = 0usize;
    for s in series {
        if s.reading_mode != SeriesReadingMode::Default {
            s.reading_mode = SeriesReadingMode::Default;
            count += 1;
        }
    }
    count
}

#[derive(Clone)]
pub enum HistoryEntry {
    /// Series stays in `data.series`, so only progress fields are kept for Undo.
    Progress {
        source: String,
        url: String,
        progress: Progress,
        chapter_progress: std::collections::BTreeMap<String, ChapterProgress>,
        cleared_at: i64,
        custom_cover: Option<String>,
    },
    /// Series will be dropped by `Series::kept`, so keep the full record to re-insert on Undo.
    Dropped(Box<Series>),
}

impl HistoryEntry {
    fn custom_cover(&self) -> Option<&String> {
        match self {
            HistoryEntry::Progress { custom_cover, .. } => custom_cover.as_ref(),
            HistoryEntry::Dropped(s) => s.custom_cover.as_ref(),
        }
    }
}

fn take_history_entry(s: &mut Series, at: i64) -> Option<HistoryEntry> {
    let progress = s.progress.clone()?;
    let chapter_progress = s.chapter_progress.clone();
    let prev_cleared_at = s.history_cleared_at;
    s.clear_progress();
    s.history_cleared_at = prev_cleared_at.max(at).max(progress.at);
    let custom_cover = if s.kept_locally() {
        None
    } else {
        s.custom_cover.take()
    };
    if s.kept() {
        Some(HistoryEntry::Progress {
            source: s.source.clone(),
            url: s.url().to_string(),
            progress,
            chapter_progress,
            cleared_at: prev_cleared_at,
            custom_cover,
        })
    } else {
        let mut snapshot = s.clone();
        snapshot.progress = Some(progress);
        snapshot.chapter_progress = chapter_progress;
        snapshot.history_cleared_at = prev_cleared_at;
        snapshot.custom_cover = custom_cover;
        Some(HistoryEntry::Dropped(Box::new(snapshot)))
    }
}

pub(crate) fn clear_progress_for(
    series: &mut [Series],
    source: &str,
    url: &str,
    at: i64,
) -> Option<HistoryEntry> {
    series
        .iter_mut()
        .find(|s| s.source == source && s.url() == url)
        .and_then(|s| take_history_entry(s, at))
}

pub(crate) fn clear_all_progress(series: &mut [Series], at: i64) -> Vec<HistoryEntry> {
    series
        .iter_mut()
        .filter_map(|s| take_history_entry(s, at))
        .collect()
}

/// A message about several series. Marks can be undone.
pub struct GroupNote {
    pub text: String,
    pub marked: Vec<Marked>,
}

/// How a series was before all its chapters were marked.
pub struct Marked {
    source: String,
    url: String,
    read_number: f32,
    chapters: Vec<String>,
    marks: std::collections::BTreeMap<String, bool>,
    chapter_progress: std::collections::BTreeMap<String, ChapterProgress>,
}

impl Marked {
    fn restore(mut self, s: &mut Series) {
        for url in self.chapters {
            match self.marks.remove(&url) {
                Some(read) => _ = s.marks.insert(url.clone(), read),
                None => _ = s.marks.remove(&url),
            }
            if let Some(p) = self.chapter_progress.remove(&url) {
                s.chapter_progress.entry(url).or_insert(p);
            }
        }
    }
}

fn mark_all(s: &mut Series, read: bool) -> Option<Marked> {
    let chapters: Vec<String> = s
        .visible()
        .iter()
        .map(chapter_url)
        .filter(|u| !u.is_empty())
        .map(String::from)
        .collect();
    if chapters
        .iter()
        .all(|u| s.marks.get(u) == Some(&read) && !s.chapter_progress.contains_key(u))
    {
        return None;
    }
    let old = Marked {
        source: s.source.clone(),
        url: s.url().to_string(),
        read_number: s.read_number(),
        marks: s.marks.clone(),
        chapter_progress: s.chapter_progress.clone(),
        chapters,
    };
    s.mark(&old.chapters, read);
    Some(old)
}

pub fn series_count(n: usize) -> String {
    if n == 1 {
        "1 series".into()
    } else {
        format!("{n} series")
    }
}

pub(crate) fn restore_removed(series: &mut Vec<Series>, removed: Vec<Series>) {
    for mut old in removed {
        match series
            .iter_mut()
            .find(|s| s.source == old.source && s.url() == old.url())
        {
            Some(s) => {
                s.in_library = true;
                s.added_at = old.added_at;
                s.custom_cover = s.custom_cover.take().or(old.custom_cover);
            }
            None => {
                // The removal may already have been synced, so send the series again
                for meta in [&mut old.sync, &mut old.sync1].into_iter().flatten() {
                    meta.sent.in_library = false;
                }
                series.push(old);
            }
        }
    }
}

pub(crate) fn restore_progress_entries(series: &mut Vec<Series>, saved: Vec<HistoryEntry>) {
    for entry in saved {
        let (source, url, progress, chapter_progress, cleared_at, custom_cover, dropped) =
            match entry {
                HistoryEntry::Progress {
                    source,
                    url,
                    progress,
                    chapter_progress,
                    cleared_at,
                    custom_cover,
                } => (
                    source,
                    url,
                    progress,
                    chapter_progress,
                    cleared_at,
                    custom_cover,
                    None,
                ),
                HistoryEntry::Dropped(mut old) => {
                    let Some(progress) = old.progress.take() else {
                        continue;
                    };
                    let chapter_progress = std::mem::take(&mut old.chapter_progress);
                    let cleared_at = old.history_cleared_at;
                    let custom_cover = old.custom_cover.clone();
                    (
                        old.source.clone(),
                        old.url().to_string(),
                        progress,
                        chapter_progress,
                        cleared_at,
                        custom_cover,
                        Some(old),
                    )
                }
            };
        match series
            .iter_mut()
            .find(|s| s.source == source && s.url() == url)
        {
            Some(s) => {
                s.custom_cover = s.custom_cover.take().or(custom_cover);
                // Read again after clearing, so keep the newer progress
                if s.progress.is_none() {
                    s.progress = Some(progress);
                    s.chapter_progress = chapter_progress;
                    s.history_cleared_at = cleared_at;
                }
            }
            None => {
                if let Some(mut old) = dropped {
                    old.progress = Some(progress);
                    old.chapter_progress = chapter_progress;
                    old.history_cleared_at = cleared_at;
                    series.push(*old);
                }
            }
        }
    }
}

pub fn ago(ms: i64, now: i64) -> String {
    let mins = (now - ms).max(0) / 60_000;
    match mins {
        0 => "just now".into(),
        1..60 => format!("{mins} min ago"),
        60..1440 => format!("{} h ago", mins / 60),
        1440..2880 => "Yesterday".into(),
        2880..10080 => format!("{} days ago", mins / 1440),
        _ => crate::manga::ymd(ms),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Like Comix, with the title in every address.
    fn listed(title: &str, count: i64) -> Vec<Value> {
        (1..=count)
            .rev()
            .flat_map(|n| [n * 10 + 1, n * 10].map(|id| json!({ "url": format!("title/x1-{title}/{id}-chapter-{n}"), "chapterNumber": n as f64, "scanlator": "Asura", "dateUpload": n * 1_000_000 })))
            .collect()
    }

    fn renamed_pair() -> Vec<Series> {
        let make = |title: &str| {
            let mut s = Series::new(
                "1".into(),
                "Comix".into(),
                json!({ "url": format!("/x1-{title}"), "title": title }),
            );
            s.chapters = Arc::new(listed(title, 5));
            s
        };
        let (mut old, mut new) = (make("old"), make("new"));
        old.in_library = true;
        old.mark(&["title/x1-old/20-chapter-2".into()], true);
        old.bookmarks.insert("title/x1-old/31-chapter-3".into());
        old.set_progress(Progress {
            chapter_url: "title/x1-old/40-chapter-4".into(),
            chapter_name: "".into(),
            page: 2,
            pages: 9,
            at: 10,
        });
        new.mark(&["title/x1-new/50-chapter-5".into()], true);
        new.set_progress(Progress {
            chapter_url: "title/x1-new/50-chapter-5".into(),
            chapter_name: "".into(),
            page: 8,
            pages: 9,
            at: 20,
        });
        vec![old, new]
    }

    #[test]
    fn a_page_bookmark_toggles_by_page_wherever_it_reads() {
        let mut s = Series::new("1".into(), "Comix".into(), json!({ "url": "/x" }));
        let mark = |top| PageBookmark {
            chapter_url: "/c1".into(),
            chapter_name: "Ch.1".into(),
            page: 2,
            at: 1,
            top,
        };
        assert!(
            s.toggle_page_bookmark(mark(0.)),
            "an unbookmarked page is added"
        );
        // The same page elsewhere on the screen still means remove
        assert!(!s.toggle_page_bookmark(mark(4.)));
        assert!(s.page_bookmarks.is_empty());
        assert!(s.toggle_page_bookmark(mark(4.)));
        assert_eq!(
            s.page_bookmark("/c1", 2).map(|b| b.top),
            Some(4.),
            "the mark moved with the re-add"
        );
        assert_eq!(
            s.page_bookmark("/c1", 3),
            None,
            "another page is another bookmark"
        );
    }

    #[test]
    fn a_renamed_series_stays_one_entry() {
        let mut series = renamed_pair();
        series[1].reader_zoom = Some(1.5);
        series[1].auto_download = Some(false);
        assert!(follow_rename(
            &mut series,
            "1",
            "/x1-old",
            Some("/x1-new"),
            &listed("new", 6)
        ));
        series.retain(Series::kept);
        assert_eq!(series.len(), 1, "the split entry is joined");
        let s = &series[0];
        assert_eq!(
            (s.url(), s.site_url(), s.in_library),
            ("/x1-old", Some("/x1-new"), true)
        );
        assert_eq!(
            s.marks.keys().collect::<Vec<_>>(),
            ["title/x1-new/20-chapter-2", "title/x1-new/50-chapter-5"]
        );
        assert!(s.bookmarks.contains("title/x1-new/31-chapter-3"));
        assert_eq!(
            s.progress.as_ref().map(|p| p.chapter_url.as_str()),
            Some("title/x1-new/50-chapter-5")
        );
        assert_eq!(s.chapter_progress["title/x1-new/40-chapter-4"].page, 2);
        assert_eq!(s.reader_zoom, Some(1.5));
        assert_eq!(s.auto_download, Some(false));
        assert!(
            s.chapters
                .iter()
                .all(|c| chapter_url(c).starts_with("title/x1-new/")),
            "known chapters aren't new again"
        );
        assert_eq!(find_series(&series, "1", "/x1-new"), Some(0));
        assert_eq!(find_series(&series, "2", "/x1-new"), None);

        assert!(!follow_rename(
            &mut series,
            "1",
            "/x1-old",
            None,
            &listed("old", 6)
        ));
        assert_eq!(find_series(&series, "1", "/x1-new"), None);
    }

    #[test]
    fn marks_left_on_old_addresses_are_found_again() {
        let mut series = renamed_pair();
        series[0].chapters = Arc::new(listed("new", 5));
        assert!(follow_rename(
            &mut series,
            "1",
            "/x1-old",
            Some("/x1-new"),
            &listed("new", 5)
        ));
        assert_eq!(
            series[0].marks.get("title/x1-new/20-chapter-2"),
            Some(&true)
        );
    }

    #[test]
    fn a_different_series_is_never_joined() {
        let other = |group: &str, later: i64| -> Vec<Value> {
            listed("new", 6)
                .into_iter()
                .map(|mut c| {
                    c["scanlator"] = group.into();
                    c["dateUpload"] = json!(c["dateUpload"].as_i64().unwrap() + later);
                    c
                })
                .collect()
        };
        for chapters in [
            other("Flame", 0),
            other("Asura", 90 * 24 * 3600 * 1000),
            listed("new", 3),
            vec![],
        ] {
            let mut series = renamed_pair();
            assert!(!follow_rename(
                &mut series,
                "1",
                "/x1-old",
                Some("/x1-new"),
                &chapters
            ));
            assert_eq!(json!(series), json!(renamed_pair()));
        }
    }

    #[test]
    fn a_synced_split_entry_leaves_the_server_too() {
        let mut series = renamed_pair();
        series[1].in_library = true;
        series[1].sync = Some(Default::default());
        assert!(follow_rename(
            &mut series,
            "1",
            "/x1-old",
            Some("/x1-new"),
            &listed("new", 5)
        ));
        assert!(!series[1].in_library && series[1].progress.is_none());
        assert_eq!(find_series(&series, "1", "/x1-new"), Some(0));
    }

    #[test]
    fn a_search_results_id_replaces_a_wrong_one() {
        let saved = json!({ "url": "/m", "title": "Saved", "memo": { "id": "wrong" } });
        let found = |memo: Value| json!({ "url": "/m", "title": "Found", "memo": memo });
        let fixed = with_found_id(&saved, &found(json!({ "id": "right" }))).unwrap();
        assert_eq!(
            fixed,
            json!({ "url": "/m", "title": "Saved", "memo": { "id": "right" } })
        );
        assert!(with_found_id(&fixed, &found(json!({ "id": "right" }))).is_none());
        assert!(with_found_id(&saved, &found(json!({}))).is_none());
        assert!(with_found_id(&json!({ "url": "/m" }), &found(json!({ "id": "right" }))).is_some());
    }

    #[test]
    fn relative_times() {
        let now = 1_763_337_600_000;
        assert_eq!(ago(now - 30_000, now), "just now");
        assert_eq!(ago(now - 5 * 60_000, now), "5 min ago");
        assert_eq!(ago(now - 3 * 3_600_000, now), "3 h ago");
        assert_eq!(ago(now - 30 * 3_600_000, now), "Yesterday");
        assert_eq!(ago(now - 4 * 86_400_000, now), "4 days ago");
        assert_eq!(ago(now - 40 * 86_400_000, now), "2025-10-08");
    }

    #[test]
    fn continue_reading_never_falls_back_to_an_older_chapter() {
        let mut s = Series::new("1".into(), "S".into(), json!({ "url": "/m" }));
        s.chapters = Arc::new(
            (0..4)
                .rev()
                .map(|i| json!({ "url": format!("/c{i}") }))
                .collect(),
        );
        let all = s.chapters.to_vec();
        let some = vec![all[0].clone(), all[3].clone()]; // c3 and c0
        assert_eq!(s.resume_at(&all), Some((3, 0)));
        s.progress = Some(Progress {
            chapter_url: "/c1".into(),
            chapter_name: "".into(),
            page: 5,
            pages: 9,
            at: 0,
        });
        assert_eq!(s.resume_at(&all), Some((2, 5)));
        assert_eq!(s.resume_at(&some), Some((0, 0)));
        assert_eq!(s.resume_at(&all[3..]), None);
        s.mark(&["/c3".into()], true);
        assert_eq!(s.resume_at(&some), None);
    }

    #[test]
    fn read_number_survives_unnumbered_and_hidden_chapters() {
        let mut s = Series::new("1".into(), "S".into(), json!({ "url": "/m" }));
        s.chapters = Arc::new(
            (0..5)
                .rev()
                .map(|i| json!({ "url": format!("/c{i}"), "chapterNumber": -1.0 }))
                .collect(),
        );
        s.mark(&["/c0".into(), "/c1".into()], true);
        s.progress = Some(Progress {
            chapter_url: "/c2".into(),
            chapter_name: "".into(),
            page: 0,
            pages: 2,
            at: 0,
        });
        assert_eq!(s.read_number(), 2.);
        Arc::make_mut(&mut s.chapters)[3] =
            json!({ "url": "/c1", "chapterNumber": -1.0, "name": "Chapter 7" });
        assert_eq!(s.read_number(), 7.);
        s.marks.clear();
        s.progress = Some(Progress {
            chapter_url: "/gone".into(),
            chapter_name: "Ch. 9".into(),
            page: 1,
            pages: 2,
            at: 0,
        });
        assert_eq!(s.read_number(), 9.);
    }

    #[test]
    fn unread_counts_chapters_newer_than_the_latest_read() {
        let mut s = Series::new("1".into(), "S".into(), json!({ "url": "/m" }));
        s.in_library = true;
        s.chapters = Arc::new(
            (0..5)
                .rev()
                .map(|i| json!({ "url": format!("/c{i}") }))
                .collect(),
        );
        assert_eq!(s.unread(), 0);
        s.mark(&["/c1".into()], true);
        s.progress = Some(Progress {
            chapter_url: "/c1".into(),
            chapter_name: "".into(),
            page: 0,
            pages: 2,
            at: 0,
        });
        assert_eq!(s.unread(), 3); // c4, c3, c2
        assert_eq!(s.read_fraction(), Some(0.2));
        assert!(!s.caught_up());
        s.mark(
            &["/c0".into(), "/c2".into(), "/c3".into(), "/c4".into()],
            true,
        );
        s.progress = Some(Progress {
            chapter_url: "/c4".into(),
            chapter_name: "".into(),
            page: 1,
            pages: 2,
            at: 0,
        });
        assert!(s.caught_up());
    }

    #[test]
    fn server_categories_take_over_their_numbers() {
        let mut store = Store::load(std::env::temp_dir().join("nano-no-such-library.json"));
        let cat = |name: &str, order: i64| Category {
            name: name.into(),
            order,
            flags: 0,
            uid: order,
            version: 1,
            modified: 1,
        };
        store.data.categories = vec![cat("Reading", 1), cat("Plan", 2)];
        let mut s = Series::new("1".into(), "S".into(), json!({ "url": "/m" }));
        s.categories = vec![2]; // in Plan
        store.data.series.push(s);
        // The phone has Reading at 2 and a new Done at 3.
        store.take_categories(vec![cat("reading", 2), cat("Done", 3)], false);
        let by = |n: &str| {
            store
                .data
                .categories
                .iter()
                .find(|c| c.name.eq_ignore_ascii_case(n))
                .map(|c| c.order)
        };
        assert_eq!(by("Reading"), Some(2));
        let plan = by("Plan").unwrap();
        assert!(plan != 2 && plan != 3, "Plan moved out of the way");
        assert_eq!(
            store.data.series[0].categories,
            [plan],
            "its series moved with it"
        );
        assert_eq!(by("Done"), Some(3));
        assert!(store.categories_changed(), "the move gets sent");
    }

    #[test]
    fn a_paused_source_or_category_leaves_its_series_out() {
        let mut p = Prefs::default();
        let mut s = Series::new("1".into(), "S".into(), Value::Null);
        s.categories = vec![2, 3];
        assert!(!p.pauses(&s));
        flip(&mut p.paused_sources, "1".into());
        assert!(p.pauses(&s));
        flip(&mut p.paused_sources, "1".into());
        assert!(!p.pauses(&s));
        // One paused category is enough
        flip(&mut p.paused_categories, 3);
        assert!(p.pauses(&s));
    }

    #[test]
    fn new_chapters_download_for_the_chosen_series_only() {
        let mut p = Prefs {
            auto_download: true,
            ..Default::default()
        };
        let mut s = Series::new("1".into(), "S".into(), Value::Null);
        s.categories = vec![2, 3];
        assert!(p.downloads(&s), "all series");
        p.auto_by_category = true;
        assert!(!p.downloads(&s), "none chosen yet");
        p.auto_categories = vec![3];
        assert!(p.downloads(&s), "one chosen category is enough");
        s.auto_download = Some(false);
        assert!(!p.downloads(&s), "never wins");
        s = Series {
            auto_download: None,
            categories: vec![],
            ..s
        };
        assert!(!p.downloads(&s));
        p.auto_categories.push(NO_CATEGORY);
        assert!(p.downloads(&s));
        p.auto_download = false;
        assert!(!p.downloads(&s));
        s.auto_download = Some(true);
        assert!(p.downloads(&s), "always wins");
    }

    #[test]
    fn deleting_a_category_clears_its_nsfw_mark() {
        let mut store = Store::load(std::env::temp_dir().join("nano-no-such-library.json"));
        let cat = |name: &str, order: i64| Category {
            name: name.into(),
            order,
            flags: 0,
            uid: order,
            version: 1,
            modified: 1,
        };
        store.data.categories = vec![cat("Reading", 1), cat("Spicy", 2)];
        store.data.prefs.nsfw_categories = vec![2];
        store.data.prefs.paused_categories = vec![2];
        store.data.prefs.auto_categories = vec![2];
        store.data.prefs.start_on = "2".into();
        store.drop_category(2);
        assert!(store.data.prefs.nsfw_categories.is_empty());
        assert!(store.data.prefs.paused_categories.is_empty());
        assert!(store.data.prefs.auto_categories.is_empty());
        assert!(store.data.prefs.start_on.is_empty());
        // The next category gets number 2 again and starts unmarked.
        let order = store
            .data
            .categories
            .iter()
            .map(|c| c.order)
            .max()
            .map_or(1, |o| o + 1);
        assert!(!store.data.prefs.nsfw_categories.contains(&order));
    }

    #[test]
    fn renaming_a_category_keeps_names_unique() {
        let mut store = Store::load(std::env::temp_dir().join("nano-no-such-library.json"));
        let cat = |name: &str, order: i64| Category {
            name: name.into(),
            order,
            flags: 0,
            uid: order,
            version: 1,
            modified: 1,
        };
        store.data.categories = vec![cat("Reading", 1), cat("Plan", 2)];
        assert!(store.set_category_name(1, "Later"));
        assert_eq!(store.data.categories[0].name, "Later");
        assert!(
            !store.set_category_name(1, "plan"),
            "another category already has it"
        );
        assert!(
            !store.set_category_name(1, "   "),
            "an empty name is refused"
        );
        assert!(
            !store.set_category_name(9, "Ghost"),
            "an unknown order changes nothing"
        );
        assert_eq!(store.data.categories[0].name, "Later");
    }

    #[test]
    fn marks_determine_read_state_independently_of_progress() {
        let mut s = Series::new("1".into(), "S".into(), json!({ "url": "/m" }));
        s.chapters = Arc::new(
            (0..5)
                .rev()
                .map(|i| json!({ "url": format!("/c{i}") }))
                .collect(),
        );
        s.mark(&["/c1".into(), "/c0".into()], true);
        s.progress = Some(Progress {
            chapter_url: "/c2".into(),
            chapter_name: "".into(),
            page: 0,
            pages: 4,
            at: 0,
        });
        assert_eq!(s.read_flags(&s.chapters), [false, false, false, true, true]); // c4 c3 c2 c1 c0
        assert_eq!(s.unread(), 3);
        s.mark(&["/c4".into(), "/c3".into()], true);
        s.mark(&["/c0".into()], false);
        assert_eq!(s.read_flags(&s.chapters), [true, true, false, true, false]);
        assert_eq!(s.new_flags(&s.chapters), [false, false, false, false, true]);
        assert_eq!(s.unread(), 1);
        assert!(!s.caught_up());
        s.mark(&["/c2".into(), "/c0".into()], true);
        assert!(s.caught_up());
        s.toggle_bookmark("/c3");
        assert!(s.bookmarks.contains("/c3"));
        s.toggle_bookmark("/c3");
        assert!(s.bookmarks.is_empty());
    }

    #[test]
    fn chapters_are_marked_independently() {
        let mut s = Series::new("1".into(), "S".into(), json!({ "url": "/m" }));
        s.in_library = true;
        s.chapters = Arc::new(
            (1..=10)
                .rev()
                .map(|i| json!({ "url": format!("/c{i}"), "chapterNumber": i as f64 }))
                .collect(),
        );

        // Jumping to chapter 10 and finishing it marks only chapter 10 read.
        s.mark(&["/c10".into()], true);
        s.progress = Some(Progress {
            chapter_url: "/c10".into(),
            chapter_name: "Ch. 10".into(),
            page: 9,
            pages: 10,
            at: 100,
        });
        assert!(s.read_flags(&s.chapters)[0]);
        assert!(s.read_flags(&s.chapters)[1..].iter().all(|r| !*r));
        assert_eq!(s.unread(), 0);
        assert!(!s.caught_up());

        // Going back to chapter 5 and finishing it marks chapter 5 without clearing chapter 10.
        s.mark(&["/c5".into()], true);
        s.progress = Some(Progress {
            chapter_url: "/c5".into(),
            chapter_name: "Ch. 5".into(),
            page: 7,
            pages: 8,
            at: 200,
        });
        assert_eq!(s.marks.get("/c10"), Some(&true));
        assert_eq!(s.marks.get("/c5"), Some(&true));
        assert_eq!(s.marks.get("/c4"), None);
        assert_eq!(s.read_number(), 10.);
        assert_eq!(s.read_fraction(), Some(0.2));
    }

    #[test]
    fn legacy_progress_migrates_once_to_independent_marks() {
        let mut s: Series = serde_json::from_value(json!({
            "source": "1",
            "source_name": "S",
            "manga": { "url": "/m" },
            "in_library": true,
            "added_at": 0,
            "chapters": (0..5).rev().map(|i| json!({ "url": format!("/c{i}") })).collect::<Vec<_>>(),
            "progress": { "chapter_url": "/c2", "chapter_name": "", "page": 1, "pages": 2, "at": 100 },
            "marks": { "/c0": false }
        }))
        .unwrap();
        assert!(!s.independent_chapters);
        s.migrate_read_marks();
        assert!(s.independent_chapters);
        assert_eq!(s.marks.get("/c2"), Some(&true));
        assert_eq!(s.marks.get("/c1"), Some(&true));
        assert_eq!(s.marks.get("/c0"), Some(&false));
        assert_eq!(s.marks.get("/c3"), None);
        assert_eq!(s.marks.get("/c4"), None);

        // Second call does not re-migrate if user later marks c1 unread.
        s.mark(&["/c1".into()], false);
        s.migrate_read_marks();
        assert_eq!(s.marks.get("/c1"), Some(&false));
    }

    #[test]
    fn gaps_in_the_main_group_are_filled_by_others() {
        let ch =
            |url: &str, g: &str, n: f64| json!({ "url": url, "scanlator": g, "chapterNumber": n });
        let urls = |s: &Series| {
            s.visible()
                .iter()
                .map(|c| c["url"].as_str().unwrap().to_string())
                .collect::<Vec<_>>()
        };
        let mut s = Series::new("1".into(), "S".into(), json!({ "url": "/m" }));
        assert!(s.visible().is_empty());
        // B starts at 3 and skips 5, and A's 1 was uploaded last
        s.chapters = Arc::new(vec![
            ch("/a1", "A", 1.),
            ch("/b7", "B", 7.),
            ch("/b6", "B", 6.),
            ch("/a5", "A", 5.),
            ch("/c5", "C", 5.),
            ch("/b4", "B", 4.),
            ch("/a4", "A", 4.),
            ch("/b3", "B", 3.),
            ch("/a2", "A", 2.),
            ch("/bx", "B", -1.),
        ]);
        assert_eq!(
            urls(&s),
            ["/b7", "/b6", "/a5", "/b4", "/b3", "/a2", "/a1", "/bx"]
        );

        // Reading a filled gap doesn't switch the main group
        s.mark(
            &[
                "/a1".into(),
                "/a2".into(),
                "/b3".into(),
                "/b4".into(),
                "/bx".into(),
            ],
            true,
        );
        s.progress = Some(Progress {
            chapter_url: "/a5".into(),
            chapter_name: "5".into(),
            page: 0,
            pages: 9,
            at: 1,
        });
        assert_eq!(
            urls(&s),
            ["/b7", "/b6", "/a5", "/b4", "/b3", "/a2", "/a1", "/bx"]
        );
        assert_eq!(s.stats().unread_chapters, 3);
        s.mark(&["/a5".into(), "/b6".into(), "/b7".into()], true);
        assert!(s.stats().caught_up);

        // The release that was read is the one shown
        s.mark(&["/b4".into()], false);
        s.mark(&["/a4".into()], true);
        assert!(urls(&s).contains(&"/a4".to_string()) && !urls(&s).contains(&"/b4".to_string()));

        // A picked filter is left alone
        s.scanlators_chosen = true;
        s.hidden_scanlators = vec!["A".into(), "C".into()];
        assert_eq!(urls(&s), ["/b7", "/b6", "/b4", "/b3", "/bx"]);
    }

    #[test]
    fn gaps_are_not_filled_from_another_language() {
        let ch =
            |url: &str, g: &str, n: f64| json!({ "url": url, "scanlator": g, "chapterNumber": n });
        let mut s = Series::new("1".into(), "S".into(), json!({ "url": "/m" }));
        s.chapters = Arc::new(vec![
            ch("/4", "[es-la] C", 4.),
            ch("/3", "[en] A", 3.),
            ch("/2", "[en] A", 2.),
            ch("/1", "[en] B", 1.),
        ]);
        let urls: Vec<Value> = s.visible().iter().map(|c| c["url"].clone()).collect();
        assert_eq!(urls, ["/3", "/2", "/1"]);
    }

    #[test]
    fn a_number_only_a_hidden_group_has_stays_unread() {
        let ch =
            |url: &str, g: &str, n: f64| json!({ "url": url, "scanlator": g, "chapterNumber": n });
        let mut s = Series::new("1".into(), "S".into(), json!({ "url": "/m" }));
        s.chapters = Arc::new(vec![
            ch("/b2", "B", 2.),
            ch("/a2", "A", 2.),
            ch("/a1", "A", 1.),
            ch("/b1", "B", 1.),
        ]);
        s.hidden_scanlators = vec!["B".into()];
        s.scanlators_chosen = true;
        s.mark(&["/a1".into(), "/a2".into()], true);

        // Hidden releases of numbers already read add nothing
        assert!(s.stats().caught_up);
        assert_eq!(s.unread(), 0);

        // Chapter 3 is only out from the hidden group, twice over
        let mut list = vec![ch("/b3", "B", 3.), ch("/c3", "C", 3.)];
        list.extend(s.chapters.iter().cloned());
        s.chapters = Arc::new(list);
        s.hidden_scanlators.push("C".into());
        assert_eq!(
            s.stats(),
            Stats {
                unread: 1,
                unread_chapters: 1,
                caught_up: false,
                read_fraction: None
            }
        );
        assert_eq!(s.unread(), 1);
        assert_eq!(s.visible().len(), 2);

        // Reading either release of it is enough
        s.mark(&["/c3".into()], true);
        assert!(s.stats().caught_up);
        assert_eq!(s.unread(), 0);
    }

    #[test]
    fn hidden_groups_can_be_left_out_of_the_count() {
        let ch =
            |url: &str, g: &str, n: f64| json!({ "url": url, "scanlator": g, "chapterNumber": n });
        let mut s = Series::new("1".into(), "S".into(), json!({ "url": "/m" }));
        s.hidden_scanlators = vec!["B".into()];
        s.scanlators_chosen = true;
        s.chapters = Arc::new(vec![ch("/b2", "B", 2.), ch("/a1", "A", 1.)]);
        s.mark(&["/a1".into()], true);
        let stats = |s: &Series| s.stats_of(&s.counted_by(true));
        assert!(!s.stats().caught_up);
        assert!(stats(&s).caught_up);

        // Reading the hidden release doesn't cover the one you want
        s.mark(&["/b2".into()], true);
        s.chapters = Arc::new(vec![
            ch("/a2", "A", 2.),
            ch("/b2", "B", 2.),
            ch("/a1", "A", 1.),
        ]);
        assert!(s.stats().caught_up);
        assert_eq!(
            stats(&s),
            Stats {
                unread: 1,
                unread_chapters: 1,
                caught_up: false,
                read_fraction: None
            }
        );
        s.mark(&["/a2".into()], true);
        assert!(stats(&s).caught_up);
    }

    #[test]
    fn older_numbers_only_a_hidden_group_has_count_too() {
        let ch =
            |url: &str, g: &str, n: f64| json!({ "url": url, "scanlator": g, "chapterNumber": n });
        let mut s = Series::new("1".into(), "S".into(), json!({ "url": "/m" }));
        s.chapters = Arc::new(vec![
            ch("/a3", "A", 3.),
            ch("/b2.5", "B", 2.5),
            ch("/b2", "B", 2.),
            ch("/a1", "A", 1.),
        ]);
        s.hidden_scanlators = vec!["B".into()];
        s.scanlators_chosen = true;
        s.mark(&["/a1".into(), "/a3".into()], true);
        assert_eq!(
            s.stats(),
            Stats {
                unread: 0,
                unread_chapters: 2,
                caught_up: false,
                read_fraction: None
            }
        );
        assert!(s.stats_of(&s.counted_by(true)).caught_up);
        s.mark(&["/b2".into(), "/b2.5".into()], true);
        assert!(s.stats().caught_up);
    }

    #[test]
    fn reading_one_groups_release_covers_the_others() {
        let ch =
            |url: &str, g: &str, n: f64| json!({ "url": url, "scanlator": g, "chapterNumber": n });
        let mut s = Series::new("1".into(), "S".into(), json!({ "url": "/m" }));
        s.chapters = Arc::new(vec![
            ch("/b16", "B", 16.),
            ch("/a16", "A", 16.),
            ch("/b15", "B", 15.),
            ch("/a15", "A", 15.),
        ]);
        s.scanlators_chosen = true;
        s.mark(&["/a15".into(), "/a16".into()], true);
        let done = Stats {
            unread: 0,
            unread_chapters: 0,
            caught_up: true,
            read_fraction: None,
        };
        // Both shown, then only the one that wasn't read, then only the one that was
        for hidden in [vec![], vec!["A".to_string()], vec!["B".to_string()]] {
            s.hidden_scanlators = hidden;
            assert_eq!(s.stats(), done);
        }

        // A chapter nobody's release of was read counts once
        let mut list = vec![ch("/b17", "B", 17.), ch("/a17", "A", 17.)];
        list.extend(s.chapters.iter().cloned());
        s.chapters = Arc::new(list);
        s.hidden_scanlators.clear();
        assert_eq!(
            s.stats(),
            Stats {
                unread: 1,
                unread_chapters: 1,
                caught_up: false,
                read_fraction: None
            }
        );

        // Two parts from one group share a number, and each needs reading
        s.hidden_scanlators.clear();
        s.chapters = Arc::new(vec![ch("/a16-2", "A", 16.), ch("/a16", "A", 16.)]);
        assert_eq!(s.stats().unread, 1);
        assert!(!s.stats().caught_up);
    }

    #[test]
    fn stats_of_matches_individual_methods() {
        let mut s = Series::new("1".into(), "S".into(), json!({ "url": "/m" }));
        let assert_parity = |s: &Series| {
            let mut copy = s.clone();
            copy.chapters = Arc::new(s.counted());
            copy.hidden_scanlators.clear();
            copy.scanlators_chosen = true;
            assert_eq!(
                copy.stats_of(&copy.chapters),
                Stats {
                    unread: copy.unread(),
                    unread_chapters: copy.unread_chapters(),
                    caught_up: copy.caught_up(),
                    read_fraction: copy.read_fraction(),
                }
            );
        };
        assert_parity(&s);
        s.chapters = Arc::new(
            (0..5)
                .rev()
                .map(|i| json!({ "url": format!("/c{i}") }))
                .collect(),
        );
        s.scanlators_chosen = true;
        assert_eq!(s.unread(), 0);
        assert_eq!(s.unread_chapters(), 5);
        assert_parity(&s);
        s.progress = Some(Progress {
            chapter_url: "/c2".into(),
            chapter_name: "".into(),
            page: 0,
            pages: 4,
            at: 0,
        });
        assert_parity(&s);
        s.mark(&["/c4".into(), "/c3".into()], true);
        s.mark(&["/c0".into()], false);
        assert_parity(&s);
        s.mark(&["/c2".into(), "/c0".into()], true);
        assert_parity(&s);
        s.progress = Some(Progress {
            chapter_url: "/c4".into(),
            chapter_name: "".into(),
            page: 1,
            pages: 2,
            at: 0,
        });
        s.marks.clear();
        assert_parity(&s);
    }

    #[test]
    fn arc_vec_json_round_trip() {
        let mut s = Series::new("1".into(), "S".into(), json!({ "url": "/m" }));
        s.chapters = Arc::new(vec![json!({ "url": "/c1", "memo": { "k": "v" } })]);
        let encoded = serde_json::to_string(&s).unwrap();
        assert!(encoded.contains(r#""chapters":[{"#));
        let decoded: Series = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded.chapters.as_ref(), s.chapters.as_ref());
    }

    #[test]
    fn clear_and_undo_history() {
        let mut lib = Series::new("1".into(), "S".into(), json!({ "url": "/a" }));
        lib.in_library = true;
        lib.progress = Some(Progress {
            chapter_url: "/c1".into(),
            chapter_name: "Ch.1".into(),
            page: 1,
            pages: 5,
            at: 100,
        });

        let mut transient = Series::new("1".into(), "S".into(), json!({ "url": "/b" }));
        transient.progress = Some(Progress {
            chapter_url: "/c2".into(),
            chapter_name: "Ch.2".into(),
            page: 2,
            pages: 5,
            at: 200,
        });

        let mut series = vec![lib, transient];
        let single = clear_progress_for(&mut series, "1", "/b", 500).unwrap();
        assert!(matches!(single, HistoryEntry::Dropped(_)));
        series.retain(Series::kept);
        assert_eq!(series.len(), 1);
        assert_eq!(series[0].url(), "/a");

        // Undo re-inserts a dropped non-library series.
        restore_progress_entries(&mut series, vec![single]);
        assert_eq!(series.len(), 2);
        assert_eq!(series[1].url(), "/b");
        assert_eq!(series[1].progress.as_ref().map(|p| p.at), Some(200));

        // Clear all produces Progress for library series and Dropped for transient ones.
        let snapshot = clear_all_progress(&mut series, 600);
        assert_eq!(snapshot.len(), 2);
        series.retain(Series::kept);
        assert_eq!(series.len(), 1);
        assert!(series[0].in_library);
        assert!(series[0].progress.is_none());
        assert_eq!(series[0].history_cleared_at, 600);

        // Reading /a again before Undo must not be overwritten by Undo.
        series[0].progress = Some(Progress {
            chapter_url: "/c9".into(),
            chapter_name: "Ch.9".into(),
            page: 0,
            pages: 4,
            at: 700,
        });
        restore_progress_entries(&mut series, snapshot);
        assert_eq!(series.len(), 2, "dropped transient series is restored");
        assert_eq!(
            series[0].progress.as_ref().map(|p| p.chapter_url.as_str()),
            Some("/c9")
        );
        // Sequential individual removals accumulate and restore together.
        let e1 = clear_progress_for(&mut series, "1", "/a", 800).unwrap();
        let e2 = clear_progress_for(&mut series, "1", "/b", 810).unwrap();
        series.retain(Series::kept);
        assert_eq!(series.len(), 1);
        assert!(series[0].progress.is_none());
        restore_progress_entries(&mut series, vec![e1, e2]);
        assert_eq!(series.len(), 2);
        assert_eq!(
            series[0].progress.as_ref().map(|p| p.chapter_url.as_str()),
            Some("/c9")
        );
        assert_eq!(
            series[1].progress.as_ref().map(|p| p.chapter_url.as_str()),
            Some("/c2")
        );
    }

    #[test]
    fn auto_track_on_mark_read_round_trips_and_detects_lagging_trackers() {
        for mode in [
            AutoTrackOnMarkRead::Never,
            AutoTrackOnMarkRead::Ask,
            AutoTrackOnMarkRead::Always,
        ] {
            let encoded = serde_json::to_string(&mode).unwrap();
            let back: AutoTrackOnMarkRead = serde_json::from_str(&encoded).unwrap();
            assert_eq!(back, mode);
        }

        let mut s = Series::new("1".into(), "S".into(), json!({ "url": "/a" }));
        s.chapters = Arc::new(vec![
            json!({ "url": "/c3", "chapterNumber": 3.0 }),
            json!({ "url": "/c2", "chapterNumber": 2.0 }),
            json!({ "url": "/c1", "chapterNumber": 1.0 }),
        ]);
        s.tracks = vec![Track {
            tracker: 1,
            last_read: 1.,
            ..Track::default()
        }];

        // Nothing read yet: no update needed.
        assert_eq!(Store::pending_track_chapter(&s, |id| id == 1), None);

        // Chapter 2 marked read while tracker 1 is at 1 (signed in): returns 2.0.
        s.mark(&["/c2".into()], true);
        assert_eq!(Store::pending_track_chapter(&s, |id| id == 1), Some(2.0));
        // Signed-out tracker does not trigger prompt.
        assert_eq!(Store::pending_track_chapter(&s, |_| false), None);

        // Once tracker catches up to chapter 2, prompt is no longer needed.
        s.tracks[0].last_read = 2.0;
        assert_eq!(Store::pending_track_chapter(&s, |id| id == 1), None);
    }

    #[test]
    fn prefs_incognito_disabled_sources_repos_and_trust() {
        let mut p = Prefs::default();
        assert!(!p.is_incognito(Some("pkg.a")));

        // Per-extension incognito matches only that package when app-wide is off.
        p.toggle_incognito_ext("pkg.a");
        assert!(p.is_incognito(Some("pkg.a")));
        assert!(!p.is_incognito(Some("pkg.b")));
        assert!(!p.is_incognito(None));

        // App-wide incognito applies everywhere.
        p.incognito = true;
        assert!(p.is_incognito(Some("pkg.b")));
        assert!(p.is_incognito(None));

        // Source disable, repo disable, and revocable extension trust helpers are idempotent.
        p.set_source_disabled("src1", true);
        p.set_source_disabled("src1", true);
        assert_eq!(p.disabled_sources, vec!["src1"]);
        p.toggle_source_disabled("src1");
        assert!(p.disabled_sources.is_empty());

        p.toggle_repo_disabled("https://r.example/index.json");
        assert_eq!(p.disabled_repos, vec!["https://r.example/index.json"]);
        p.toggle_repo_disabled("https://r.example/index.json");
        assert!(p.disabled_repos.is_empty());

        p.set_untrusted("pkg.bad", true);
        p.set_untrusted("pkg.bad", true);
        assert_eq!(p.untrusted_extensions, vec!["pkg.bad"]);
        p.set_untrusted("pkg.bad", false);
        assert!(p.untrusted_extensions.is_empty());
    }

    #[test]
    fn chapter_progress_is_per_chapter() {
        let p = ChapterProgress {
            page: 11,
            pages: 30,
        };
        assert!(p.partial());
        assert!(
            !ChapterProgress {
                page: 29,
                pages: 30
            }
            .partial()
        );

        let mut s = Series::new("1".into(), "S".into(), json!({ "url": "/m" }));
        s.set_progress(Progress {
            chapter_url: "/c1".into(),
            chapter_name: "Ch. 1".into(),
            page: 11,
            pages: 30,
            at: 100,
        });
        assert_eq!(s.resume_page("/c1"), 11);
        s.mark(&["/c1".into()], false);
        assert!(s.chapter_progress.is_empty());
        assert_eq!(s.resume_page("/c1"), 0);

        s.set_progress(Progress {
            chapter_url: "/c2".into(),
            chapter_name: "Ch. 2".into(),
            page: 5,
            pages: 20,
            at: 200,
        });
        let mut list = vec![s];
        clear_all_progress(&mut list, 300);
        assert!(list[0].chapter_progress.is_empty());
    }

    #[test]
    fn tri_state_allows_matches_animetail_semantics() {
        assert!(TriState::Ignore.allows(true) && TriState::Ignore.allows(false));
        assert!(TriState::Include.allows(true) && !TriState::Include.allows(false));
        assert!(!TriState::Exclude.allows(true) && TriState::Exclude.allows(false));
    }

    #[test]
    fn library_filters_count_active() {
        assert_eq!(LibraryFilters::default().active(), 0);
        let f = LibraryFilters {
            downloaded: TriState::Include,
            unread: TriState::Exclude,
            started: TriState::Ignore,
            bookmarked: TriState::Ignore,
            completed: TriState::Ignore,
            tracked: TriState::Include,
            suggestive: TriState::Exclude,
        };
        assert_eq!(f.active(), 4);
    }

    #[test]
    fn tracker_scores_normalize_to_a_hundred() {
        let mut s = Series::new("1".into(), "S".into(), json!({ "url": "/a", "title": "A" }));
        s.tracks = vec![
            Track {
                tracker: 1,
                score: 8.0,
                ..Default::default()
            }, // MyAnimeList 0–10 → 80
            Track {
                tracker: 2,
                score: 90.0,
                ..Default::default()
            }, // AniList 0–100 → 90
            Track {
                tracker: 3,
                score: 16.0,
                ..Default::default()
            }, // Kitsu 2–20 → 80
            Track {
                tracker: 7,
                score: 7.5,
                ..Default::default()
            }, // MangaUpdates 0–10 → 75
            Track {
                tracker: 11,
                score: 60.0,
                ..Default::default()
            }, // MangaBaka 0–100 → 60
        ];
        assert_eq!(s.tracker_score(), 77.0);

        // Zero scores are unrated, and a series with none has no score.
        s.tracks = vec![
            Track {
                tracker: 1,
                score: 0.0,
                ..Default::default()
            },
            Track {
                tracker: 2,
                score: 0.0,
                ..Default::default()
            },
        ];
        assert_eq!(s.tracker_score(), -1.0);
        s.tracks.clear();
        assert_eq!(s.tracker_score(), -1.0);
    }

    #[test]
    fn doh_presets_and_solver_defaults() {
        let defaults = Prefs::default();
        assert!(defaults.solver_enabled);
        assert_eq!(defaults.solver_timeout_secs, 60);
        assert_eq!(defaults.doh_provider, DohProvider::Off);

        assert_eq!(
            DohProvider::Off.preset_config("https://x", "1.1.1.1"),
            (String::new(), Vec::new())
        );
        assert_eq!(
            DohProvider::Cloudflare.preset_config("", ""),
            (
                "https://cloudflare-dns.com/dns-query".into(),
                vec!["1.1.1.1".into(), "1.0.0.1".into()]
            )
        );
        assert_eq!(
            DohProvider::Custom.preset_config(
                " https://dns.example/dns-query ",
                "1.1.1.1, 8.8.8.8 9.9.9.9"
            ),
            (
                "https://dns.example/dns-query".into(),
                vec!["1.1.1.1".into(), "8.8.8.8".into(), "9.9.9.9".into()]
            )
        );

        let mut s1 = Series::new("1".into(), "S".into(), json!({ "url": "/a" }));
        s1.reading_mode = SeriesReadingMode::Rtl;
        let mut s2 = Series::new("2".into(), "S".into(), json!({ "url": "/b" }));
        s2.reading_mode = SeriesReadingMode::Default;
        let mut list = vec![s1, s2];
        assert_eq!(reset_series_viewer_flags(&mut list), 1);
        assert_eq!(list[0].reading_mode, SeriesReadingMode::Default);
        assert_eq!(reset_series_viewer_flags(&mut list), 0);
    }

    #[test]
    fn content_filter_tri_state_rules() {
        assert!(ContentFilter::Safe.allows(false, false));
        assert!(!ContentFilter::Safe.allows(false, true));
        assert!(!ContentFilter::Safe.allows(true, false));

        assert!(ContentFilter::Mixed.allows(false, false));
        assert!(ContentFilter::Mixed.allows(false, true));
        assert!(!ContentFilter::Mixed.allows(true, false));

        assert!(ContentFilter::All.allows(false, false));
        assert!(ContentFilter::All.allows(false, true));
        assert!(ContentFilter::All.allows(true, false));
        assert!(ContentFilter::All.allows(true, true));
    }
}

#[cfg(test)]
#[test]
fn prefs_read_from_old_files() {
    let d: Data =
        serde_json::from_str(r#"{"series":[],"vertical_reader":true,"host_heap_mb":128}"#).unwrap();
    assert!(d.prefs.vertical_reader && !d.prefs.auto_download);
    assert_eq!(d.prefs.host_heap_mb, Some(128));
    assert!(
        serde_json::to_string(&d)
            .unwrap()
            .contains(r#""vertical_reader":true"#)
    );
}

#[cfg(test)]
#[test]
fn the_old_json_library_moves_into_sqlite_once() {
    let dir = std::env::temp_dir().join(format!("nano-move-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let json = dir.join("library.json");
    let mut s = Series::new(
        "1".into(),
        "S".into(),
        serde_json::json!({ "url": "/m", "title": "T" }),
    );
    s.in_library = true;
    s.chapters = Arc::new(vec![serde_json::json!({ "url": "/c1" })]);
    let data = Data {
        series: vec![s],
        ..Default::default()
    };
    std::fs::write(&json, serde_json::to_vec(&data).unwrap()).unwrap();

    let store = Store::load(json.clone());
    assert_eq!(store.all_series().len(), 1);
    assert!(dir.join("library.db").exists());
    assert!(!json.exists() && dir.join("library.json.pre-sqlite").exists());

    let again = Store::load(json);
    assert_eq!(again.all_series()[0].chapters.len(), 1);
    assert!(again.all_series()[0].in_library);
}

#[cfg(test)]
#[test]
#[ignore]
fn sqlite_matches_json_on_a_real_library() {
    use std::time::Instant;
    let src: PathBuf = std::env::var_os("NANO_BENCH_FILE")
        .expect("set NANO_BENCH_FILE")
        .into();
    let dir = std::env::temp_dir().join(format!("nano-real-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let json = dir.join("library.json");
    std::fs::copy(&src, &json).unwrap();
    let ms = |t: Instant| t.elapsed().as_secs_f64() * 1e3;

    let t = Instant::now();
    let mut expected: Data = serde_json::from_slice(&std::fs::read(&json).unwrap()).unwrap();
    for s in &mut expected.series {
        s.migrate_read_marks();
    }
    println!("BENCH json_load_ms {:.1}", ms(t));
    let want = serde_json::to_value(&expected.series).unwrap();

    let t = Instant::now();
    let first = Store::load(json.clone());
    println!("BENCH migrate_ms {:.1}", ms(t));
    assert_eq!(
        serde_json::to_value(first.all_series()).unwrap(),
        want,
        "migrated library differs"
    );
    drop(first);

    let t = Instant::now();
    let second = Store::load(json.clone());
    println!("BENCH sqlite_load_ms {:.1}", ms(t));
    assert_eq!(
        serde_json::to_value(second.all_series()).unwrap(),
        want,
        "reloaded library differs"
    );
    drop(second);

    let json_bytes = std::fs::metadata(dir.join("library.json.pre-sqlite"))
        .unwrap()
        .len();
    let db_bytes = std::fs::metadata(dir.join("library.db")).unwrap().len();
    println!("BENCH json_bytes {json_bytes} db_bytes {db_bytes}");

    // Reading on in one series, saved the old way and the new way.
    let mut db = db::Db::new(dir.join("library.db"));
    let mut data = db.load().unwrap().unwrap();
    let p = data
        .series
        .iter()
        .position(|s| s.progress.is_some())
        .unwrap_or(0);
    data.series[p].progress = Some(Progress {
        chapter_url: "/x".into(),
        chapter_name: "x".into(),
        page: 7,
        pages: 9,
        at: 1,
    });
    let t = Instant::now();
    let rows = db.save(data.clone()).unwrap();
    println!("BENCH sqlite_one_change_save_ms {:.2} rows {rows}", ms(t));
    let t = Instant::now();
    let rows = db.save(data.clone()).unwrap();
    println!("BENCH sqlite_no_change_save_ms {:.2} rows {rows}", ms(t));
    let t = Instant::now();
    std::fs::write(dir.join("old.json"), serde_json::to_vec(&data).unwrap()).unwrap();
    println!("BENCH json_save_ms {:.2}", ms(t));
}

#[cfg(test)]
fn migrated(name: &str) -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("nano-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let json = dir.join("library.json");
    let mut s = Series::new(
        "1".into(),
        "S".into(),
        serde_json::json!({ "url": "/m", "title": "T" }),
    );
    s.in_library = true;
    s.chapters = Arc::new(vec![serde_json::json!({ "url": "/c1" })]);
    std::fs::write(
        &json,
        serde_json::to_vec(&Data {
            series: vec![s],
            ..Default::default()
        })
        .unwrap(),
    )
    .unwrap();
    drop(Store::load(json.clone()));
    (dir, json)
}

#[cfg(test)]
#[test]
fn a_library_from_a_newer_nano_is_spotted_and_left_alone() {
    let (dir, json) = migrated("too-new");
    assert!(!Store::too_new(&json));
    let db = dir.join("library.db");
    rusqlite::Connection::open(&db)
        .unwrap()
        .pragma_update(None, "user_version", 999)
        .unwrap();
    let before = std::fs::read(&db).unwrap();
    assert!(Store::too_new(&json));
    assert_eq!(std::fs::read(&db).unwrap(), before);
    assert!(!dir.join("library.db.broken").exists());
    wreck(&dir);
    assert!(
        !Store::too_new(&json),
        "a broken one still goes to recovery"
    );
    assert!(!Store::too_new(&dir.join("none.json")));
}

#[cfg(test)]
fn wreck(dir: &Path) {
    std::fs::write(dir.join("library.db"), vec![0xAB; 4096]).unwrap();
    let _ = std::fs::remove_file(dir.join("library.db-wal"));
    let _ = std::fs::remove_file(dir.join("library.db-shm"));
}

#[cfg(test)]
#[test]
fn a_broken_database_comes_back_from_the_last_backup() {
    let (dir, json) = migrated("from-backup");
    assert!(
        dir.join("library.db.bak").exists(),
        "the first launch keeps a backup"
    );
    // Something done after the upgrade, then another backup, then the database breaks.
    let mut db = db::Db::new(dir.join("library.db"));
    let mut data = db.load().unwrap().unwrap();
    data.series[0].added_at = 42;
    db.save(data).unwrap();
    drop(db);
    db::backup(&dir.join("library.db"), &dir.join("library.db.bak")).unwrap();
    wreck(&dir);

    let store = Store::load(json);
    assert_eq!(store.all_series().len(), 1);
    assert_eq!(
        store.all_series()[0].added_at,
        42,
        "newer than the copy kept at the upgrade"
    );
    assert!(dir.join("library.db.broken").exists());
}

#[cfg(test)]
#[test]
fn without_a_backup_it_falls_back_to_the_copy_kept_at_the_upgrade() {
    let (dir, json) = migrated("from-snapshot");
    std::fs::remove_file(dir.join("library.db.bak")).unwrap();
    wreck(&dir);

    let store = Store::load(json.clone());
    assert_eq!(store.all_series().len(), 1);
    assert!(store.all_series()[0].in_library);
    assert!(dir.join("library.db.broken").exists());
    assert!(
        dir.join("library.json.pre-sqlite").exists(),
        "the snapshot stays for next time"
    );
    assert!(!json.exists());
    drop(store);
    assert_eq!(
        Store::load(json).all_series().len(),
        1,
        "the rebuilt database loads"
    );
}

#[cfg(test)]
#[test]
fn with_nothing_left_it_starts_empty_instead_of_failing() {
    let (dir, json) = migrated("nothing-left");
    std::fs::remove_file(dir.join("library.db.bak")).unwrap();
    std::fs::remove_file(dir.join("library.json.pre-sqlite")).unwrap();
    wreck(&dir);
    assert!(Store::load(json).all_series().is_empty());
}

#[cfg(test)]
#[test]
fn a_custom_cover_does_not_keep_a_removed_series_by_itself() {
    let mut s = Series::new("1".into(), "A".into(), serde_json::json!({ "url": "/a" }));
    s.custom_cover = Some("cover.png".into());
    assert!(!s.kept());
    assert!(
        !s.retained(),
        "a cover-only record needs its file to still exist"
    );
}

#[cfg(test)]
#[test]
fn undoing_a_removal_brings_the_series_back_and_resends_it() {
    let mut old = Series::new("1".into(), "A".into(), serde_json::json!({ "url": "/a" }));
    old.in_library = true;
    old.added_at = 42;
    let mut meta = crate::sync::Meta::default();
    meta.sent.in_library = true;
    old.sync = Some(meta);
    let mut kept = vec![old.clone()];
    kept[0].in_library = false;
    restore_removed(&mut kept, vec![old.clone()]);
    assert!(kept.len() == 1 && kept[0].in_library && kept[0].added_at == 42);
    let mut dropped = vec![];
    restore_removed(&mut dropped, vec![old]);
    assert!(dropped[0].in_library && crate::sync::unsent(&dropped[0]));
}

#[cfg(test)]
#[test]
fn undoing_a_group_mark_brings_back_what_was_read() {
    let chapter = |n: i64| serde_json::json!({ "url": format!("/c{n}"), "name": format!("Chapter {n}"), "chapterNumber": n });
    let mut s = Series::new("1".into(), "S".into(), serde_json::json!({ "url": "/m" }));
    s.chapters = Arc::new(vec![chapter(3), chapter(2), chapter(1)]);
    s.scanlators_chosen = true;
    s.mark(&["/c1".into()], true);
    s.set_progress(Progress {
        chapter_url: "/c2".into(),
        chapter_name: "Chapter 2".into(),
        page: 4,
        pages: 10,
        at: 5,
    });
    let (marks, pages) = (s.marks.clone(), s.chapter_progress.clone());

    let old = mark_all(&mut s, true).unwrap();
    assert!(s.stats().caught_up && old.read_number < s.read_number());
    // Nothing left to mark, so nothing to undo
    assert!(mark_all(&mut s, true).is_none());
    old.restore(&mut s);
    assert_eq!((&s.marks, s.chapter_progress == pages), (&marks, true));

    mark_all(&mut s, false).unwrap().restore(&mut s);
    assert_eq!(s.marks, marks);
}

#[cfg(test)]
#[test]
fn export_dir_resolves_default_tilde_and_custom() {
    let home = PathBuf::from("/home/tester");
    let default = home.join("Downloads");
    assert_eq!(
        resolve_export_dir_with("", Some(&home), default.clone()),
        default
    );
    assert_eq!(
        resolve_export_dir_with("   ", Some(&home), default.clone()),
        default
    );
    assert_eq!(
        resolve_export_dir_with("~", Some(&home), default.clone()),
        home
    );
    assert_eq!(
        resolve_export_dir_with("~/Pictures/Manga", Some(&home), default.clone()),
        home.join("Pictures/Manga")
    );
    assert_eq!(
        resolve_export_dir_with(" /tmp/custom-exports ", Some(&home), default),
        PathBuf::from("/tmp/custom-exports")
    );
}

#[cfg(test)]
#[test]
fn locale_is_japanese_detects_ja_locales() {
    for ja in [
        "ja_JP.UTF-8",
        "ja-JP",
        "ja",
        "JA_JP",
        "jpn_JP.UTF-8",
        "ja:en_US",
    ] {
        assert!(locale_is_japanese(ja), "{ja} should match Japanese");
    }
    for non_ja in ["en_US.UTF-8", "en_US:ja", "C", "", "fr_FR.UTF-8"] {
        assert!(
            !locale_is_japanese(non_ja),
            "{non_ja} should not match Japanese"
        );
    }
}

#[cfg(test)]
#[test]
fn default_category_matches_empty_and_does_not_collide_with_order_zero() {
    assert!(in_category(&[], DEFAULT_CATEGORY));
    assert!(!in_category(&[0], DEFAULT_CATEGORY));
    assert!(!in_category(&[], 0));
    assert!(in_category(&[0], 0));

    assert!(matches_category_scope(&[], &[], &[]));
    assert!(matches_category_scope(&[], &[DEFAULT_CATEGORY], &[]));
    assert!(!matches_category_scope(&[0], &[DEFAULT_CATEGORY], &[]));
    assert!(!matches_category_scope(
        &[],
        &[DEFAULT_CATEGORY],
        &[DEFAULT_CATEGORY]
    ));
    assert!(matches_category_scope(&[0], &[0], &[DEFAULT_CATEGORY]));
    assert!(!matches_category_scope(&[], &[0], &[]));
}

fn remap_category_orders(
    list: &mut Vec<i64>,
    remap: &std::collections::HashMap<i64, i64>,
    removed: &std::collections::HashSet<i64>,
) {
    let mut next = Vec::with_capacity(list.len());
    for &o in list.iter() {
        if removed.contains(&o) {
            continue;
        }
        let mapped = *remap.get(&o).unwrap_or(&o);
        if !next.contains(&mapped) {
            next.push(mapped);
        }
    }
    *list = next;
}

fn apply_category_order_changes(
    series: &mut [Series],
    prefs: &mut Prefs,
    remap: &std::collections::HashMap<i64, i64>,
    removed: &std::collections::HashSet<i64>,
) {
    let update_list = |list: &mut Vec<i64>| remap_category_orders(list, remap, removed);
    for s in series {
        update_list(&mut s.categories);
        if let Some(m) = s.sync.as_mut() {
            update_list(&mut m.sent.categories);
        }
        if let Some(m) = s.sync1.as_mut() {
            update_list(&mut m.sent.categories);
        }
    }
    for list in [
        &mut prefs.nsfw_categories,
        &mut prefs.paused_categories,
        &mut prefs.auto_categories,
        &mut prefs.remove_exclude_categories,
        &mut prefs.auto_download_include,
        &mut prefs.auto_download_exclude,
        &mut prefs.library_update_include,
        &mut prefs.library_update_exclude,
    ] {
        update_list(list);
    }
    let mut next_sorts = std::collections::HashMap::new();
    for (&k, &v) in &prefs.category_sorts {
        if !removed.contains(&k) {
            next_sorts.insert(*remap.get(&k).unwrap_or(&k), v);
        }
    }
    prefs.category_sorts = next_sorts;
    if !removed.is_empty() && !prefs.category_tab_order.is_empty() {
        prefs.category_tab_order.retain(|o| !removed.contains(o));
    }
    if let Ok(id) = prefs.start_on.parse::<i64>() {
        if removed.contains(&id) {
            prefs.start_on.clear();
        } else if let Some(&mapped) = remap.get(&id) {
            prefs.start_on = mapped.to_string();
        }
    }
}

#[cfg(test)]
#[test]
fn reordering_categories_remaps_series_and_prefs() {
    let mut store = Store::load(std::env::temp_dir().join("nano-no-such-reorder.json"));
    store.data.categories = vec![
        Category {
            name: "Alpha".into(),
            order: 0,
            flags: 0,
            uid: 1,
            version: 1,
            modified: 1,
        },
        Category {
            name: "Beta".into(),
            order: 1,
            flags: 0,
            uid: 2,
            version: 1,
            modified: 1,
        },
        Category {
            name: "Gamma".into(),
            order: 2,
            flags: 0,
            uid: 3,
            version: 1,
            modified: 1,
        },
    ];
    let mut s_alpha = Series::new("s".into(), "S".into(), serde_json::json!({ "url": "/a" }));
    s_alpha.categories = vec![0];
    let mut s_gamma = Series::new("s".into(), "S".into(), serde_json::json!({ "url": "/g" }));
    s_gamma.categories = vec![2, 1];
    store.data.series = vec![s_alpha, s_gamma];
    store.data.prefs.nsfw_categories = vec![2, DEFAULT_CATEGORY];
    store
        .data
        .prefs
        .category_sorts
        .insert(2, (LibrarySort::DateAdded, true));
    store
        .data
        .prefs
        .category_sorts
        .insert(DEFAULT_CATEGORY, (LibrarySort::Title, false));
    store.data.prefs.start_on = "2".into();

    let remap = store.reorder_category_orders(2, 0);
    assert_eq!(remap.get(&2), Some(&0));
    assert_eq!(remap.get(&0), Some(&1));
    assert_eq!(remap.get(&1), Some(&2));

    let ordered: Vec<(String, i64)> = store
        .categories()
        .into_iter()
        .map(|c| (c.name, c.order))
        .collect();
    assert_eq!(
        ordered,
        vec![("Gamma".into(), 0), ("Alpha".into(), 1), ("Beta".into(), 2)]
    );
    assert_eq!(store.data.series[0].categories, [1]);
    assert_eq!(store.data.series[1].categories, [0, 2]);
    assert_eq!(store.data.prefs.nsfw_categories, [0, DEFAULT_CATEGORY]);
    assert_eq!(
        store.data.prefs.category_sorts.get(&0),
        Some(&(LibrarySort::DateAdded, true))
    );
    assert_eq!(
        store.data.prefs.category_sorts.get(&DEFAULT_CATEGORY),
        Some(&(LibrarySort::Title, false))
    );
    assert_eq!(store.data.prefs.start_on, "0");
    store.drop_category(0);
    assert!(store.data.prefs.start_on.is_empty());
    assert!(store.categories_changed());
}

#[cfg(test)]
#[test]
fn reordering_builtin_all_and_default_tabs_keeps_sync_clean_and_survives_custom_sync() {
    let mut store = Store::load(std::env::temp_dir().join("nano-no-such-tab-order.json"));
    store.data.categories = vec![
        Category {
            name: "Alpha".into(),
            order: 0,
            flags: 0,
            uid: 1,
            version: 1,
            modified: 1,
        },
        Category {
            name: "Beta".into(),
            order: 1,
            flags: 0,
            uid: 2,
            version: 1,
            modified: 1,
        },
        Category {
            name: "Gamma".into(),
            order: 2,
            flags: 0,
            uid: 3,
            version: 1,
            modified: 1,
        },
    ];
    let mut s_gamma = Series::new("s".into(), "S".into(), serde_json::json!({ "url": "/g" }));
    s_gamma.categories = vec![2];
    store.data.series = vec![s_gamma];
    store.data.prefs.nsfw_categories = vec![2];

    assert_eq!(
        store.category_display_order(),
        vec![ALL_CATEGORY, DEFAULT_CATEGORY, 0, 1, 2]
    );

    // Moving All down past Default and Alpha is local-only and must not dirty sync.
    let (changed, remap, sync_needed) = store.reorder_category_tab_orders(ALL_CATEGORY, 0);
    assert!(changed);
    assert!(remap.is_empty());
    assert!(!sync_needed);
    assert!(!store.categories_changed());
    assert_eq!(
        store.category_display_order(),
        vec![DEFAULT_CATEGORY, 0, ALL_CATEGORY, 1, 2]
    );

    // Moving Gamma ahead of Alpha dirties sync and updates custom orders while keeping All/Default slots.
    let (changed2, remap2, sync_needed2) = store.reorder_category_tab_orders(2, 0);
    assert!(changed2);
    assert!(sync_needed2);
    assert_eq!(remap2.get(&2), Some(&0));
    assert!(store.categories_changed());
    assert_eq!(store.data.series[0].categories, [0]);
    assert_eq!(store.data.prefs.nsfw_categories, [0]);
    assert_eq!(
        store.category_display_order(),
        vec![DEFAULT_CATEGORY, 0, 1, ALL_CATEGORY, 2]
    );
    let ordered: Vec<(String, i64)> = store
        .categories()
        .into_iter()
        .map(|c| (c.name, c.order))
        .collect();
    assert_eq!(
        ordered,
        vec![("Gamma".into(), 0), ("Alpha".into(), 1), ("Beta".into(), 2)]
    );

    // Server sync reordering custom categories keeps All/Default in their chosen slots.
    store.take_categories(
        vec![
            Category {
                name: "Beta".into(),
                order: 0,
                flags: 0,
                uid: 2,
                version: 3,
                modified: 1,
            },
            Category {
                name: "Alpha".into(),
                order: 1,
                flags: 0,
                uid: 1,
                version: 3,
                modified: 1,
            },
            Category {
                name: "Gamma".into(),
                order: 2,
                flags: 0,
                uid: 3,
                version: 3,
                modified: 1,
            },
        ],
        true,
    );
    assert_eq!(
        store.category_display_order(),
        vec![DEFAULT_CATEGORY, 0, 1, ALL_CATEGORY, 2]
    );

    // Deleting a custom category removes its slot while preserving built-in tabs.
    store.drop_category(1);
    assert_eq!(
        store.category_display_order(),
        vec![DEFAULT_CATEGORY, 0, ALL_CATEGORY, 2]
    );
}

#[cfg(test)]
#[test]
fn take_categories_renames_by_uid_reorders_without_dirtying_and_prunes_deleted() {
    let mut store = Store::load(std::env::temp_dir().join("nano-no-such-take-cats.json"));
    let alpha = Category {
        name: "Alpha".into(),
        order: 0,
        flags: 0,
        uid: 1001,
        version: 1,
        modified: 1,
    };
    let beta = Category {
        name: "Beta".into(),
        order: 1,
        flags: 0,
        uid: 1002,
        version: 1,
        modified: 1,
    };
    let doomed = Category {
        name: "Doomed".into(),
        order: 2,
        flags: 0,
        uid: 1003,
        version: 1,
        modified: 1,
    };
    store.data.categories = vec![alpha, beta, doomed];

    let mut s = Series::new("s".into(), "S".into(), serde_json::json!({ "url": "/a" }));
    s.in_library = true;
    s.categories = vec![0, 2];
    s.sync = Some(crate::sync::Meta {
        sent: crate::sync::Snapshot {
            in_library: true,
            categories: vec![0, 2],
            ..Default::default()
        },
    });
    store.data.series = vec![s];

    // Server renamed Alpha -> Reading (uid 1001, moved to order 1), swapped Beta -> order 0, deleted Doomed.
    let srv_beta = Category {
        name: "Beta".into(),
        order: 0,
        flags: 0,
        uid: 1002,
        version: 2,
        modified: 1,
    };
    let srv_reading = Category {
        name: "Reading".into(),
        order: 1,
        flags: 0,
        uid: 1001,
        version: 2,
        modified: 1,
    };
    store.take_categories(vec![srv_beta, srv_reading], true);

    assert!(
        !store.categories_changed(),
        "adopting server reorders/renames must not flag local dirty"
    );
    let ordered: Vec<(String, i64, i64)> = store
        .categories()
        .into_iter()
        .map(|c| (c.name, c.order, c.uid))
        .collect();
    assert_eq!(
        ordered,
        vec![("Beta".into(), 0, 1002), ("Reading".into(), 1, 1001)]
    );
    assert_eq!(store.data.series[0].categories, [1]);
    assert!(
        !crate::sync::unsent(&store.data.series[0]),
        "sync snapshot remapped alongside series"
    );
}

#[cfg(test)]
#[test]
fn take_categories_deduplicates_duplicate_orders_idempotently() {
    let mut store = Store::load(std::env::temp_dir().join("nano-no-such-dedup-take.json"));
    let server = vec![
        Category {
            name: "Keeping Up".into(),
            order: 0,
            flags: 0,
            uid: 100,
            version: 12,
            modified: 1,
        },
        Category {
            name: "To-Read Ongoing".into(),
            order: 2,
            flags: 0,
            uid: 0,
            version: 0,
            modified: 1,
        },
        Category {
            name: "FM".into(),
            order: 2,
            flags: 0,
            uid: 200,
            version: 12,
            modified: 1,
        },
        Category {
            name: "Comics".into(),
            order: 3,
            flags: 0,
            uid: 300,
            version: 12,
            modified: 1,
        },
    ];
    store.take_categories(server.clone(), true);
    let ordered: Vec<(String, i64)> = store
        .categories()
        .into_iter()
        .map(|c| (c.name, c.order))
        .collect();
    assert_eq!(
        ordered,
        vec![
            ("Keeping Up".into(), 0),
            ("FM".into(), 2),
            ("Comics".into(), 3),
            ("To-Read Ongoing".into(), 4),
        ]
    );
    assert!(!store.categories_changed());

    let mut s = Series::new("s".into(), "S".into(), serde_json::json!({ "url": "/fm" }));
    s.categories = vec![2];
    store.data.series = vec![s];

    // Repeating the same server payload must keep FM at 2, To-Read Ongoing at 4, and not touch series[0].categories.
    store.take_categories(server, true);
    let ordered2: Vec<(String, i64)> = store
        .categories()
        .into_iter()
        .map(|c| (c.name, c.order))
        .collect();
    assert_eq!(ordered2, ordered);
    assert_eq!(store.data.series[0].categories, [2]);
    assert!(!store.categories_changed());
}

#[cfg(test)]
#[test]
fn store_load_repairs_duplicate_category_orders_without_moving_winning_series() {
    let dir = std::env::temp_dir().join(format!("nano-dedup-load-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("library.json");

    let mut data = Data::default();
    data.categories = vec![
        Category {
            name: "Keeping Up".into(),
            order: 0,
            flags: 0,
            uid: 100,
            version: 12,
            modified: 1,
        },
        Category {
            name: "To-Read Ongoing".into(),
            order: 2,
            flags: 0,
            uid: 0,
            version: 0,
            modified: 1,
        },
        Category {
            name: "FM".into(),
            order: 2,
            flags: 0,
            uid: 200,
            version: 12,
            modified: 1,
        },
        Category {
            name: "Comics".into(),
            order: 3,
            flags: 0,
            uid: 300,
            version: 12,
            modified: 1,
        },
    ];
    let mut s = Series::new("s".into(), "S".into(), serde_json::json!({ "url": "/fm" }));
    s.in_library = true;
    s.categories = vec![2];
    data.series.push(s);
    db::Db::new(path.with_extension("db")).save(data).unwrap();

    let store = Store::load(path.clone());
    let ordered: Vec<(String, i64)> = store
        .categories()
        .into_iter()
        .map(|c| (c.name, c.order))
        .collect();
    assert_eq!(
        ordered,
        vec![
            ("Keeping Up".into(), 0),
            ("FM".into(), 2),
            ("Comics".into(), 3),
            ("To-Read Ongoing".into(), 4),
        ]
    );
    assert_eq!(store.data.series[0].categories, [2]);

    // Repaired orders are persisted in SQLite on load.
    let reloaded = db::Db::new(path.with_extension("db"))
        .load()
        .unwrap()
        .unwrap();
    let mut reloaded_cats = reloaded.categories;
    reloaded_cats.sort_by_key(|c| c.order);
    let reloaded_pairs: Vec<(String, i64)> = reloaded_cats
        .into_iter()
        .map(|c| (c.name, c.order))
        .collect();
    assert_eq!(reloaded_pairs, ordered);
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(test)]
#[test]
fn drop_category_zero_uid_preserves_case_and_partial_ack_keeps_concurrent_deletes() {
    let mut store = Store::load(std::env::temp_dir().join("nano-no-such-zero-uid-del.json"));
    store.data.categories = vec![
        Category {
            name: "To-Read Ongoing".into(),
            order: 0,
            flags: 0,
            uid: 0,
            version: 0,
            modified: 1,
        },
        Category {
            name: "Reading".into(),
            order: 1,
            flags: 0,
            uid: 101,
            version: 1,
            modified: 1,
        },
    ];
    store.drop_category(0);
    assert_eq!(
        store.pending_deleted_category_names(),
        vec!["To-Read Ongoing".to_string()]
    );
    assert!(store.sync_dirty(crate::sync::SyncOptions::default()));

    let gen1 = store.categories_gen();
    let acked_names = store.pending_deleted_category_names();
    // Simulate a second uid=0 category deleted concurrently before ack returns.
    store.data.categories.push(Category {
        name: "On Hold".into(),
        order: 2,
        flags: 0,
        uid: 0,
        version: 0,
        modified: 1,
    });
    store.drop_category(2);
    store.ack_categories_synced(gen1, &[], &acked_names);

    assert_eq!(
        store.pending_deleted_category_names(),
        vec!["On Hold".to_string()]
    );
    assert!(store.categories_changed());
}

#[cfg(test)]
#[test]
fn drop_categories_by_name_removes_case_insensitively_and_cleans_series_and_prefs() {
    let mut store = Store::load(std::env::temp_dir().join("nano-no-such-drop-by-name.json"));
    store.data.categories = vec![
        Category {
            name: "To-Read Ongoing".into(),
            order: 2,
            flags: 0,
            uid: 0,
            version: 0,
            modified: 1,
        },
        Category {
            name: "FM".into(),
            order: 3,
            flags: 0,
            uid: 200,
            version: 1,
            modified: 1,
        },
    ];
    store.data.deleted_categories = vec!["To-Read Ongoing".into(), "Keep Pending".into()];
    let mut s = Series::new("s".into(), "S".into(), serde_json::json!({ "url": "/a" }));
    s.categories = vec![2, 3];
    store.data.series = vec![s];
    store.data.prefs.nsfw_categories = vec![2, 3];
    store.data.prefs.library_update_include = vec![2];

    store.drop_categories_by_name(&["to-read ongoing".into()]);

    assert_eq!(
        store
            .categories()
            .into_iter()
            .map(|c| c.name)
            .collect::<Vec<_>>(),
        vec!["FM".to_string()]
    );
    assert_eq!(store.data.series[0].categories, vec![3]);
    assert_eq!(store.data.prefs.nsfw_categories, vec![3]);
    assert!(store.data.prefs.library_update_include.is_empty());
    assert_eq!(
        store.pending_deleted_category_names(),
        vec!["Keep Pending".to_string()]
    );
}

#[cfg(test)]
#[test]
fn reader_bar_size_helpers_snap_clamp_and_format() {
    assert_eq!(snap_reader_bar_width(60), READER_BAR_WIDTH_MIN);
    assert_eq!(snap_reader_bar_width(65), 65);
    assert_eq!(snap_reader_bar_width(69), 70);
    assert_eq!(snap_reader_bar_width(481), 480);
    assert_eq!(snap_reader_bar_width(2000), READER_BAR_WIDTH_MAX);

    assert_eq!(snap_reader_bar_height(32), READER_BAR_HEIGHT_MIN);
    assert_eq!(snap_reader_bar_height(36), 36);
    assert_eq!(snap_reader_bar_height(55), 56);
    assert_eq!(snap_reader_bar_height(1500), READER_BAR_HEIGHT_MAX);

    assert_eq!(format_reader_bar_size(0, 0), "Auto");
    assert_eq!(format_reader_bar_size(480, 0), "480 px × Auto");
    assert_eq!(format_reader_bar_size(0, 56), "Auto × 56 px");
    assert_eq!(format_reader_bar_size(480, 56), "480 × 56 px");

    let mut p = Prefs::default();
    assert_eq!(p.reader_bar_width_px(), None);
    assert_eq!(p.reader_bar_height_px(), None);
    p.reader_bar_width = 40;
    p.reader_bar_height = 20;
    assert_eq!(p.reader_bar_width_px(), Some(READER_BAR_WIDTH_MIN as f32));
    assert_eq!(p.reader_bar_height_px(), Some(READER_BAR_HEIGHT_MIN as f32));
    p.reader_bar_width = 520;
    p.reader_bar_height = 64;
    assert_eq!(p.reader_bar_width_px(), Some(520.0));
    assert_eq!(p.reader_bar_height_px(), Some(64.0));
}

#[cfg(test)]
#[test]
fn reader_bar_position_preserves_size_per_orientation_and_filters_out_of_range() {
    let mut p = Prefs::default();
    p.set_reader_bar_position(ReaderBarPosition::Left);
    p.set_reader_bar_width(80);
    p.set_reader_bar_height(400);
    assert_eq!(p.reader_bar_size(), (80, 400));
    assert_eq!(p.reader_bar_size_for_position(), (Some(80.0), Some(400.0)));

    // Moving from Left to Right preserves vertical custom dimensions.
    p.set_reader_bar_position(ReaderBarPosition::Right);
    assert_eq!(p.reader_bar_size(), (80, 400));

    // Moving to Bottom yields horizontal Auto without erasing vertical (80, 400).
    p.set_reader_bar_position(ReaderBarPosition::Bottom);
    assert_eq!(p.reader_bar_size(), (0, 0));
    assert_eq!(p.reader_bar_size_for_position(), (None, None));
    assert_eq!(
        (p.reader_bar_vertical_width, p.reader_bar_vertical_height),
        (80, 400)
    );

    // Setting Bottom (600, 56) persists across Bottom -> Top.
    p.set_reader_bar_width(600);
    p.set_reader_bar_height(56);
    assert_eq!(p.reader_bar_size(), (600, 56));
    p.set_reader_bar_position(ReaderBarPosition::Top);
    assert_eq!(p.reader_bar_size(), (600, 56));
    assert_eq!(p.reader_bar_size_for_position(), (Some(600.0), Some(56.0)));

    // Switching back Top -> Right restores (80, 400), and Right -> Bottom restores (600, 56).
    p.set_reader_bar_position(ReaderBarPosition::Right);
    assert_eq!(p.reader_bar_size(), (80, 400));
    assert_eq!(p.reader_bar_size_for_position(), (Some(80.0), Some(400.0)));
    p.set_reader_bar_position(ReaderBarPosition::Bottom);
    assert_eq!(p.reader_bar_size(), (600, 56));
    assert_eq!(p.reader_bar_size_for_position(), (Some(600.0), Some(56.0)));

    // reset_reader_bar_size resets only the active orientation.
    p.reset_reader_bar_size();
    assert_eq!(p.reader_bar_size(), (0, 0));
    assert_eq!(
        (p.reader_bar_vertical_width, p.reader_bar_vertical_height),
        (80, 400)
    );

    // Out-of-range values on disk are ignored by reader_bar_size_for_position.
    p.reader_bar_width = 70;
    p.reader_bar_height = 400;
    assert_eq!(p.reader_bar_size_for_position(), (None, None));
}

#[cfg(test)]
#[test]
fn custom_series_info_overlay_refresh_and_reset() {
    let mut s = Series::new(
        "src".into(),
        "Source".into(),
        serde_json::json!({
            "url": "/m/1",
            "title": "Original Title",
            "author": "Orig Author",
            "artist": "Orig Artist",
            "description": "Original Desc",
            "genre": "Action, Comedy",
            "status": 1
        }),
    );

    s.set_custom_info(CustomSeriesInfo {
        title: Some("Custom Title".into()),
        author: Some("Custom Author".into()),
        artist: Some("Orig Artist".into()),
        description: Some("".into()),
        genre: Some(vec![
            "Action".into(),
            "Slice of Life".into(),
            "action".into(),
        ]),
        status: Some(2),
        links: vec![
            CustomLink {
                label: "".into(),
                url: "mangadex.org/title/123".into(),
            },
            CustomLink {
                label: "Bad".into(),
                url: "javascript:alert(1)".into(),
            },
            CustomLink {
                label: "Wiki".into(),
                url: "https://example.org/wiki".into(),
            },
        ],
        ..Default::default()
    });

    assert_eq!(s.title(), "Custom Title");
    assert_eq!(s.download_title(), "Original Title");
    assert_eq!(s.manga["author"].as_str(), Some("Custom Author"));
    assert_eq!(s.manga["artist"].as_str(), Some("Orig Artist"));
    assert_eq!(s.manga["description"].as_str(), Some(""));
    assert_eq!(s.manga["genre"].as_str(), Some("Action, Slice of Life"));
    assert_eq!(s.manga["status"].as_i64(), Some(2));

    let ci = s.custom_info.as_ref().unwrap();
    assert_eq!(ci.artist, None);
    assert_eq!(ci.description, Some(String::new()));
    assert_eq!(ci.links.len(), 2);
    assert_eq!(ci.links[0].label, "mangadex.org");
    assert_eq!(ci.links[0].url, "https://mangadex.org/title/123");
    assert_eq!(ci.links[1].label, "Wiki");
    assert_eq!(ci.links[1].url, "https://example.org/wiki");

    // Full source refresh keeps custom overrides while updating source backups and un-overridden fields.
    s.apply_source_manga(serde_json::json!({
        "url": "/m/1",
        "title": "Updated Source Title",
        "author": "Orig Author",
        "artist": "New Source Artist",
        "description": "Updated Source Desc",
        "genre": "Action, Comedy, Drama",
        "status": 1,
        "thumbnailUrl": "https://img/cover.jpg"
    }));
    assert_eq!(s.title(), "Custom Title");
    assert_eq!(s.download_title(), "Updated Source Title");
    assert_eq!(s.manga["artist"].as_str(), Some("New Source Artist"));
    assert_eq!(
        s.manga["thumbnailUrl"].as_str(),
        Some("https://img/cover.jpg")
    );
    assert_eq!(s.manga["description"].as_str(), Some(""));

    // Reset restores the latest source values.
    s.reset_custom_info();
    assert!(s.custom_info.is_none());
    assert_eq!(s.title(), "Updated Source Title");
    assert_eq!(s.manga["author"].as_str(), Some("Orig Author"));
    assert_eq!(s.manga["artist"].as_str(), Some("New Source Artist"));
    assert_eq!(s.manga["description"].as_str(), Some("Updated Source Desc"));
    assert_eq!(s.manga["genre"].as_str(), Some("Action, Comedy, Drama"));
    assert_eq!(s.manga["status"].as_i64(), Some(1));
}

#[cfg(test)]
#[test]
fn custom_url_validation_and_default_labels() {
    assert_eq!(
        normalize_custom_url("  https://www.anilist.co/manga/1 "),
        Some("https://www.anilist.co/manga/1".into())
    );
    assert_eq!(
        normalize_custom_url("myanimelist.net/manga/1"),
        Some("https://myanimelist.net/manga/1".into())
    );
    assert_eq!(
        normalize_custom_url("http://localhost:8080/series"),
        Some("http://localhost:8080/series".into())
    );
    assert_eq!(normalize_custom_url(""), None);
    assert_eq!(normalize_custom_url("not a url"), None);
    assert_eq!(normalize_custom_url("javascript:alert(1)"), None);
    assert_eq!(normalize_custom_url("file:///etc/passwd"), None);
    assert_eq!(normalize_custom_url("ftp://example.org/file"), None);

    assert_eq!(
        default_link_label("https://www.anilist.co/manga/1"),
        "anilist.co"
    );
    assert_eq!(
        default_link_label("http://localhost:8080/series"),
        "localhost"
    );
}

#[cfg(test)]
#[test]
fn per_source_ratings_override_repo_flags_and_drive_hiding() {
    let mut store = Store::load(
        std::env::temp_dir().join(format!("nano-src-rating-{}.json", std::process::id())),
    );
    store.data.prefs.nsfw_sources = vec!["k1".into()];
    store.data.prefs.mixed_sources = vec!["k2".into()];
    assert_eq!(
        store.data.prefs.effective_source_rating("k1"),
        SourceRating::Nsfw
    );
    assert_eq!(
        store.data.prefs.effective_source_rating("k2"),
        SourceRating::Mixed
    );
    assert_eq!(
        store.data.prefs.effective_source_rating("k3"),
        SourceRating::Normal
    );

    // Explicitly marking a split Komga source as Mixed or 18+ (or overriding back to Normal).
    store
        .data
        .prefs
        .set_source_rating("k1", SourceRating::Normal);
    store.data.prefs.set_source_rating("k2", SourceRating::Nsfw);
    store
        .data
        .prefs
        .set_source_rating("k3", SourceRating::Mixed);
    assert_eq!(
        store.data.prefs.effective_source_rating("k1"),
        SourceRating::Normal
    );
    assert_eq!(
        store.data.prefs.effective_source_rating("k2"),
        SourceRating::Nsfw
    );
    assert_eq!(
        store.data.prefs.effective_source_rating("k3"),
        SourceRating::Mixed
    );

    store.data.prefs.nsfw.library = true;
    store.data.prefs.nsfw.mixed = true;
    assert!(!store.hides(Area::Library, "k1"));
    assert!(store.hides(Area::Library, "k2"));
    assert!(store.hides(Area::Library, "k3"));

    store.data.prefs.nsfw.mixed = false;
    assert!(store.hides(Area::Library, "k2"));
    assert!(!store.hides(Area::Library, "k3"));
}
