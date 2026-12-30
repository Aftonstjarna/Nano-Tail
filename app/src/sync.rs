//! SyncYomi sync. Nano only changes its own fields, so everything else on the server survives.

use crate::store::{Progress, Series, Store, Track, has_memo, now_ms};
use gpui::{App, Entity};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(default)]
pub struct SyncOptions {
    pub library_entries: bool,
    pub categories: bool,
    pub chapters: bool,
    pub tracking: bool,
    pub history: bool,
}

impl Default for SyncOptions {
    fn default() -> Self {
        Self {
            library_entries: true,
            categories: true,
            chapters: true,
            tracking: true,
            history: true,
        }
    }
}

impl SyncOptions {
    pub fn sync_chapters(self) -> bool {
        self.library_entries && self.chapters
    }

    pub fn sync_tracking(self) -> bool {
        self.library_entries && self.tracking
    }

    pub fn sync_history(self) -> bool {
        self.library_entries && self.history
    }

    pub fn can_sync(self) -> bool {
        self.library_entries || self.categories
    }
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Config {
    pub host: String,
    pub key: String,
    pub device_id: String,
    pub cursor: i64,
    pub v1_etag: String,
    pub options: SyncOptions,
}

/// Nano's view of a series as last synced.
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Meta {
    pub(crate) sent: Snapshot,
}

#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
pub(crate) struct Snapshot {
    pub(crate) in_library: bool,
    pub(crate) progress: Option<(String, usize, i64)>,
    #[serde(default)]
    pub(crate) marks: std::collections::BTreeMap<String, bool>,
    #[serde(default)]
    pub(crate) bookmarks: std::collections::BTreeSet<String>,
    #[serde(default)]
    pub(crate) categories: Vec<i64>,
    #[serde(default)]
    pub(crate) tracks: Vec<Track>,
}

impl Snapshot {
    fn of(s: &Series) -> Self {
        Snapshot {
            in_library: s.in_library,
            progress: s
                .progress
                .as_ref()
                .map(|p| (p.chapter_url.clone(), p.page, p.at)),
            marks: s.marks.clone(),
            bookmarks: s.bookmarks.clone(),
            categories: s.categories.clone(),
            tracks: s.tracks.clone(),
        }
    }

    fn merge_enabled(&self, prev: Option<&Snapshot>, opts: SyncOptions) -> Self {
        let base = prev.cloned().unwrap_or_default();
        let progress = match (opts.sync_chapters(), opts.sync_history()) {
            (true, true) => self.progress.clone(),
            (true, false) => self.progress.as_ref().map(|(u, pg, _)| {
                let prev_at = base.progress.as_ref().map_or(0, |old| old.2);
                (u.clone(), *pg, prev_at)
            }),
            (false, true) => self.progress.as_ref().map(|(u, _, at)| {
                let prev_page = base
                    .progress
                    .as_ref()
                    .filter(|old| old.0 == *u)
                    .map_or(0, |old| old.1);
                (u.clone(), prev_page, *at)
            }),
            (false, false) => base.progress,
        };
        Snapshot {
            in_library: if opts.library_entries {
                self.in_library
            } else {
                base.in_library
            },
            progress,
            marks: if opts.sync_chapters() {
                self.marks.clone()
            } else {
                base.marks
            },
            bookmarks: if opts.sync_chapters() {
                self.bookmarks.clone()
            } else {
                base.bookmarks
            },
            categories: if opts.categories {
                self.categories.clone()
            } else {
                base.categories
            },
            tracks: if opts.sync_tracking() {
                self.tracks.clone()
            } else {
                base.tracks
            },
        }
    }
}

fn progress_page_key(p: &Option<(String, usize, i64)>) -> Option<(&str, usize)> {
    p.as_ref().map(|(u, pg, _)| (u.as_str(), *pg))
}

fn progress_hist_key(p: &Option<(String, usize, i64)>) -> Option<(&str, i64)> {
    p.as_ref().map(|(u, _, at)| (u.as_str(), *at))
}

/// Changed here since the last sync.
pub fn unsent(s: &Series) -> bool {
    s.sync.as_ref().is_some_and(|m| m.sent != Snapshot::of(s))
}

/// Changed here since the old whole-library file last had it.
pub fn unsent_v1(s: &Series) -> bool {
    s.sync1.as_ref().is_some_and(|m| m.sent != Snapshot::of(s))
}

fn dirty(s: &Series, opts: SyncOptions) -> bool {
    dirty_in(s, &s.sync, opts)
}

fn dirty1(s: &Series, opts: SyncOptions) -> bool {
    dirty_in(s, &s.sync1, opts)
}

fn dirty_in(s: &Series, meta: &Option<Meta>, opts: SyncOptions) -> bool {
    if s.url().is_empty() || !opts.library_entries {
        return false;
    }
    match meta {
        Some(m) => {
            let old = &m.sent;
            let now = Snapshot::of(s);
            old.in_library != now.in_library
                || (opts.categories && old.categories != now.categories)
                || (opts.sync_tracking() && old.tracks != now.tracks)
                || (opts.sync_chapters()
                    && (old.marks != now.marks
                        || old.bookmarks != now.bookmarks
                        || progress_page_key(&old.progress) != progress_page_key(&now.progress)))
                || (opts.sync_history()
                    && progress_hist_key(&old.progress) != progress_hist_key(&now.progress))
        }
        None => {
            s.in_library
                || (opts.sync_history() && s.progress.is_some())
                || (opts.sync_chapters()
                    && (s.progress.is_some() || !s.marks.is_empty() || !s.bookmarks.is_empty()))
                || (opts.sync_tracking() && !s.tracks.is_empty())
        }
    }
}

// Protobuf wire format, keeping unknown fields.

#[derive(Clone, Debug, PartialEq)]
enum Val {
    Varint(u64),
    Fixed64(u64),
    Bytes(Vec<u8>),
    Fixed32(u32),
}

#[derive(Clone, Default, Debug, PartialEq)]
struct Msg(Vec<(u32, Val)>);

fn varint(b: &[u8], i: &mut usize) -> Option<u64> {
    let mut v = 0u64;
    for shift in (0..64).step_by(7) {
        let byte = *b.get(*i)?;
        *i += 1;
        v |= ((byte & 0x7f) as u64) << shift;
        if byte < 0x80 {
            return Some(v);
        }
    }
    None
}

fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push(v as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

impl Msg {
    fn parse(b: &[u8]) -> Option<Msg> {
        let (mut i, mut fields) = (0, vec![]);
        while i < b.len() {
            let tag = varint(b, &mut i)?;
            let val = match tag & 7 {
                0 => Val::Varint(varint(b, &mut i)?),
                1 => {
                    let v = u64::from_le_bytes(b.get(i..i + 8)?.try_into().ok()?);
                    i += 8;
                    Val::Fixed64(v)
                }
                2 => {
                    let n = varint(b, &mut i)? as usize;
                    let v = b.get(i..i.checked_add(n)?)?.to_vec();
                    i += n;
                    Val::Bytes(v)
                }
                5 => {
                    let v = u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?);
                    i += 4;
                    Val::Fixed32(v)
                }
                _ => return None,
            };
            fields.push(((tag >> 3) as u32, val));
        }
        Some(Msg(fields))
    }

    fn encoded_len(&self) -> usize {
        let varint_len = |x: u64| 1usize + (63 - x.max(1).leading_zeros() as usize) / 7;
        let mut total = 0usize;
        for (n, v) in &self.0 {
            let wire = match v {
                Val::Varint(_) => 0,
                Val::Fixed64(_) => 1,
                Val::Bytes(_) => 2,
                Val::Fixed32(_) => 5,
            };
            total += varint_len(((*n as u64) << 3) | wire);
            total += match v {
                Val::Varint(x) => varint_len(*x),
                Val::Fixed64(_) => 8,
                Val::Bytes(x) => varint_len(x.len() as u64) + x.len(),
                Val::Fixed32(_) => 4,
            };
        }
        total
    }

    fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.encoded_len());
        for (n, v) in &self.0 {
            let wire = match v {
                Val::Varint(_) => 0,
                Val::Fixed64(_) => 1,
                Val::Bytes(_) => 2,
                Val::Fixed32(_) => 5,
            };
            put_varint(&mut out, ((*n as u64) << 3) | wire);
            match v {
                Val::Varint(x) => put_varint(&mut out, *x),
                Val::Fixed64(x) => out.extend(x.to_le_bytes()),
                Val::Bytes(x) => {
                    put_varint(&mut out, x.len() as u64);
                    out.extend(x);
                }
                Val::Fixed32(x) => out.extend(x.to_le_bytes()),
            }
        }
        out
    }

    fn get(&self, n: u32) -> Option<&Val> {
        self.0.iter().rev().find(|(k, _)| *k == n).map(|(_, v)| v)
    }

    fn int(&self, n: u32) -> i64 {
        match self.get(n) {
            Some(Val::Varint(v)) => *v as i64,
            _ => 0,
        }
    }

    fn bool(&self, n: u32) -> Option<bool> {
        match self.get(n) {
            Some(Val::Varint(v)) => Some(*v != 0),
            _ => None,
        }
    }

    fn str(&self, n: u32) -> String {
        match self.get(n) {
            Some(Val::Bytes(b)) => String::from_utf8_lossy(b).into_owned(),
            _ => String::new(),
        }
    }

    fn f32(&self, n: u32) -> f32 {
        match self.get(n) {
            Some(Val::Fixed32(v)) => f32::from_bits(*v),
            _ => 0.,
        }
    }

    fn all(&self, n: u32) -> impl Iterator<Item = &[u8]> {
        self.0
            .iter()
            .filter(move |(k, _)| *k == n)
            .filter_map(|(_, v)| {
                if let Val::Bytes(b) = v {
                    Some(b.as_slice())
                } else {
                    None
                }
            })
    }

    /// A repeated number field, whether written one per entry (Kotlin) or packed (proto3, as the Go server does).
    fn ints(&self, n: u32) -> Vec<i64> {
        let mut out = vec![];
        for (k, v) in &self.0 {
            match v {
                Val::Varint(x) if *k == n => out.push(*x as i64),
                Val::Bytes(b) if *k == n => {
                    let mut i = 0;
                    while i < b.len() {
                        let Some(x) = varint(b, &mut i) else { break };
                        out.push(x as i64);
                    }
                }
                _ => {}
            }
        }
        out
    }

    fn without(&self, ns: &[u32]) -> Msg {
        Msg(self
            .0
            .iter()
            .filter(|(k, _)| !ns.contains(k))
            .cloned()
            .collect())
    }

    fn set(&mut self, n: u32, v: Val) {
        self.0.retain(|(k, _)| *k != n);
        self.0.push((n, v));
    }

    fn set_int(&mut self, n: u32, v: i64) {
        self.set(n, Val::Varint(v as u64));
    }

    fn set_str(&mut self, n: u32, s: &str) {
        self.set(n, Val::Bytes(s.as_bytes().to_vec()));
    }

    fn set_f32(&mut self, n: u32, v: f32) {
        self.set(n, Val::Fixed32(v.to_bits()));
    }

    fn push(&mut self, n: u32, m: &Msg) {
        self.0.push((n, Val::Bytes(m.encode())));
    }
}

// Field numbers from SyncYomi's backup.proto.
const B_MANGA: u32 = 1;
const B_CATEGORIES: u32 = 2;
const B_DELETIONS: u32 = 11000;
const DEL_KIND: u32 = 1;
const DEL_KEY: u32 = 2;
const CAT_NAME: u32 = 1;
const CAT_ORDER: u32 = 2;
const CAT_FLAGS: u32 = 100;
const CAT_VERSION: u32 = 601;
const CAT_UID: u32 = 602;
const CAT_MODIFIED: u32 = 603;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) struct ServerCaps {
    pub v2: bool,
    pub known_fields: bool,
}
const M_CATEGORIES: u32 = 17;
const B_SOURCES: u32 = 101;
const M_SOURCE: u32 = 1;
const M_URL: u32 = 2;
const M_TITLE: u32 = 3;
const M_ARTIST: u32 = 4;
const M_AUTHOR: u32 = 5;
const M_DESC: u32 = 6;
const M_GENRE: u32 = 7;
const M_STATUS: u32 = 8;
const M_THUMB: u32 = 9;
const M_ADDED: u32 = 13;
const M_CHAPTERS: u32 = 16;
const M_FAVORITE: u32 = 100;
const M_HISTORY: u32 = 104;
const M_MODIFIED: u32 = 106;
const M_VERSION: u32 = 109;
const M_MEMO: u32 = 112;
/// Nano's own field, so backups carry page bookmarks the way a phone's never do.
const M_PAGEMARKS: u32 = 9113;
const PM_CHAPTER: u32 = 1;
const PM_PAGE: u32 = 2;
const PM_NAME: u32 = 3;
const PM_AT: u32 = 4;
const PM_TOP: u32 = 5;
const C_URL: u32 = 1;
const C_NAME: u32 = 2;
const C_SCANLATOR: u32 = 3;
const C_READ: u32 = 4;
const C_BOOKMARK: u32 = 5;
const C_PAGE: u32 = 6;
const C_UPLOAD: u32 = 8;
const C_NUMBER: u32 = 9;
const C_ORDER: u32 = 10;
const C_MODIFIED: u32 = 11;
const C_VERSION: u32 = 12;
const C_MEMO: u32 = 13;
const M_TRACKING: u32 = 18;
const T_SYNC_ID: u32 = 1;
const T_LIBRARY_ID: u32 = 2;
const T_MEDIA_ID_INT: u32 = 3;
const T_URL: u32 = 4;
const T_TITLE: u32 = 5;
const T_LAST_READ: u32 = 6;
const T_TOTAL: u32 = 7;
const T_SCORE: u32 = 8;
const T_STATUS: u32 = 9;
const T_STARTED: u32 = 10;
const T_FINISHED: u32 = 11;
const T_PRIVATE: u32 = 12;
const T_MEDIA_ID: u32 = 100;
const H_URL: u32 = 1;
const H_READ_AT: u32 = 2;

/// The server's copy of a series, kept in `sync/` because it's too big for library.json.
#[derive(Clone, Default)]
struct Raw {
    manga: Msg,
    chapters: HashMap<String, Msg>,
}

impl Raw {
    /// A delta may only carry some of the chapters.
    fn update(&mut self, m: &Msg) {
        self.update_with(m, true);
    }

    fn update_with(&mut self, m: &Msg, chapters: bool) {
        self.manga = m.without(&[M_CHAPTERS, M_HISTORY]);
        if chapters {
            for c in m.all(M_CHAPTERS).filter_map(Msg::parse) {
                self.chapters.insert(c.str(C_URL), c);
            }
        }
    }

    fn path(dir: &Path, source: &str, url: &str) -> PathBuf {
        let h = crate::fnv(&format!("{source}|{url}"));
        dir.join(format!("{h:016x}.pb"))
    }

    fn load(dir: &Path, source: &str, url: &str) -> Option<Raw> {
        let mut raw = Raw::default();
        raw.update(&Msg::parse(
            &std::fs::read(Raw::path(dir, source, url)).ok()?,
        )?);
        Some(raw)
    }

    fn save(&self, dir: &Path, source: &str, url: &str) {
        let mut m = self.manga.clone();
        for c in self.chapters.values() {
            m.push(M_CHAPTERS, c);
        }
        let path = Raw::path(dir, source, url);
        let tmp = path.with_extension("tmp");
        let result = std::fs::create_dir_all(dir)
            .and_then(|_| std::fs::write(&tmp, m.encode()))
            .and_then(|_| std::fs::rename(&tmp, &path));
        if let Err(e) = result {
            eprintln!("sync: save {}: {e}", path.display());
        }
    }
}

/// The extension's own data, such as a site id.
fn memo_of(m: &Msg, field: u32) -> Option<Value> {
    serde_json::from_str(&m.str(field)).ok().filter(has_memo)
}

fn put_memo(m: &mut Msg, field: u32, memo: &Value) {
    if has_memo(memo) {
        m.set_str(field, &memo.to_string());
    }
}

fn new_manga(s: &Series) -> Msg {
    let mut m = Msg::default();
    let text = |k: &str| s.manga[k].as_str().unwrap_or("").to_string();
    m.set_int(M_SOURCE, s.source.parse::<u64>().unwrap_or(0) as i64);
    m.set_str(M_URL, s.url());
    m.set_str(M_TITLE, s.title());
    for (n, k) in [
        (M_ARTIST, "artist"),
        (M_AUTHOR, "author"),
        (M_DESC, "description"),
        (M_THUMB, "thumbnailUrl"),
    ] {
        if !text(k).is_empty() {
            m.set_str(n, &text(k));
        }
    }
    for g in text("genre")
        .split(',')
        .map(str::trim)
        .filter(|g| !g.is_empty())
    {
        m.0.push((M_GENRE, Val::Bytes(g.as_bytes().to_vec())));
    }
    m.set_int(M_STATUS, s.manga["status"].as_i64().unwrap_or(0));
    put_memo(&mut m, M_MEMO, &s.manga["memo"]);
    m
}

fn new_chapter(c: &Value, order: usize) -> Msg {
    let mut m = Msg::default();
    m.set_str(C_URL, c["url"].as_str().unwrap_or(""));
    m.set_str(C_NAME, c["name"].as_str().unwrap_or(""));
    if let Some(g) = c["scanlator"].as_str().filter(|g| !g.is_empty()) {
        m.set_str(C_SCANLATOR, g);
    }
    m.set_int(C_UPLOAD, c["dateUpload"].as_i64().unwrap_or(0));
    m.set(
        C_NUMBER,
        Val::Fixed32((c["chapterNumber"].as_f64().unwrap_or(-1.) as f32).to_bits()),
    );
    m.set_int(C_ORDER, order as i64);
    put_memo(&mut m, C_MEMO, &c["memo"]);
    m
}

/// The series to send, and the server's copy as it will be after.
#[cfg(test)]
fn outgoing(s: &Series, raw: Option<Raw>, now: i64) -> (Msg, Raw) {
    outgoing_with(s, raw, now, SyncOptions::default())
}

fn outgoing_with(s: &Series, raw: Option<Raw>, now: i64, opts: SyncOptions) -> (Msg, Raw) {
    outgoing_since_with(s, s.sync.as_ref().map(|m| &m.sent), raw, now, opts)
}

/// `old` is what the server file last had.
#[cfg(test)]
fn outgoing_since(s: &Series, old: Option<&Snapshot>, raw: Option<Raw>, now: i64) -> (Msg, Raw) {
    outgoing_since_with(s, old, raw, now, SyncOptions::default())
}

fn outgoing_since_with(
    s: &Series,
    old: Option<&Snapshot>,
    raw: Option<Raw>,
    now: i64,
    opts: SyncOptions,
) -> (Msg, Raw) {
    let secs = now / 1000;
    let mut raw = raw.unwrap_or_else(|| Raw {
        manga: new_manga(s),
        chapters: HashMap::new(),
    });
    if memo_of(&raw.manga, M_MEMO).is_none() {
        put_memo(&mut raw.manga, M_MEMO, &s.manga["memo"]);
    }
    if old.is_none_or(|o| o.in_library != s.in_library) {
        let m = &mut raw.manga;
        m.set_int(M_FAVORITE, s.in_library as i64);
        if s.in_library && s.added_at > 0 {
            m.set_int(M_ADDED, s.added_at);
        }
        m.set_int(M_VERSION, m.int(M_VERSION) + 1);
        m.set_int(M_MODIFIED, secs);
    }
    if opts.categories && old.is_none_or(|o| o.categories != s.categories) {
        let m = &mut raw.manga;
        *m = m.without(&[M_CATEGORIES]);
        for o in &s.categories {
            m.0.push((M_CATEGORIES, Val::Varint(*o as u64)));
        }
        m.set_int(M_VERSION, m.int(M_VERSION) + 1);
        m.set_int(M_MODIFIED, secs);
    }
    if opts.sync_tracking() && old.map_or(!s.tracks.is_empty(), |o| o.tracks != s.tracks) {
        let m = &mut raw.manga;
        put_tracks(m, &s.tracks);
        m.set_int(M_VERSION, m.int(M_VERSION) + 1);
        m.set_int(M_MODIFIED, secs);
    }
    let mut out = raw.manga.clone();
    let p = s.progress.as_ref();
    if opts.sync_chapters() {
        // Same fields as Mihon's backup: read (4), bookmark (5) and last page read (6), each with a version bump.
        let visible = s.visible();
        let read = s.read_flags(&visible);
        let reading = p.and_then(|p| {
            visible
                .iter()
                .position(|c| c["url"] == p.chapter_url.as_str())
        });
        let cur_page = s
            .progress
            .as_ref()
            .map(|p| (p.chapter_url.as_str(), p.page));
        let chapter_progress_moved =
            old.is_none_or(|o| o.progress.as_ref().map(|p| (p.0.as_str(), p.1)) != cur_page);
        let mut chapter_order: HashMap<&str, usize> = HashMap::with_capacity(s.chapters.len());
        for (idx, ch) in s.chapters.iter().enumerate() {
            if let Some(u) = ch["url"].as_str() {
                chapter_order.entry(u).or_insert(idx);
            }
        }
        for (i, c) in visible.iter().enumerate() {
            let url = c["url"].as_str().unwrap_or("");
            let current = chapter_progress_moved && Some(i) == reading;
            let have = raw.chapters.get(url);
            let (was_read, page, was_marked) = have.map_or((false, 0, false), |m| {
                (
                    m.bool(C_READ).unwrap_or(false),
                    m.int(C_PAGE),
                    m.bool(C_BOOKMARK).unwrap_or(false),
                )
            });
            // Only an explicit unread here clears a read from the phone.
            let unread_here = s.marks.get(url) == Some(&false)
                || (!read[i] && old.is_some_and(|o| o.marks.get(url) == Some(&true)));
            let send_read = (read[i] && !was_read) || (unread_here && was_read);
            let bookmarked = s.bookmarks.contains(url);
            let page_now = p.map_or(0, |p| p.page as i64);
            // Always send the current chapter once, so history has a chapter to point at.
            let send_page = current && (page != page_now || have.is_none());
            if !send_read && bookmarked == was_marked && !send_page {
                continue;
            }
            let order = chapter_order.get(url).copied().unwrap_or(i);
            let mut ch = have.cloned().unwrap_or_else(|| new_chapter(c, order));
            if send_read {
                ch.set_int(C_READ, read[i] as i64);
            }
            if bookmarked != was_marked {
                ch.set_int(C_BOOKMARK, bookmarked as i64);
            }
            if send_page {
                ch.set_int(C_PAGE, page_now);
            }
            ch.set_int(C_VERSION, ch.int(C_VERSION) + 1);
            ch.set_int(C_MODIFIED, secs);
            out.push(M_CHAPTERS, &ch);
            raw.chapters.insert(url.to_string(), ch);
        }
    }
    let cur_hist = p.map(|p| (p.chapter_url.as_str(), p.at));
    let hist_moved =
        old.is_none_or(|o| o.progress.as_ref().map(|p| (p.0.as_str(), p.2)) != cur_hist);
    if opts.sync_history()
        && let Some(p) = p.filter(|_| hist_moved)
    {
        let mut h = Msg::default();
        h.set_str(H_URL, &p.chapter_url);
        h.set_int(H_READ_AT, p.at);
        out.push(M_HISTORY, &h);
    }
    (out, raw)
}

/// Replaces the tracks Nano handles. Trackers it doesn't (Shikimori and the rest) go back as they came.
fn put_tracks(m: &mut Msg, tracks: &[Track]) {
    let entries: Vec<Msg> = m.all(M_TRACKING).filter_map(Msg::parse).collect();
    let mut kept: Vec<Msg> = entries
        .iter()
        .filter(|e| !crate::track::TRACKERS.contains(&e.int(T_SYNC_ID)))
        .cloned()
        .collect();
    for t in tracks {
        let old = entries
            .iter()
            .find(|e| e.int(T_SYNC_ID) == t.tracker)
            .cloned()
            .unwrap_or_default();
        kept.push(track_msg(old, t));
    }
    *m = m.without(&[M_TRACKING]);
    for e in &kept {
        m.push(M_TRACKING, e);
    }
}

/// A track over the server's entry for it, so fields Nano doesn't know survive.
fn track_msg(old: Msg, t: &Track) -> Msg {
    let mut e = old.without(&[T_MEDIA_ID_INT]);
    e.set_int(T_SYNC_ID, t.tracker);
    e.set_int(T_LIBRARY_ID, t.library_id);
    e.set_str(T_URL, &t.url);
    e.set_str(T_TITLE, &t.title);
    e.set(T_LAST_READ, Val::Fixed32(t.last_read.to_bits()));
    e.set_int(T_TOTAL, t.total);
    e.set(T_SCORE, Val::Fixed32(t.score.to_bits()));
    e.set_int(T_STATUS, t.status);
    e.set_int(T_STARTED, t.started);
    e.set_int(T_FINISHED, t.finished);
    e.set_int(T_PRIVATE, t.private as i64);
    e.set_int(T_MEDIA_ID, t.media_id);
    e
}

fn track_of(e: &Msg) -> Track {
    // Old backups put the id in field 3.
    let media_id = if e.int(T_MEDIA_ID_INT) != 0 {
        e.int(T_MEDIA_ID_INT)
    } else {
        e.int(T_MEDIA_ID)
    };
    Track {
        tracker: e.int(T_SYNC_ID),
        library_id: e.int(T_LIBRARY_ID),
        media_id,
        url: e.str(T_URL),
        title: e.str(T_TITLE),
        last_read: e.f32(T_LAST_READ),
        total: e.int(T_TOTAL),
        score: e.f32(T_SCORE),
        status: e.int(T_STATUS),
        started: e.int(T_STARTED),
        finished: e.int(T_FINISHED),
        private: e.bool(T_PRIVATE).unwrap_or(false),
    }
}

/// Takes a server series into Nano. The newer reading position wins.
/// Sync leaves series that are only in history on the server; a restore brings them in with `history`.
fn incoming(
    series: &mut Vec<Series>,
    m: &Msg,
    raw: Option<Raw>,
    source_names: &HashMap<String, String>,
    history: bool,
) -> Option<(usize, Raw)> {
    incoming_from(
        series,
        m,
        raw,
        source_names,
        history,
        false,
        SyncOptions::default(),
    )
}

/// `v1` skips categories and trackers, which only the new protocol carries.
fn incoming_from(
    series: &mut Vec<Series>,
    m: &Msg,
    raw: Option<Raw>,
    source_names: &HashMap<String, String>,
    history: bool,
    v1: bool,
    opts: SyncOptions,
) -> Option<(usize, Raw)> {
    let source = (m.int(M_SOURCE) as u64).to_string();
    let url = m.str(M_URL);
    let favorite = m.bool(M_FAVORITE).unwrap_or(true); // absent is true in Mihon's encoding
    let ix = match series
        .iter()
        .position(|s| s.source == source && s.url() == url)
    {
        Some(ix) => ix,
        None if favorite
            || (history
                && (m.all(M_HISTORY).next().is_some() || m.all(M_PAGEMARKS).next().is_some())) =>
        {
            let genre: Vec<String> = m
                .all(M_GENRE)
                .map(|g| String::from_utf8_lossy(g).into_owned())
                .collect();
            let manga = json!({
                "url": url, "title": m.str(M_TITLE), "artist": m.str(M_ARTIST), "author": m.str(M_AUTHOR),
                "description": m.str(M_DESC), "genre": genre.join(", "), "status": m.int(M_STATUS),
                "thumbnailUrl": m.str(M_THUMB), "initialized": true,
            });
            let name = source_names
                .get(&source)
                .cloned()
                .unwrap_or_else(|| format!("Source {source}"));
            series.push(Series::new(source.clone(), name, manga));
            series.len() - 1
        }
        None => return None,
    };
    let mut raw = raw.unwrap_or_default();
    let s = &mut series[ix];
    // Custom covers are local files, never part of sync or backup messages, so keep the one here.
    if let Some(memo) = memo_of(m, M_MEMO) {
        s.manga["memo"] = memo;
    }
    let synced = if v1 {
        s.sync1.is_some()
    } else {
        s.sync.is_some()
    };
    let had = |field| -> HashSet<String> {
        raw.chapters
            .iter()
            .filter(|(_, c)| synced && c.bool(field) == Some(true))
            .map(|(url, _)| url.clone())
            .collect()
    };
    let (had_read, had_bookmark) = if opts.sync_chapters() {
        (had(C_READ), had(C_BOOKMARK))
    } else {
        (HashSet::new(), HashSet::new())
    };
    raw.update_with(m, opts.sync_chapters());
    if opts.sync_chapters() && s.chapters.is_empty() {
        let mut list: Vec<&Msg> = raw.chapters.values().collect();
        list.sort_by_key(|c| c.int(C_ORDER));
        s.chapters = Arc::new(
            list.iter()
                .map(|c| json!({ "url": c.str(C_URL), "name": c.str(C_NAME), "scanlator": c.str(C_SCANLATOR), "chapterNumber": c.f32(C_NUMBER), "dateUpload": c.int(C_UPLOAD), "memo": memo_of(c, C_MEMO).unwrap_or_else(|| json!({})) }))
                .collect(),
        );
    }
    s.in_library = favorite;
    if favorite && s.added_at == 0 {
        s.added_at = m.int(M_ADDED);
    }
    let server = if opts.sync_history() {
        let last = m
            .all(M_HISTORY)
            .filter_map(Msg::parse)
            .max_by_key(|h| h.int(H_READ_AT));
        last.map(|h| {
            let url = h.str(H_URL);
            let msg_ch = m
                .all(M_CHAPTERS)
                .filter_map(Msg::parse)
                .find(|c| c.str(C_URL) == url);
            let ch = msg_ch.as_ref().or_else(|| raw.chapters.get(&url));
            let page = ch.map_or(0, |c| c.int(C_PAGE).max(0) as usize);
            let name = ch.map(|c| c.str(C_NAME)).unwrap_or_default();
            let pages = s.chapter_progress.get(&url).map_or(0, |p| p.pages);
            Progress {
                chapter_url: url,
                chapter_name: name,
                page,
                pages,
                at: h.int(H_READ_AT),
            }
        })
    } else {
        None
    };
    if opts.sync_chapters() {
        // Mihon leaves false fields out, so a missing flag only clears one the server had set.
        let visible = s.visible();
        let derived = s.read_flags(&visible);
        let mut read_by_url: HashMap<&str, bool> = HashMap::with_capacity(visible.len());
        for (i, v) in visible.iter().enumerate() {
            if let Some(u) = v["url"].as_str() {
                read_by_url.entry(u).or_insert(derived[i]);
            }
        }
        for c in m.all(M_CHAPTERS).filter_map(Msg::parse) {
            let url = c.str(C_URL);
            let (read, bookmark) = (c.bool(C_READ), c.bool(C_BOOKMARK));
            if bookmark == Some(true) {
                s.bookmarks.insert(url.clone());
            } else if bookmark == Some(false) || had_bookmark.contains(&url) {
                s.bookmarks.remove(&url);
            }
            let read_here = read_by_url.get(url.as_str()).copied();
            match read {
                Some(true) if read_here != Some(true) => {
                    s.marks.insert(url.clone(), true);
                    s.chapter_progress.remove(&url);
                }
                None | Some(false) if read.is_some() || had_read.contains(&url) => {
                    let before_marks = s.marks.get(&url).copied();
                    if before_marks == Some(true)
                        || (read_here == Some(true) && before_marks.is_none())
                    {
                        s.marks.remove(&url);
                        let after = s.read_flags(&visible);
                        let still_read = visible
                            .iter()
                            .enumerate()
                            .any(|(vi, v)| v["url"].as_str() == Some(url.as_str()) && after[vi]);
                        if still_read {
                            s.marks.insert(url.clone(), false);
                        }
                        s.chapter_progress.remove(&url);
                    }
                }
                _ => {}
            }
        }
    }
    // Nano's own backup field, never one a server sends
    if history {
        for pm in m.all(M_PAGEMARKS).filter_map(Msg::parse) {
            let b = crate::store::PageBookmark {
                chapter_url: pm.str(PM_CHAPTER),
                chapter_name: pm.str(PM_NAME),
                page: pm.int(PM_PAGE).max(0) as usize,
                at: pm.int(PM_AT),
                top: pm.f32(PM_TOP),
            };
            // A series here keeps its own; the file's are only added
            if !b.chapter_url.is_empty() && !s.page_bookmarks.iter().any(|mine| mine.same_page(&b))
            {
                s.page_bookmarks.push(b);
            }
        }
    }
    if !v1 {
        if opts.categories {
            s.categories = m.ints(M_CATEGORIES);
        }
        if opts.sync_tracking() {
            s.tracks = m
                .all(M_TRACKING)
                .filter_map(Msg::parse)
                .map(|e| track_of(&e))
                .filter(|t| crate::track::TRACKERS.contains(&t.tracker) && t.media_id != 0)
                .collect();
        }
    }
    let meta = if v1 { &mut s.sync1 } else { &mut s.sync }.get_or_insert_with(Meta::default);
    meta.sent.in_library = favorite;
    if opts.categories {
        meta.sent.categories = s.categories.clone();
    }
    if opts.sync_tracking() {
        meta.sent.tracks = s.tracks.clone();
    }
    if opts.sync_chapters() {
        meta.sent.marks = s.marks.clone();
        meta.sent.bookmarks = s.bookmarks.clone();
    }
    if opts.sync_history()
        && let Some(p) = server
    {
        let recorded_page = if opts.sync_chapters() {
            p.page
        } else {
            meta.sent
                .progress
                .as_ref()
                .filter(|old| old.0 == p.chapter_url)
                .map_or(0, |old| old.1)
        };
        meta.sent.progress = Some((p.chapter_url.clone(), recorded_page, p.at));
        if p.at > s.history_cleared_at && s.progress.as_ref().is_none_or(|l| p.at >= l.at) {
            s.set_progress(p);
        }
    }
    Some((ix, raw))
}

/// Takes a series from a sync reply, keeping whatever was changed here since the last sync
fn merge_series(
    series: &mut Vec<Series>,
    m: &Msg,
    raw: Option<Raw>,
    source_names: &HashMap<String, String>,
    v1: bool,
    opts: SyncOptions,
) -> Option<(usize, Raw)> {
    let (source, url) = ((m.int(M_SOURCE) as u64).to_string(), m.str(M_URL));
    let before = series
        .iter()
        .find(|s| s.source == source && s.url() == url)
        .cloned();
    let (ix, raw) = incoming_from(series, m, raw, source_names, false, v1, opts)?;
    if let Some(before) = before {
        keep_local(&mut series[ix], &before, v1, opts);
    }
    Some((ix, raw))
}

/// Puts local changes back over the server's, and leaves them marked as unsent
fn keep_local(s: &mut Series, before: &Series, v1: bool, opts: SyncOptions) {
    let last = if v1 { &before.sync1 } else { &before.sync };
    let now = if v1 { &mut s.sync1 } else { &mut s.sync };
    let (Some(last), Some(now)) = (
        last.as_ref().map(|m| &m.sent),
        now.as_mut().map(|m| &mut m.sent),
    ) else {
        return;
    };
    if before.in_library != last.in_library {
        s.in_library = before.in_library;
        now.in_library = last.in_library;
    }
    if opts.categories && before.categories != last.categories {
        s.categories = before.categories.clone();
        now.categories = last.categories.clone();
    }
    if opts.sync_tracking() && before.tracks != last.tracks {
        s.tracks = before.tracks.clone();
        now.tracks = last.tracks.clone();
    }
    if opts.sync_chapters() {
        for url in before.marks.keys().chain(last.marks.keys()) {
            if before.marks.get(url) != last.marks.get(url) {
                put(&mut s.marks, url, before.marks.get(url).copied());
                put(&mut now.marks, url, last.marks.get(url).copied());
                match before.chapter_progress.get(url) {
                    Some(p) => s.chapter_progress.insert(url.clone(), *p),
                    None => s.chapter_progress.remove(url),
                };
            }
        }
        for url in before.bookmarks.symmetric_difference(&last.bookmarks) {
            if before.bookmarks.contains(url) {
                s.bookmarks.insert(url.clone());
                now.bookmarks.remove(url);
            } else {
                s.bookmarks.remove(url);
                now.bookmarks.insert(url.clone());
            }
        }
    }
}

fn put(marks: &mut std::collections::BTreeMap<String, bool>, url: &str, read: Option<bool>) {
    match read {
        Some(read) => marks.insert(url.to_string(), read),
        None => marks.remove(url),
    };
}

fn reply_from(backup: &Msg, cursor: i64, full_requested: bool) -> Reply {
    let sources = backup
        .all(B_SOURCES)
        .filter_map(Msg::parse)
        .map(|s| ((s.int(2) as u64).to_string(), s.str(1)))
        .collect();
    let mangas = backup.all(B_MANGA).filter_map(Msg::parse).collect();
    let categories = backup
        .all(B_CATEGORIES)
        .filter_map(Msg::parse)
        .map(|c| crate::store::Category {
            name: c.str(CAT_NAME),
            order: c.int(CAT_ORDER),
            flags: c.int(CAT_FLAGS),
            uid: c.int(CAT_UID),
            version: c.int(CAT_VERSION),
            modified: c.int(CAT_MODIFIED),
        })
        .filter(|c| !c.name.is_empty())
        .collect();
    let mut deleted_category_uids = Vec::new();
    let mut deleted_category_names = Vec::new();
    for d in backup.all(B_DELETIONS).filter_map(Msg::parse) {
        if d.str(DEL_KIND) != "category" {
            continue;
        }
        let key = d.str(DEL_KEY);
        if let Some(uid) = key.strip_prefix("uid:").and_then(|s| s.parse::<i64>().ok()) {
            deleted_category_uids.push(uid);
        } else if let Some(name) = key.strip_prefix("name:").filter(|s| !s.is_empty()) {
            deleted_category_names.push(name.to_string());
        }
    }
    Reply {
        mangas,
        categories,
        deleted_category_uids,
        deleted_category_names,
        sources,
        cursor,
        full_requested,
        empty_server: false,
    }
}

fn unmatched_deleted_category_keys(
    categories: &[crate::store::Category],
    deleted_uids: &[i64],
) -> Vec<String> {
    let mut keys = Vec::new();
    for c in categories {
        if c.uid != 0 && deleted_uids.contains(&c.uid) && !c.name.is_empty() {
            let key = format!("name:{}", c.name);
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
    }
    keys
}

fn decode(bytes: Vec<u8>, cursor: i64, full_requested: bool) -> Result<Reply, String> {
    let backup = Msg::parse(&gunzip(bytes)?).ok_or("The server's backup couldn't be read")?;
    Ok(reply_from(&backup, cursor, full_requested))
}

fn gunzip(b: Vec<u8>) -> Result<Vec<u8>, String> {
    if !b.starts_with(&[0x1f, 0x8b]) {
        return Ok(b);
    }
    let mut out = vec![];
    flate2::read::GzDecoder::new(&b[..])
        .read_to_end(&mut out)
        .map_err(|e| e.to_string())?;
    Ok(out)
}

fn gzip(b: &[u8]) -> Result<Vec<u8>, String> {
    let mut gz = flate2::write::GzEncoder::new(vec![], flate2::Compression::default());
    gz.write_all(b).map_err(|e| e.to_string())?;
    gz.finish().map_err(|e| e.to_string())
}

struct Reply {
    mangas: Vec<Msg>,
    categories: Vec<crate::store::Category>,
    deleted_category_uids: Vec<i64>,
    deleted_category_names: Vec<String>,
    sources: HashMap<String, String>,
    cursor: i64,
    full_requested: bool,
    empty_server: bool,
}

fn status_error(e: ureq::Error) -> String {
    match e {
        ureq::Error::StatusCode(401) => "The server didn't accept the API key".to_string(),
        ureq::Error::StatusCode(404) => "No SyncYomi v2 server at that address".to_string(),
        e => e.to_string(),
    }
}

fn sync_agent() -> ureq::Agent {
    ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .timeout_connect(Some(std::time::Duration::from_secs(15)))
            .timeout_global(Some(std::time::Duration::from_secs(120)))
            .build(),
    )
}

fn snapshot_request_cursor(cfg_cursor: i64, manual: bool, empty_local: bool) -> (i64, bool, bool) {
    let full_upload = cfg_cursor == 0 || empty_local;
    let snapshot_cursor = if full_upload || manual { 0 } else { cfg_cursor };
    let had_cursor = cfg_cursor > 0 && !empty_local;
    (snapshot_cursor, full_upload, had_cursor)
}

fn fetch_capabilities(cfg: &Config) -> Result<ServerCaps, String> {
    let host = cfg.host.trim().trim_end_matches('/');
    let res = sync_agent()
        .get(format!("{host}/api/sync/v2/capabilities"))
        .header("X-API-Token", cfg.key.trim())
        .header("X-Device-ID", &cfg.device_id)
        .header("X-Device-Name", "Nano-Tail")
        .header("X-App-Name", "Nano-Tail")
        .header("X-App-Version", env!("CARGO_PKG_VERSION"))
        .call();
    let mut res = match res {
        Err(ureq::Error::StatusCode(404)) => {
            return Ok(ServerCaps {
                v2: false,
                known_fields: false,
            });
        }
        r => r.map_err(status_error)?,
    };
    let bytes = res
        .body_mut()
        .with_config()
        .limit(1 << 20)
        .read_to_vec()
        .map_err(|e| e.to_string())?;
    let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    let known_fields = body["features"]
        .as_array()
        .is_some_and(|f| f.iter().any(|v| v.as_str() == Some("known-fields")));
    Ok(ServerCaps {
        v2: true,
        known_fields,
    })
}

/// The full library, or None if unchanged since `cursor`. Much faster than a merge.
fn snapshot(cfg: &Config, cursor: i64) -> Result<Option<Reply>, String> {
    let host = cfg.host.trim().trim_end_matches('/');
    let res = sync_agent()
        .get(format!("{host}/api/sync/v2/snapshot"))
        .header("X-API-Token", cfg.key.trim())
        .header("X-Device-ID", &cfg.device_id)
        .header("X-Device-Name", "Nano-Tail")
        .header("X-App-Name", "Nano-Tail")
        .header("X-App-Version", env!("CARGO_PKG_VERSION"))
        .header("X-Sync-Cursor", cursor.to_string())
        .call();
    // A fresh server 404s until the first upload. Treat that as an empty library.
    let mut res = match res {
        Err(ureq::Error::StatusCode(404)) => {
            return Ok(Some(Reply {
                mangas: vec![],
                categories: vec![],
                deleted_category_uids: vec![],
                deleted_category_names: vec![],
                sources: HashMap::new(),
                cursor: 0,
                full_requested: false,
                empty_server: true,
            }));
        }
        r => r.map_err(status_error)?,
    };
    if res.status() == 304 {
        return Ok(None);
    }
    let cursor = res
        .headers()
        .get("X-Sync-Cursor")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok())
        .or_else(|| {
            res.headers()
                .get("ETag")
                .and_then(|v| v.to_str().ok())
                .map(|s| s.trim_matches('"'))
                .and_then(|s| s.strip_prefix("seq="))
                .and_then(|v| v.parse().ok())
        })
        .ok_or("The sync server sent an incomplete reply. Try again.")?;
    let bytes = res
        .body_mut()
        .with_config()
        .limit(512 << 20)
        .read_to_vec()
        .map_err(|e| e.to_string())?;
    decode(bytes, cursor, false).map(Some)
}

fn merge(
    cfg: &Config,
    body: &Msg,
    full: bool,
    deleted_categories: &[i64],
    known_fields: bool,
    sync_categories: bool,
) -> Result<Reply, String> {
    let gz = gzip(&body.encode())?;
    let host = cfg.host.trim().trim_end_matches('/');
    let mut req = sync_agent()
        .post(format!("{host}/api/sync/v2/merge"))
        .header("X-API-Token", cfg.key.trim())
        .header("X-Device-ID", &cfg.device_id)
        .header("X-Device-Name", "Nano-Tail")
        .header("X-App-Name", "Nano-Tail")
        .header("X-App-Version", env!("CARGO_PKG_VERSION"))
        .header(
            "X-Sync-Cursor",
            if full {
                "0".into()
            } else {
                cfg.cursor.to_string()
            },
        )
        .header("X-Sync-Full", if full { "true" } else { "false" })
        .header("Content-Type", "application/octet-stream")
        .header("Content-Encoding", "gzip");
    if !deleted_categories.is_empty() {
        let joined: Vec<String> = deleted_categories.iter().map(i64::to_string).collect();
        req = req.header("X-Sync-Deleted-Categories", joined.join(","));
    }
    if known_fields {
        // Claim categories(17) only when syncing categories, so excluding them won't clear server ones.
        let claimed = if sync_categories {
            "manga=1,2,17,106,109"
        } else {
            "manga=1,2,106,109"
        };
        req = req.header("X-Sync-Known-Fields", claimed);
    }
    let mut res = req.send(&gz[..]).map_err(status_error)?;
    let header = |k: &str| {
        res.headers()
            .get(k)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
    };
    let cursor = header("X-Sync-Cursor")
        .and_then(|v| v.parse().ok())
        .ok_or("The sync server sent an incomplete reply. Try again.")?;
    let full_requested =
        header("X-Sync-Full-Requested").is_some_and(|v| v.eq_ignore_ascii_case("true"));
    let bytes = res
        .body_mut()
        .with_config()
        .limit(512 << 20)
        .read_to_vec()
        .map_err(|e| e.to_string())?;
    decode(bytes, cursor, full_requested)
}

fn post_category_deletions(cfg: &Config, keys: &[String]) -> Result<usize, String> {
    if keys.is_empty() {
        return Ok(0);
    }
    let items: Vec<Value> = keys
        .iter()
        .map(|k| json!({ "kind": "category", "key": k }))
        .collect();
    let payload = serde_json::to_vec(&json!({ "items": items })).map_err(|e| e.to_string())?;
    let host = cfg.host.trim().trim_end_matches('/');
    let res = sync_agent()
        .post(format!("{host}/api/sync/v2/deletions"))
        .header("X-API-Token", cfg.key.trim())
        .header("X-Device-ID", &cfg.device_id)
        .header("X-Device-Name", "Nano-Tail")
        .header("X-App-Name", "Nano-Tail")
        .header("X-App-Version", env!("CARGO_PKG_VERSION"))
        .header("Content-Type", "application/json")
        .send(&payload[..]);
    let mut res = match res {
        Err(ureq::Error::StatusCode(404)) => return Ok(0),
        r => r.map_err(status_error)?,
    };
    let bytes = res
        .body_mut()
        .with_config()
        .limit(1 << 20)
        .read_to_vec()
        .map_err(|e| e.to_string())?;
    let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    Ok(body["applied"].as_u64().unwrap_or(0) as usize)
}

enum V1Get {
    Missing,
    Unchanged,
    Got(Vec<u8>, String),
}

/// The old protocol keeps the whole library in one ETag-guarded file.
fn v1_get(cfg: &Config, etag: &str) -> Result<V1Get, String> {
    let host = cfg.host.trim().trim_end_matches('/');
    let mut req = sync_agent()
        .get(format!("{host}/api/sync/content"))
        .header("X-API-Token", cfg.key.trim())
        .header("X-Device-ID", &cfg.device_id)
        .header("X-Device-Name", "Nano-Tail");
    if !etag.is_empty() {
        req = req.header("If-None-Match", etag);
    }
    let mut res = match req.call() {
        Err(ureq::Error::StatusCode(404)) => return Ok(V1Get::Missing),
        r => r.map_err(status_error)?,
    };
    if res.status() == 304 {
        return Ok(V1Get::Unchanged);
    }
    let tag = res
        .headers()
        .get("ETag")
        .and_then(|v| v.to_str().ok())
        .ok_or("The server sent no ETag")?
        .to_string();
    let bytes = res
        .body_mut()
        .with_config()
        .limit(512 << 20)
        .read_to_vec()
        .map_err(|e| e.to_string())?;
    Ok(V1Get::Got(bytes, tag))
}

/// None if another device changed the file since we read it.
fn v1_put(cfg: &Config, body: &Msg, etag: &str) -> Result<Option<String>, String> {
    let gz = gzip(&body.encode())?;
    let host = cfg.host.trim().trim_end_matches('/');
    let res = sync_agent()
        .put(format!("{host}/api/sync/content"))
        .header("X-API-Token", cfg.key.trim())
        .header("X-Device-ID", &cfg.device_id)
        .header("X-Device-Name", "Nano-Tail")
        .header("If-Match", etag)
        .header("Content-Type", "application/octet-stream")
        .header("Content-Encoding", "gzip")
        .send(&gz[..]);
    match res {
        Err(ureq::Error::StatusCode(412)) => Ok(None),
        r => {
            let res = r.map_err(status_error)?;
            Ok(Some(
                res.headers()
                    .get("ETag")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_string(),
            ))
        }
    }
}

fn sync_event_payload(cfg: &Config, event: &str, message: &str) -> Vec<u8> {
    let truncated: String = message.trim().chars().take(400).collect();
    serde_json::to_vec(&json!({
        "event": event,
        "device_id": cfg.device_id,
        "device_name": "Nano-Tail",
        "message": truncated,
    }))
    .unwrap_or_default()
}

/// Reports sync lifecycle events so SyncYomi closes its active-sync banner promptly.
fn post_sync_event(cfg: &Config, event: &str, message: &str) {
    let host = cfg.host.trim().trim_end_matches('/');
    let key = cfg.key.trim();
    if host.is_empty() || key.is_empty() {
        return;
    }
    let payload = sync_event_payload(cfg, event, message);
    let agent = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .timeout_global(Some(std::time::Duration::from_secs(10)))
            .build(),
    );
    let res = agent
        .post(&format!("{host}/api/sync/event"))
        .header("X-API-Token", key)
        .header("X-Device-ID", &cfg.device_id)
        .header("X-Device-Name", "Nano-Tail")
        .header("X-App-Name", "Nano-Tail")
        .header("X-App-Version", env!("CARGO_PKG_VERSION"))
        .header("Content-Type", "application/json")
        .send(&payload[..]);
    if let Err(e) = res {
        crate::logs::push(
            crate::logs::LogLevel::Debug,
            "sync",
            format!("event {event} post skipped: {e}"),
        );
    }
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
struct SyncSummary {
    pulled: usize,
    uploaded: usize,
    deleted_cats: usize,
}

fn format_sync_summary(s: &SyncSummary) -> String {
    let mut parts = Vec::new();
    if s.pulled > 0 {
        parts.push(format!("{} updated", s.pulled));
    }
    if s.uploaded > 0 {
        parts.push(format!("{} uploaded", s.uploaded));
    }
    if s.deleted_cats > 0 {
        let noun = if s.deleted_cats == 1 {
            "category"
        } else {
            "categories"
        };
        parts.push(format!("{} {noun} removed", s.deleted_cats));
    }
    if parts.is_empty() {
        "Synced · Already up to date".to_string()
    } else {
        format!("Synced · {}", parts.join(", "))
    }
}

/// Fallback sync for legacy pre-1.3 servers without `/api/sync/v2`, and compatibility pass after v2.
async fn v1_pass(
    store: &Entity<Store>,
    cfg: &mut Config,
    sync_categories: bool,
    cx: &mut gpui::AsyncApp,
) -> Result<SyncSummary, String> {
    let opts = cfg.options;
    let fetch = store.read_with(cx, |s, _| {
        s.sync_dirty_v1(opts, sync_categories) || !s.sync_dir().join("v1").exists()
    });
    // With changes to send or no copy of the file yet, fetch the file itself.
    let etag = if fetch {
        String::new()
    } else {
        cfg.v1_etag.clone()
    };
    let c = cfg.clone();
    enum V1Parsed {
        Skip,
        Got {
            bytes: Vec<u8>,
            tag: String,
            remote: Msg,
            reply: Reply,
        },
    }
    let parsed = {
        store.update(cx, |s, cx| s.set_sync_stage("Pulling…", cx));
        cx.background_executor()
            .spawn(async move {
                match v1_get(&c, &etag)? {
                    V1Get::Got(bytes, tag) => {
                        let raw = gunzip(bytes.clone())?;
                        let remote = Msg::parse(&raw)
                            .ok_or("The server's old library file couldn't be read")?;
                        let reply = reply_from(&remote, 0, false);
                        Ok::<_, String>(V1Parsed::Got {
                            bytes,
                            tag,
                            remote,
                            reply,
                        })
                    }
                    V1Get::Missing | V1Get::Unchanged => Ok(V1Parsed::Skip),
                }
            })
            .await?
    };
    let V1Parsed::Got {
        bytes,
        tag,
        remote,
        reply,
    } = parsed
    else {
        return Ok(SyncSummary::default());
    };
    let taken = store.update(cx, |s, cx| s.apply_v1(&reply, opts, sync_categories, cx));
    cfg.v1_etag = tag.clone();
    let (mut body, sent, cats_changed, deleted_uids, deleted_names, cat_gen) =
        store.read_with(cx, |s, _| s.v1_outgoing(&remote, opts, sync_categories));
    let repaired = fill_library_ids(&mut body);
    let sent_count = sent.len();
    if sent.is_empty()
        && !repaired
        && !(sync_categories
            && (cats_changed || !deleted_uids.is_empty() || !deleted_names.is_empty()))
    {
        store.update(cx, |s, cx| s.set_v1_etag(tag, cx));
        return Ok(SyncSummary {
            pulled: taken,
            uploaded: 0,
            deleted_cats: 0,
        });
    }
    // The file is replaced whole, so keep the last one we saw.
    let kept = store.read_with(cx, |s, _| s.sync_dir().join("v1-before-upload.bin"));
    let c = cfg.clone();
    store.update(cx, |s, cx| s.set_sync_stage("Uploading…", cx));
    let put = cx
        .background_executor()
        .spawn(async move {
            let _ = std::fs::create_dir_all(kept.parent().unwrap_or(Path::new(".")));
            let _ = std::fs::write(kept, &bytes);
            v1_put(&c, &body, &tag)
        })
        .await?;
    let mut uploaded = 0;
    let mut deleted_cats = 0;
    match put {
        Some(new_tag) => {
            uploaded = sent_count;
            if sync_categories {
                deleted_cats = deleted_uids.len() + deleted_names.len();
            }
            cfg.v1_etag = new_tag.clone();
            store.update(cx, |s, cx| {
                s.mark_synced_v1(sent, cx);
                if sync_categories
                    && (cats_changed || !deleted_uids.is_empty() || !deleted_names.is_empty())
                {
                    s.stamp_unstamped_categories(now_ms() / 1000);
                    s.ack_categories_synced(cat_gen, &deleted_uids, &deleted_names);
                }
                s.set_v1_etag(new_tag, cx);
            });
        }
        // Another device wrote first, so start over from its file next time.
        None => store.update(cx, |s, cx| s.set_v1_etag(String::new(), cx)),
    }
    Ok(SyncSummary {
        pulled: taken,
        uploaded,
        deleted_cats,
    })
}

/// Syncs with SyncYomi v2 when available, falling back to v1 only when the server lacks v2.
pub fn run(store: Entity<Store>, cx: &mut App) {
    run_inner(store, false, cx);
}

/// Starts a user-initiated sync and keeps a floating toast visible through completion.
pub fn run_manual(store: Entity<Store>, cx: &mut App) {
    run_inner(store, true, cx);
}

fn run_inner(store: Entity<Store>, manual: bool, cx: &mut App) {
    let Some(cfg) = store.update(cx, |s, cx| s.start_sync(cx)) else {
        return;
    };
    if manual {
        store.update(cx, |s, cx| {
            s.show_sync_toast(crate::store::SyncToastKind::Syncing, "Syncing…", cx);
        });
    }
    store.update(cx, |s, cx| s.restore_memos_once(cx));
    cx.spawn(async move |cx| {
        let started = std::time::Instant::now();
        // Yield once so GPUI renders the Syncing state before synchronous diffing starts.
        cx.background_executor().timer(std::time::Duration::from_millis(20)).await;
        cx.background_executor()
            .spawn({
                let cfg = cfg.clone();
                async move { post_sync_event(&cfg, "SYNC_STARTED", "") }
            })
            .await;
        let mut cfg = cfg;
        let opts = cfg.options;
        let result: Result<SyncSummary, String> = async {
            let caps = match store.read_with(cx, |s, _| s.cached_sync_caps(&cfg.host, &cfg.key)) {
                Some(c) => c,
                None => {
                    store.update(cx, |s, cx| s.set_sync_stage("Connecting…", cx));
                    let c = {
                        let cfg = cfg.clone();
                        cx.background_executor().spawn(async move { fetch_capabilities(&cfg) }).await?
                    };
                    let (host, key) = (cfg.host.clone(), cfg.key.clone());
                    store.update(cx, |s, _| s.set_cached_sync_caps(host, key, c));
                    crate::logs::push(
                        crate::logs::LogLevel::Info,
                        "sync",
                        format!("server capabilities: v2={} known_fields={}", c.v2, c.known_fields),
                    );
                    c
                }
            };
            let series_count = store.read_with(cx, |s, _| s.all_series().len());
            let empty_local = series_count == 0;
            let (snapshot_cursor, full, had_cursor) = snapshot_request_cursor(cfg.cursor, manual, empty_local);
            let dirty = store.read_with(cx, |s, _| s.sync_dirty(opts));
            let unstamped = opts.categories && store.read_with(cx, |s, _| s.categories().iter().any(|c| c.modified == 0));
            crate::logs::push(
                crate::logs::LogLevel::Info,
                "sync",
                format!("start manual={manual} cursor={} full={full} dirty={dirty} unstamped={unstamped} series={series_count}", cfg.cursor),
            );
            if !caps.v2 {
                crate::logs::push(crate::logs::LogLevel::Info, "sync", "using legacy v1 sync protocol");
                return v1_pass(&store, &mut cfg, opts.categories, cx).await;
            }
            let mut summary = SyncSummary::default();
            if full || manual || !dirty || unstamped {
                store.update(cx, |s, cx| s.set_sync_stage("Pulling…", cx));
                let c = cfg.clone();
                let req_cursor = if unstamped { 0 } else { snapshot_cursor };
                match cx.background_executor().spawn(async move { snapshot(&c, req_cursor) }).await? {
                    Some(reply) => {
                        cfg.cursor = reply.cursor;
                        let total = reply.mangas.len();
                        let applied = store.update(cx, |s, cx| {
                            let prune = opts.categories && !reply.empty_server && had_cursor && !s.categories_changed() && !unstamped;
                            s.apply_sync(&reply, reply.cursor, prune, opts, cx)
                        });
                        summary.pulled += applied;
                        crate::logs::push(
                            crate::logs::LogLevel::Info,
                            "sync",
                            format!("v2 snapshot cursor={} applied={applied} total={total} empty={}", reply.cursor, reply.empty_server),
                        );
                    }
                    None => {
                        crate::logs::push(
                            crate::logs::LogLevel::Info,
                            "sync",
                            format!("v2 snapshot unchanged (304) cursor={req_cursor}"),
                        );
                    }
                }
            }
            if full || store.read_with(cx, |s, _| s.sync_dirty(opts)) {
                let (body, sent, deleted_uids, deleted_names, cat_gen) = store.read_with(cx, |s, _| s.sync_outgoing(full, opts));
                let dirty_now = store.read_with(cx, |s, _| s.sync_dirty(opts));
                if !full || !body.0.is_empty() || !deleted_uids.is_empty() || !deleted_names.is_empty() || dirty_now {
                    store.update(cx, |s, cx| s.set_sync_stage("Uploading…", cx));
                    let sent_count = sent.len();
                    let deleted_count = deleted_uids.len();
                    let mut applied_names = 0;
                    if opts.categories && !deleted_names.is_empty() {
                        let keys: Vec<String> = deleted_names.iter().map(|n| format!("name:{n}")).collect();
                        let sent_name_count = keys.len();
                        let applied = cx
                            .background_executor()
                            .spawn({
                                let cfg = cfg.clone();
                                async move { post_category_deletions(&cfg, &keys) }
                            })
                            .await?;
                        applied_names = applied;
                        crate::logs::push(
                            crate::logs::LogLevel::Info,
                            "sync",
                            format!("v2 name category deletions sent={sent_name_count} applied={applied}"),
                        );
                    }
                    let mut reply = cx
                        .background_executor()
                        .spawn({
                            let (cfg, deleted_uids) = (cfg.clone(), deleted_uids.clone());
                            let known_fields = caps.known_fields;
                            async move { merge(&cfg, &body, full, &deleted_uids, known_fields, opts.categories) }
                        })
                        .await?;
                    if opts.categories && !deleted_uids.is_empty() {
                        let fallback_keys = unmatched_deleted_category_keys(&reply.categories, &deleted_uids);
                        if !fallback_keys.is_empty() {
                            let fallback_count = fallback_keys.len();
                            let applied = cx
                                .background_executor()
                                .spawn({
                                    let cfg = cfg.clone();
                                    async move { post_category_deletions(&cfg, &fallback_keys) }
                                })
                                .await?;
                            crate::logs::push(
                                crate::logs::LogLevel::Info,
                                "sync",
                                format!("v2 fallback name category deletions sent={fallback_count} applied={applied}"),
                            );
                            if applied > 0 {
                                reply.categories.retain(|cat| !(cat.uid != 0 && deleted_uids.contains(&cat.uid)));
                            }
                        }
                    }
                    let full_requested = reply.full_requested;
                    cfg.cursor = reply.cursor;
                    summary.uploaded += sent_count;
                    summary.deleted_cats += deleted_count + applied_names;
                    summary.pulled += store.update(cx, |s, cx| {
                        s.mark_synced(sent, cx);
                        if opts.categories {
                            s.ack_categories_synced(cat_gen, &deleted_uids, &deleted_names);
                        }
                        let prune = opts.categories && !reply.empty_server && !s.categories_changed();
                        let next_cursor = if full_requested { 0 } else { reply.cursor };
                        s.apply_sync(&reply, next_cursor, prune, opts, cx)
                    });
                    crate::logs::push(
                        crate::logs::LogLevel::Info,
                        "sync",
                        format!(
                            "v2 merge uploaded_series={sent_count} deleted_cats={deleted_count} cursor={} full_requested={full_requested}",
                            reply.cursor
                        ),
                    );
                    if full_requested {
                        store.update(cx, |s, cx| s.set_sync_stage("Uploading…", cx));
                        let (full_body, full_sent, _, _, _) = store.read_with(cx, |s, _| s.sync_outgoing(true, opts));
                        let full_sent_count = full_sent.len();
                        let full_reply = cx
                            .background_executor()
                            .spawn({
                                let cfg = cfg.clone();
                                let known_fields = caps.known_fields;
                                async move { merge(&cfg, &full_body, true, &[], known_fields, opts.categories) }
                            })
                            .await?;
                        summary.uploaded += full_sent_count;
                        summary.pulled += store.update(cx, |s, cx| {
                            s.mark_synced(full_sent, cx);
                            let prune = opts.categories && !full_reply.empty_server && !s.categories_changed();
                            s.apply_sync(&full_reply, full_reply.cursor, prune, opts, cx)
                        });
                        crate::logs::push(
                            crate::logs::LogLevel::Info,
                            "sync",
                            format!("v2 full follow-up complete cursor={}", full_reply.cursor),
                        );
                    }
                }
            }
            match v1_pass(&store, &mut cfg, false, cx).await {
                Ok(v1_sum) => {
                    summary.pulled += v1_sum.pulled;
                    summary.uploaded += v1_sum.uploaded;
                    crate::logs::push(
                        crate::logs::LogLevel::Info,
                        "sync",
                        format!("v1 pass pulled={} uploaded={}", v1_sum.pulled, v1_sum.uploaded),
                    );
                    if v1_sum.pulled > 0 && store.read_with(cx, |s, _| s.sync_dirty(opts)) {
                        let (body, sent, deleted_uids, deleted_names, cat_gen) = store.read_with(cx, |s, _| s.sync_outgoing(false, opts));
                        if !body.0.is_empty() || !deleted_uids.is_empty() || !deleted_names.is_empty() {
                            store.update(cx, |s, cx| s.set_sync_stage("Uploading…", cx));
                            let sent_count = sent.len();
                            let v2_reply = cx
                                .background_executor()
                                .spawn({
                                    let (cfg, deleted_uids) = (cfg.clone(), deleted_uids.clone());
                                    let known_fields = caps.known_fields;
                                    async move { merge(&cfg, &body, false, &deleted_uids, known_fields, opts.categories) }
                                })
                                .await?;
                            summary.uploaded += sent_count;
                            summary.pulled += store.update(cx, |s, cx| {
                                s.mark_synced(sent, cx);
                                if opts.categories {
                                    s.ack_categories_synced(cat_gen, &deleted_uids, &deleted_names);
                                }
                                let prune = opts.categories && !v2_reply.empty_server && !s.categories_changed();
                                let next_cursor = if v2_reply.full_requested { 0 } else { v2_reply.cursor };
                                s.apply_sync(&v2_reply, next_cursor, prune, opts, cx)
                            });
                        }
                    }
                }
                Err(e) => {
                    crate::logs::push(
                        crate::logs::LogLevel::Warn,
                        "sync",
                        format!("v1 pass skipped: {e}"),
                    );
                }
            }
            Ok(summary)
        }
        .await;
        match &result {
            Ok(summary) => {
                let msg = format_sync_summary(summary);
                crate::logs::push(
                    crate::logs::LogLevel::Info,
                    "sync",
                    format!("done: {msg} ({}ms)", started.elapsed().as_millis()),
                );
                cx.background_executor()
                    .spawn({
                        let cfg = cfg.clone();
                        async move { post_sync_event(&cfg, "SYNC_SUCCESS", &msg) }
                    })
                    .await;
            }
            Err(e) => {
                crate::logs::push(crate::logs::LogLevel::Warn, "sync", format!("sync failed: {e}"));
                let msg = e.clone();
                cx.background_executor()
                    .spawn({
                        let cfg = cfg.clone();
                        async move { post_sync_event(&cfg, "SYNC_FAILED", &msg) }
                    })
                    .await;
            }
        }
        let min_visible = std::time::Duration::from_millis(650);
        if let Some(rem) = min_visible.checked_sub(started.elapsed())
            && !rem.is_zero()
        {
            cx.background_executor().timer(rem).await;
        }
        let finish_arg = result.as_ref().map(|s| s.pulled).map_err(Clone::clone);
        let again = store.update(cx, |s, cx| {
            match &result {
                Ok(summary) if manual || summary.pulled > 0 || summary.uploaded > 0 || summary.deleted_cats > 0 => {
                    let toast_id = s.show_sync_toast(
                        crate::store::SyncToastKind::Done,
                        format_sync_summary(summary),
                        cx,
                    );
                    let store_for_clear = store.clone();
                    cx.spawn(async move |_, cx| {
                        cx.background_executor().timer(std::time::Duration::from_millis(3500)).await;
                        let _ = cx.update(|cx| {
                            store_for_clear.update(cx, |s, cx| s.clear_sync_toast_if(toast_id, cx));
                        });
                    })
                    .detach();
                }
                Ok(_) => {
                    if s.sync_toast.as_ref().is_some_and(|t| t.kind == crate::store::SyncToastKind::Syncing) {
                        s.dismiss_sync_toast(cx);
                    }
                }
                Err(err) => {
                    let toast_id = s.show_sync_toast(
                        crate::store::SyncToastKind::Error,
                        format!("Sync failed · {err}"),
                        cx,
                    );
                    let store_for_clear = store.clone();
                    cx.spawn(async move |_, cx| {
                        cx.background_executor().timer(std::time::Duration::from_millis(6000)).await;
                        let _ = cx.update(|cx| {
                            store_for_clear.update(cx, |s, cx| s.clear_sync_toast_if(toast_id, cx));
                        });
                    })
                    .detach();
                }
            }
            s.finish_sync(finish_arg, cx)
        });
        if again {
            cx.update(|cx| run(store, cx));
        }
    })
    .detach();
}

fn put_sources(body: &mut Msg, sources: HashMap<String, String>) {
    for (id, name) in sources {
        let mut src = Msg::default();
        src.set_str(1, &name);
        src.set_int(2, id.parse::<u64>().unwrap_or(0) as i64);
        body.push(B_SOURCES, &src);
    }
}

fn category_msg(c: &crate::store::Category, version: i64) -> Msg {
    let mut m = Msg::default();
    m.set_str(CAT_NAME, &c.name);
    m.set_int(CAT_ORDER, c.order);
    if c.flags != 0 {
        m.set_int(CAT_FLAGS, c.flags);
    }
    m.set_int(CAT_VERSION, version);
    m.set_int(CAT_UID, c.uid);
    if c.modified != 0 {
        m.set_int(CAT_MODIFIED, c.modified);
    }
    m
}

// Backup files: the same gzipped message as Mihon's .tachibk.

/// One series as Mihon backs it up, with every chapter's read, bookmark and page.
/// Starts from the synced copy when there is one, so fields from the phone survive.
fn backup_manga(s: &Series, raw: Option<Raw>) -> Msg {
    let Raw { manga, chapters } = raw.unwrap_or_else(|| Raw {
        manga: new_manga(s),
        chapters: HashMap::new(),
    });
    let mut m = manga.without(&[M_CATEGORIES, M_CHAPTERS, M_HISTORY]);
    put_memo(&mut m, M_MEMO, &s.manga["memo"]);
    m.set_int(M_FAVORITE, s.in_library as i64);
    if s.added_at > 0 {
        m.set_int(M_ADDED, s.added_at);
    }
    for o in &s.categories {
        m.0.push((M_CATEGORIES, Val::Varint(*o as u64)));
    }
    put_tracks(&mut m, &s.tracks);
    let p = s.progress.as_ref();
    if s.chapters.is_empty() {
        // Never opened here, so the synced chapters are all there is.
        for c in chapters.values() {
            m.push(M_CHAPTERS, c);
        }
    }
    let read = s.read_flags(&s.chapters);
    for (i, c) in s.chapters.iter().enumerate() {
        let url = c["url"].as_str().unwrap_or("");
        let mut ch = chapters
            .get(url)
            .cloned()
            .unwrap_or_else(|| new_chapter(c, i));
        put_memo(&mut ch, C_MEMO, &c["memo"]);
        ch.set_int(C_READ, read[i] as i64);
        ch.set_int(C_BOOKMARK, s.bookmarks.contains(url) as i64);
        if let Some(p) = p.filter(|p| p.chapter_url == url) {
            ch.set_int(C_PAGE, p.page as i64);
        }
        m.push(M_CHAPTERS, &ch);
    }
    for b in &s.page_bookmarks {
        let mut pm = Msg::default();
        pm.set_str(PM_CHAPTER, &b.chapter_url);
        pm.set_int(PM_PAGE, b.page as i64);
        pm.set_str(PM_NAME, &b.chapter_name);
        pm.set_int(PM_AT, b.at);
        pm.set_f32(PM_TOP, b.top);
        m.push(M_PAGEMARKS, &pm);
    }
    if let Some(p) = p {
        let mut h = Msg::default();
        h.set_str(H_URL, &p.chapter_url);
        h.set_int(H_READ_AT, p.at);
        m.push(M_HISTORY, &h);
    }
    m
}

/// Takes backup series in. Only adds: a series already here stays in the library and keeps its categories,
/// and sync's own record stays as it was, so restored changes go up on the next sync.
fn restore_series(
    series: &mut Vec<Series>,
    mangas: &[Msg],
    sources: &HashMap<String, String>,
) -> usize {
    let mut taken = 0;
    for m in mangas {
        let (source, url) = ((m.int(M_SOURCE) as u64).to_string(), m.str(M_URL));
        let before = series
            .iter()
            .find(|s| s.source == source && s.url() == url)
            .cloned();
        if let Some((ix, _)) = incoming(series, m, None, sources, true) {
            let s = &mut series[ix];
            if let Some(old) = before {
                s.in_library |= old.in_library;
                // Custom covers are device-local, so restoring a backup never replaces the local choice.
                s.custom_cover = old.custom_cover;
                let added: Vec<i64> = s
                    .categories
                    .iter()
                    .copied()
                    .filter(|c| !old.categories.contains(c))
                    .collect();
                s.categories = old.categories.into_iter().chain(added).collect();
                // The backup's unread chapters and missing bookmarks don't undo ones made here.
                s.marks
                    .extend(old.marks.into_iter().filter(|(_, read)| *read));
                s.bookmarks.extend(old.bookmarks);
                for b in old.page_bookmarks {
                    if !s.page_bookmarks.iter().any(|m| m.same_page(&b)) {
                        s.page_bookmarks.push(b);
                    }
                }
                s.sync = old.sync;
            }
            taken += 1;
        }
    }
    taken
}

impl Store {
    /// The library and history as a Mihon backup file, and how many series it holds.
    pub fn backup(&self) -> Result<(Vec<u8>, usize), String> {
        let dir = self.sync_dir();
        let mut body = Msg::default();
        let mut sources = HashMap::new();
        let mut count = 0;
        for s in self.all_series().iter().filter(|s| {
            !s.url().is_empty()
                && (s.in_library || s.progress.is_some() || !s.page_bookmarks.is_empty())
        }) {
            let raw = s
                .sync
                .as_ref()
                .and_then(|_| Raw::load(&dir, &s.source, s.url()));
            body.push(B_MANGA, &backup_manga(s, raw));
            sources.insert(s.source.clone(), s.source_name.clone());
            count += 1;
        }
        put_sources(&mut body, sources);
        for c in self.categories() {
            body.push(B_CATEGORIES, &category_msg(&c, c.version));
        }
        Ok((gzip(&body.encode())?, count))
    }

    /// Merges a Mihon or Nano backup into the library. Newer reading progress wins; nothing is removed.
    pub fn restore(
        &mut self,
        bytes: Vec<u8>,
        cx: &mut gpui::Context<Self>,
    ) -> Result<usize, String> {
        let reply =
            decode(bytes, 0, false).map_err(|_| "That file isn't a Mihon backup".to_string())?;
        if reply.mangas.is_empty() {
            return Err("That backup has no series in it".into());
        }
        self.restore_categories(reply.categories.clone());
        let mut taken = 0;
        self.edit_series(cx, |series| {
            taken = restore_series(series, &reply.mangas, &reply.sources)
        });
        Ok(taken)
    }
}

pub struct Sent {
    source: String,
    url: String,
    snapshot: Snapshot,
    raw: Raw,
}

fn fill_library_ids(body: &mut Msg) -> bool {
    let mut filled = false;
    for (n, v) in &mut body.0 {
        let (&mut B_MANGA, Val::Bytes(b)) = (n, v) else {
            continue;
        };
        let Some(mut manga) = Msg::parse(b) else {
            continue;
        };
        let mut changed = false;
        for (n, v) in &mut manga.0 {
            let (&mut M_TRACKING, Val::Bytes(t)) = (n, v) else {
                continue;
            };
            let Some(mut track) = Msg::parse(t).filter(|t| t.get(T_LIBRARY_ID).is_none()) else {
                continue;
            };
            track.set_int(T_LIBRARY_ID, 0);
            *t = track.encode();
            changed = true;
        }
        if changed {
            *b = manga.encode();
            filled = true;
        }
    }
    filled
}

/// The series as the server last had it.
fn whole(raw: &Raw, s: &Series, opts: SyncOptions) -> Msg {
    let mut m = raw.manga.clone();
    if opts.sync_chapters() {
        for c in raw.chapters.values() {
            m.push(M_CHAPTERS, c);
        }
    }
    if opts.sync_history()
        && let Some(p) = &s.progress
    {
        let mut h = Msg::default();
        h.set_str(H_URL, &p.chapter_url);
        h.set_int(H_READ_AT, p.at);
        m.push(M_HISTORY, &h);
    }
    m
}

/// The old file with our changes laid into it.
#[cfg(test)]
fn v1_merge(series: &[Series], remote: &Msg, now: i64) -> (Msg, Vec<Sent>) {
    v1_merge_with(series, remote, now, SyncOptions::default())
}

fn v1_merge_with(series: &[Series], remote: &Msg, now: i64, opts: SyncOptions) -> (Msg, Vec<Sent>) {
    let mut body = remote.clone();
    let mut sent = vec![];
    let mut sources: HashMap<String, String> = HashMap::new();
    for s in series.iter().filter(|s| dirty1(s, opts)) {
        let at = body.0.iter().position(|(n, v)| {
            matches!((n, v), (&B_MANGA, Val::Bytes(b)) if Msg::parse(b).is_some_and(|m| (m.int(M_SOURCE) as u64).to_string() == s.source && m.str(M_URL) == s.url()))
        });
        let theirs = at.and_then(|i| match &body.0[i].1 {
            Val::Bytes(b) => Msg::parse(b),
            _ => None,
        });
        let raw = theirs.as_ref().map(|m| {
            let mut raw = Raw::default();
            raw.update(m);
            raw
        });
        let old = s.sync1.as_ref().map(|m| &m.sent);
        let (out, raw) = outgoing_since_with(s, old, raw, now, opts);
        // Their chapters and history stay, ours replace or join them.
        let mut full = raw.manga.clone();
        let mut seen = std::collections::HashSet::new();
        if let Some(t) = &theirs {
            for c in t.all(M_CHAPTERS).filter_map(Msg::parse) {
                let url = c.str(C_URL);
                full.push(M_CHAPTERS, raw.chapters.get(&url).unwrap_or(&c));
                seen.insert(url);
            }
            for h in t.all(M_HISTORY).filter_map(Msg::parse) {
                full.push(M_HISTORY, &h);
            }
        }
        let mut fresh: Vec<&Msg> = raw
            .chapters
            .values()
            .filter(|c| !seen.contains(&c.str(C_URL)))
            .collect();
        fresh.sort_by_key(|c| c.int(C_ORDER));
        for c in fresh {
            full.push(M_CHAPTERS, c);
        }
        for h in out.all(M_HISTORY).filter_map(Msg::parse) {
            full.push(M_HISTORY, &h);
        }
        match at {
            Some(i) => body.0[i].1 = Val::Bytes(full.encode()),
            None => body.push(B_MANGA, &full),
        }
        sources.insert(s.source.clone(), s.source_name.clone());
        sent.push(Sent {
            source: s.source.clone(),
            url: s.url().to_string(),
            snapshot: Snapshot::of(s).merge_enabled(old, opts),
            raw,
        });
    }
    let known: std::collections::HashSet<String> = remote
        .all(B_SOURCES)
        .filter_map(Msg::parse)
        .map(|m| (m.int(2) as u64).to_string())
        .collect();
    sources.retain(|id, _| !known.contains(id));
    put_sources(&mut body, sources);
    (body, sent)
}

/// Fills in dropped ids from the phone's copies.
fn restore_memos(series: &mut [Series], dir: &Path) {
    for s in series.iter_mut().filter(|s| s.sync.is_some()) {
        if let Some(memo) =
            Raw::load(dir, &s.source, s.url()).and_then(|raw| memo_of(&raw.manga, M_MEMO))
        {
            s.manga["memo"] = memo;
        }
    }
}

impl Store {
    fn restore_memos_once(&mut self, cx: &mut gpui::Context<Self>) {
        let dir = self.sync_dir();
        let done = dir.join("memos-restored");
        if done.exists() {
            return;
        }
        self.edit_series(cx, |series| restore_memos(series, &dir));
        if let Err(e) = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&done, "")) {
            eprintln!("sync: save {}: {e}", done.display());
        }
    }

    pub(crate) fn sync_dirty(&self, opts: SyncOptions) -> bool {
        let categories = self.categories();
        (opts.categories
            && (self.categories_changed()
                || !self.pending_deleted_category_uids().is_empty()
                || !self.pending_deleted_category_names().is_empty()
                || categories.iter().any(|c| c.modified == 0)))
            || (opts.library_entries && self.all_series().iter().any(|s| dirty(s, opts)))
    }

    fn sync_dir(&self) -> PathBuf {
        self.dir().join("sync")
    }

    fn sync_outgoing(
        &self,
        full: bool,
        opts: SyncOptions,
    ) -> (Msg, Vec<Sent>, Vec<i64>, Vec<String>, u64) {
        let (now, dir) = (now_ms(), self.sync_dir());
        let mut body = Msg::default();
        let mut sent = vec![];
        let categories = self.categories();
        let unstamped: Vec<i64> = if opts.categories {
            categories
                .iter()
                .filter(|c| c.modified == 0)
                .map(|c| c.order)
                .collect()
        } else {
            vec![]
        };
        if opts.library_entries {
            let mut sources: HashMap<String, String> = HashMap::new();
            for s in self.all_series() {
                // A version tie keeps the phone's copy, so forgetting sent categories forces M_VERSION to bump.
                let again = opts.categories && s.categories.iter().any(|o| unstamped.contains(o));
                let changed = again || dirty(s, opts);
                if full {
                    if s.url().is_empty() || !(s.in_library || s.progress.is_some() || changed) {
                        continue;
                    }
                } else if !changed {
                    continue;
                }
                let raw = s
                    .sync
                    .as_ref()
                    .and_then(|_| Raw::load(&dir, &s.source, s.url()));
                let old = s.sync.as_ref().map(|x| &x.sent);
                let (mut m, raw) = match (changed, raw) {
                    (true, raw) if !again => outgoing_with(s, raw, now, opts),
                    (true, raw) => {
                        let old_for_again = s.sync.as_ref().map(|x| Snapshot {
                            categories: vec![],
                            ..x.sent.clone()
                        });
                        outgoing_since_with(s, old_for_again.as_ref(), raw, now, opts)
                    }
                    (false, Some(raw)) => (Msg::default(), raw),
                    (false, None) => continue,
                };
                if full {
                    m = whole(&raw, s, opts);
                }
                if !opts.categories {
                    m = m.without(&[M_CATEGORIES]);
                }
                if !opts.sync_tracking() {
                    m = m.without(&[M_TRACKING]);
                }
                body.push(B_MANGA, &m);
                sources.insert(s.source.clone(), s.source_name.clone());
                if changed {
                    sent.push(Sent {
                        source: s.source.clone(),
                        url: s.url().to_string(),
                        snapshot: Snapshot::of(s).merge_enabled(old, opts),
                        raw,
                    });
                }
            }
            put_sources(&mut body, sources);
        }
        let cat_gen = self.categories_gen();
        if opts.categories {
            let deleted_uids = if full {
                vec![]
            } else {
                self.pending_deleted_category_uids()
            };
            let deleted_names = if full {
                vec![]
            } else {
                self.pending_deleted_category_names()
            };
            let cats_changed = self.categories_changed();
            // SyncYomi maps BackupManga.categories (orders) to category UIDs using the BackupCategories
            // present in the same upload, so send all live categories whenever any manga or category is pushed.
            if !sent.is_empty()
                || cats_changed
                || !unstamped.is_empty()
                || !deleted_uids.is_empty()
                || !deleted_names.is_empty()
                || full
            {
                for c in &categories {
                    // A first stamp needs a newer version or the server keeps its unstamped copy.
                    let new = c.modified == 0;
                    let stamped = crate::store::Category {
                        modified: if new || cats_changed {
                            now / 1000
                        } else {
                            c.modified
                        },
                        ..c.clone()
                    };
                    body.push(
                        B_CATEGORIES,
                        &category_msg(&stamped, c.version + new as i64),
                    );
                }
            }
            (body, sent, deleted_uids, deleted_names, cat_gen)
        } else {
            (body, sent, vec![], vec![], cat_gen)
        }
    }

    fn sync_dirty_v1(&self, opts: SyncOptions, sync_categories: bool) -> bool {
        (sync_categories
            && (self.categories_changed()
                || !self.pending_deleted_category_uids().is_empty()
                || !self.pending_deleted_category_names().is_empty()
                || self.categories().iter().any(|c| c.modified == 0)))
            || (opts.library_entries && self.all_series().iter().any(|s| dirty1(s, opts)))
    }

    fn v1_outgoing(
        &self,
        remote: &Msg,
        opts: SyncOptions,
        sync_categories: bool,
    ) -> (Msg, Vec<Sent>, bool, Vec<i64>, Vec<String>, u64) {
        let (mut body, sent) = if opts.library_entries {
            v1_merge_with(self.all_series(), remote, now_ms(), opts)
        } else {
            (remote.clone(), vec![])
        };
        let categories = self.categories();
        let cats_changed = sync_categories && self.categories_changed();
        let has_unstamped = sync_categories && categories.iter().any(|c| c.modified == 0);
        let deleted_uids = if sync_categories {
            self.pending_deleted_category_uids()
        } else {
            vec![]
        };
        let deleted_names = if sync_categories {
            self.pending_deleted_category_names()
        } else {
            vec![]
        };
        let cat_gen = self.categories_gen();
        if sync_categories
            && (cats_changed
                || has_unstamped
                || !sent.is_empty()
                || !deleted_uids.is_empty()
                || !deleted_names.is_empty())
        {
            body = body.without(&[B_CATEGORIES]);
            let now_secs = now_ms() / 1000;
            for c in &categories {
                let new = c.modified == 0;
                let stamped = crate::store::Category {
                    modified: if new || cats_changed {
                        now_secs
                    } else {
                        c.modified
                    },
                    ..c.clone()
                };
                body.push(
                    B_CATEGORIES,
                    &category_msg(&stamped, c.version + new as i64),
                );
            }
        }
        (
            body,
            sent,
            cats_changed || has_unstamped,
            deleted_uids,
            deleted_names,
            cat_gen,
        )
    }

    fn mark_synced_v1(&mut self, sent: Vec<Sent>, cx: &mut gpui::Context<Self>) {
        let dir = self.sync_dir().join("v1");
        for s in &sent {
            s.raw.save(&dir, &s.source, &s.url);
        }
        self.edit_series(cx, |series| {
            for x in sent {
                if let Some(s) = series
                    .iter_mut()
                    .find(|s| s.source == x.source && s.url() == x.url)
                {
                    s.sync1 = Some(Meta { sent: x.snapshot });
                }
            }
        });
    }

    fn apply_v1(
        &mut self,
        reply: &Reply,
        opts: SyncOptions,
        sync_categories: bool,
        cx: &mut gpui::Context<Self>,
    ) -> usize {
        if sync_categories && !reply.categories.is_empty() {
            self.take_categories(reply.categories.clone(), false);
        }
        let mut taken = 0;
        if opts.library_entries {
            let dir = self.sync_dir().join("v1");
            self.edit_series(cx, |series| {
                for m in &reply.mangas {
                    if apply_series_reply(series, m, &dir, &reply.sources, true, opts) {
                        taken += 1;
                    }
                }
            });
        }
        taken
    }

    pub fn mark_synced(&mut self, sent: Vec<Sent>, cx: &mut gpui::Context<Self>) {
        let dir = self.sync_dir();
        for s in &sent {
            s.raw.save(&dir, &s.source, &s.url);
        }
        self.edit_series(cx, |series| {
            for x in sent {
                if let Some(s) = series
                    .iter_mut()
                    .find(|s| s.source == x.source && s.url() == x.url)
                {
                    s.sync = Some(Meta { sent: x.snapshot });
                }
            }
        });
    }

    fn apply_sync(
        &mut self,
        reply: &Reply,
        cursor: i64,
        prune_categories: bool,
        opts: SyncOptions,
        cx: &mut gpui::Context<Self>,
    ) -> usize {
        if opts.categories {
            if !reply.categories.is_empty() || prune_categories {
                self.take_categories(reply.categories.clone(), prune_categories);
            }
            if !reply.deleted_category_uids.is_empty() {
                self.drop_categories_by_uid(&reply.deleted_category_uids);
            }
            if !reply.deleted_category_names.is_empty() {
                self.drop_categories_by_name(&reply.deleted_category_names);
            }
        }
        let mut taken = 0;
        if opts.library_entries {
            let dir = self.sync_dir();
            self.edit_series(cx, |series| {
                for m in &reply.mangas {
                    if apply_series_reply(series, m, &dir, &reply.sources, false, opts) {
                        taken += 1;
                    }
                }
            });
        }
        self.set_sync_cursor(cursor, cx);
        taken
    }
}

fn apply_series_reply(
    series: &mut Vec<Series>,
    m: &Msg,
    dir: &Path,
    sources: &HashMap<String, String>,
    v1: bool,
    opts: SyncOptions,
) -> bool {
    let (source, url) = ((m.int(M_SOURCE) as u64).to_string(), m.str(M_URL));
    let existing = series.iter().find(|s| s.source == source && s.url() == url);
    let before_snap = existing.map(Snapshot::of);
    let before_chapters_empty = existing.map(|s| s.chapters.is_empty());
    let raw_missing = !Raw::path(dir, &source, &url).exists();
    let raw = existing.and_then(|_| Raw::load(dir, &source, &url));
    let Some((ix, raw)) = merge_series(series, m, raw, sources, v1, opts) else {
        return false;
    };
    let changed = before_snap.as_ref() != Some(&Snapshot::of(&series[ix]))
        || (before_chapters_empty == Some(true) && !series[ix].chapters.is_empty());
    if changed || before_snap.is_none() || raw_missing {
        raw.save(dir, &source, &url);
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn series() -> Series {
        let mut s = Series::new(
            "7537715367149829912".into(),
            "Comix".into(),
            json!({ "url": "/m", "title": "T" }),
        );
        s.chapters = Arc::new(
            (0..4)
                .rev()
                .map(|i| json!({ "url": format!("/c{i}"), "name": format!("Ch.{i}") }))
                .collect(),
        );
        s
    }

    #[test]
    fn backups_carry_page_bookmarks_and_restores_only_add() {
        let mut s = series();
        s.in_library = false;
        s.page_bookmarks.push(crate::store::PageBookmark {
            chapter_url: "/c1".into(),
            chapter_name: "Ch.1".into(),
            page: 3,
            at: 7,
            top: 0.5,
        });
        let m = backup_manga(&s, None);
        assert_eq!(m.all(M_PAGEMARKS).count(), 1);

        // A fresh device brings the series in on its page bookmarks alone
        let mut fresh: Vec<Series> = vec![];
        incoming(&mut fresh, &m, None, &HashMap::new(), true).unwrap();
        assert_eq!(fresh[0].page_bookmarks.len(), 1);
        assert_eq!(fresh[0].page_bookmark("/c1", 3).map(|b| b.top), Some(0.5));

        // A device with its own keeps it and only gains the backup's
        let mut mine = fresh[0].clone();
        mine.page_bookmarks.clear();
        mine.page_bookmarks.push(crate::store::PageBookmark {
            chapter_url: "/c9".into(),
            chapter_name: "Other".into(),
            page: 0,
            at: 9,
            top: 0.,
        });
        let mut list = vec![mine];
        restore_series(&mut list, &[m], &HashMap::new());
        assert_eq!(
            list[0].page_bookmarks.len(),
            2,
            "a restore never replaces local page bookmarks"
        );
    }

    /// The headers `merge` sends.
    fn merge_headers(full: bool, deleted: &[i64]) -> String {
        use std::io::BufRead;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let host = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let mut reader = std::io::BufReader::new(conn.try_clone().unwrap());
            let (mut head, mut length) = (String::new(), 0);
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" {
                    break;
                }
                if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
                    length = n.trim().parse().unwrap();
                }
                head.push_str(&line.to_lowercase());
            }
            std::io::copy(&mut reader.take(length), &mut std::io::sink()).unwrap();
            conn.write_all(b"HTTP/1.1 200 OK\r\nX-Sync-Cursor: 7\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
            head
        });
        let cfg = Config {
            host,
            key: "k".into(),
            device_id: "d".into(),
            ..Default::default()
        };
        merge(&cfg, &Msg::default(), full, deleted, true, true).unwrap();
        server.join().unwrap()
    }

    #[test]
    fn a_merge_names_the_fields_it_knows_and_the_categories_deleted() {
        let head = merge_headers(false, &[22, 33]);
        assert!(
            head.contains("x-sync-deleted-categories: 22,33\r\n"),
            "{head}"
        );
        assert!(
            head.contains("x-sync-known-fields: manga=1,2,17,106,109\r\n"),
            "{head}"
        );
        assert!(head.contains("x-sync-full: false\r\n"), "{head}");
        assert!(!merge_headers(false, &[]).contains("x-sync-deleted-categories"));
    }

    #[test]
    fn a_full_merge_says_so_and_starts_from_the_beginning() {
        let head = merge_headers(true, &[]);
        assert!(
            head.contains("x-sync-full: true\r\n") && head.contains("x-sync-cursor: 0\r\n"),
            "{head}"
        );
    }

    #[test]
    fn the_old_file_does_not_undo_a_removal_the_new_sync_already_took() {
        let mut s = series();
        s.in_library = true;
        let file = outgoing(&s, None, 1000).0;
        s.sync1 = Some(Meta {
            sent: Snapshot::of(&s),
        });
        s.in_library = false;
        s.sync = Some(Meta {
            sent: Snapshot::of(&s),
        });
        assert!(
            s.kept(),
            "dropping it here would let the old file add it back"
        );
        let mut list = vec![s];
        merge_series(
            &mut list,
            &file,
            None,
            &HashMap::new(),
            true,
            SyncOptions::default(),
        )
        .unwrap();
        assert!(!list[0].in_library && unsent_v1(&list[0]));
    }

    #[test]
    fn a_reply_merges_around_what_changed_here_while_it_was_on_the_way() {
        let mut s = series();
        s.in_library = true;
        s.bookmarks.insert("/c0".into());
        let (_, raw) = outgoing(&s, None, 1000);
        s.sync = Some(Meta {
            sent: Snapshot::of(&s),
        });
        // Here a chapter is read and a bookmark removed, while the phone bookmarks another
        s.mark(&["/c1".to_string()], true);
        s.bookmarks.remove("/c0");
        let mut reply = raw.manga.clone();
        for (url, order) in [("/c0", 3), ("/c3", 0)] {
            let mut c = raw
                .chapters
                .get(url)
                .cloned()
                .unwrap_or_else(|| new_chapter(&s.chapters[order], order));
            c.set_int(C_BOOKMARK, 1);
            reply.push(M_CHAPTERS, &c);
        }
        let mut list = vec![s];
        let (_, raw) = merge_series(
            &mut list,
            &reply,
            Some(raw),
            &HashMap::new(),
            false,
            SyncOptions::default(),
        )
        .unwrap();
        assert!(list[0].bookmarks.contains("/c3") && !list[0].bookmarks.contains("/c0"));
        assert_eq!(list[0].marks.get("/c1"), Some(&true));
        let (out, _) = outgoing(&list[0], Some(raw), 2000);
        let sent: HashMap<String, Msg> = out
            .all(M_CHAPTERS)
            .filter_map(Msg::parse)
            .map(|c| (c.str(C_URL), c))
            .collect();
        // Chapters that came with the reply go back as they were unless they changed here
        assert!(
            sent.get("/c3")
                .and_then(|c| c.bool(C_BOOKMARK))
                .unwrap_or(true)
        );
        assert_eq!(sent["/c0"].bool(C_BOOKMARK), Some(false));
        assert_eq!(sent["/c1"].bool(C_READ), Some(true));
    }

    #[test]
    fn wire_round_trip_keeps_unknown_fields() {
        let mut m = Msg::default();
        m.set_int(1, 7537715367149829912);
        m.set_str(2, "/m");
        m.0.push((18, Val::Bytes(vec![8, 1]))); // a tracker Nano doesn't read
        m.set(9000, Val::Fixed64(42));
        let back = Msg::parse(&m.encode()).unwrap();
        assert_eq!(back, m);
        assert_eq!(back.int(1), 7537715367149829912);
    }

    #[test]
    fn server_progress_comes_in_and_local_changes_go_out_on_its_bytes() {
        // The phone's copy: in the library, reading /c1 at page 3, /c0 read, plus a tracker.
        let mut ch0 = Msg::default();
        ch0.set_str(C_URL, "/c0");
        ch0.set_int(C_READ, 1);
        ch0.set_int(C_VERSION, 5);
        let mut ch1 = Msg::default();
        ch1.set_str(C_URL, "/c1");
        ch1.set_str(C_NAME, "Ch.1");
        ch1.set_int(C_PAGE, 3);
        ch1.set_int(5, 1); // bookmarked
        ch1.set_int(C_VERSION, 2);
        let mut h = Msg::default();
        h.set_str(H_URL, "/c1");
        h.set_int(H_READ_AT, 1000);
        let mut m = new_manga(&series());
        m.set_int(M_VERSION, 9);
        m.0.push((18, Val::Bytes(vec![8, 1])));
        m.push(M_CHAPTERS, &ch0);
        m.push(M_CHAPTERS, &ch1);
        m.push(M_HISTORY, &h);

        let mut list = vec![];
        let (_, raw) = incoming(&mut list, &m, None, &HashMap::new(), false).unwrap();
        let s = &mut list[0];
        assert!(s.in_library);
        assert_eq!(
            s.progress
                .as_ref()
                .map(|p| (p.chapter_url.as_str(), p.page)),
            Some(("/c1", 3))
        );
        assert!(!dirty(s, SyncOptions::default()), "nothing changed here");

        // Read on into /c2 here.
        s.chapters = series().chapters;
        s.mark(&["/c1".into()], true);
        s.progress = Some(Progress {
            chapter_url: "/c2".into(),
            chapter_name: "Ch.2".into(),
            page: 1,
            pages: 10,
            at: 4000,
        });
        assert!(dirty(s, SyncOptions::default()));
        let (out, _) = outgoing(s, Some(raw), 5000);
        assert_eq!(out.int(M_VERSION), 9, "the series itself didn't change");
        assert!(out.all(18).next().is_some(), "tracker kept");
        let chs: Vec<Msg> = out.all(M_CHAPTERS).filter_map(Msg::parse).collect();
        let by = |u: &str| chs.iter().find(|c| c.str(C_URL) == u).cloned();
        let c1 = by("/c1").expect("/c1 now read");
        assert_eq!(
            (c1.bool(C_READ), c1.int(5), c1.int(C_VERSION)),
            (Some(true), 1, 3),
            "bookmark kept, version bumped"
        );
        assert_eq!(by("/c2").map(|c| c.int(C_PAGE)), Some(1));
        assert!(by("/c0").is_none(), "already read there");
        assert!(by("/c3").is_none());
        let hist = Msg::parse(out.all(M_HISTORY).next().unwrap()).unwrap();
        assert_eq!((hist.str(H_URL), hist.int(H_READ_AT)), ("/c2".into(), 4000));
    }

    #[test]
    fn clearing_history_blocks_older_server_progress_and_allows_newer() {
        let mut h = Msg::default();
        h.set_str(H_URL, "/c1");
        h.set_int(H_READ_AT, 1000);
        let mut m = new_manga(&series());
        m.push(M_HISTORY, &h);

        let mut list = vec![];
        incoming(&mut list, &m, None, &HashMap::new(), false).unwrap();
        assert!(list[0].progress.is_some());

        crate::store::clear_progress_for(&mut list, "7537715367149829912", "/m", 2000);
        assert!(list[0].progress.is_none());

        // Older server history does not resurrect cleared progress.
        incoming(&mut list, &m, None, &HashMap::new(), false).unwrap();
        assert!(list[0].progress.is_none());

        // Newer progress after the clear comes in normally.
        let mut newer_h = Msg::default();
        newer_h.set_str(H_URL, "/c2");
        newer_h.set_int(H_READ_AT, 3000);
        let mut newer_m = new_manga(&series());
        newer_m.push(M_HISTORY, &newer_h);
        incoming(&mut list, &newer_m, None, &HashMap::new(), false).unwrap();
        assert_eq!(
            list[0].progress.as_ref().map(|p| p.chapter_url.as_str()),
            Some("/c2")
        );
    }

    #[test]
    fn clear_then_sync_then_undo_restores_progress_and_tombstone() {
        let mut h = Msg::default();
        h.set_str(H_URL, "/c1");
        h.set_int(H_READ_AT, 1000);
        let mut m = new_manga(&series());
        m.push(M_HISTORY, &h);

        let mut list = vec![];
        incoming(&mut list, &m, None, &HashMap::new(), false).unwrap();
        let cleared =
            crate::store::clear_progress_for(&mut list, "7537715367149829912", "/m", 2000).unwrap();

        // Sync runs while cleared: old server progress stays blocked.
        incoming(&mut list, &m, None, &HashMap::new(), false).unwrap();
        assert!(list[0].progress.is_none());
        assert_eq!(list[0].history_cleared_at, 2000);

        // Undo restores the pre-clear progress and pre-clear tombstone.
        crate::store::restore_progress_entries(&mut list, vec![cleared]);
        assert_eq!(
            list[0]
                .progress
                .as_ref()
                .map(|p| (p.chapter_url.as_str(), p.at)),
            Some(("/c1", 1000))
        );
        assert_eq!(list[0].history_cleared_at, 0);

        // Progress newer than the restored 1000 (still below the old 2000 clear) is accepted again.
        let mut mid_h = Msg::default();
        mid_h.set_str(H_URL, "/c2");
        mid_h.set_int(H_READ_AT, 1500);
        let mut mid_m = new_manga(&series());
        mid_m.push(M_HISTORY, &mid_h);
        incoming(&mut list, &mid_m, None, &HashMap::new(), false).unwrap();
        assert_eq!(
            list[0]
                .progress
                .as_ref()
                .map(|p| (p.chapter_url.as_str(), p.at)),
            Some(("/c2", 1500))
        );
    }

    #[test]
    fn tracks_use_mihons_tracking_field() {
        // The phone tracks it on MyAnimeList (with a field Nano doesn't know) and on Shikimori.
        let mut mal = Msg::default();
        mal.set_int(T_SYNC_ID, 1);
        mal.set_int(T_MEDIA_ID, 2);
        mal.set(T_LAST_READ, Val::Fixed32(4f32.to_bits()));
        mal.set_int(T_STATUS, 1);
        mal.set_int(500, 7);
        let mut shiki = Msg::default();
        shiki.set_int(T_SYNC_ID, 4);
        shiki.set_int(T_MEDIA_ID, 9);
        let mut m = new_manga(&series());
        m.set_int(M_VERSION, 3);
        m.push(M_TRACKING, &mal);
        m.push(M_TRACKING, &shiki);
        let mut list = vec![];
        let (_, raw) = incoming(&mut list, &m, None, &HashMap::new(), false).unwrap();
        let s = &mut list[0];
        assert_eq!(s.tracks.len(), 1, "only the trackers Nano handles");
        assert_eq!((s.tracks[0].media_id, s.tracks[0].last_read), (2, 4.));
        assert!(!dirty(s, SyncOptions::default()));

        s.tracks[0].last_read = 6.;
        s.tracks.push(Track {
            tracker: 2,
            media_id: 30,
            status: 5,
            ..Track::default()
        });
        let (out, _) = outgoing(s, Some(raw), 5000);
        assert_eq!(out.int(M_VERSION), 4);
        let sent: Vec<Msg> = out.all(M_TRACKING).filter_map(Msg::parse).collect();
        let by = |id: i64| {
            sent.iter()
                .find(|e| e.int(T_SYNC_ID) == id)
                .cloned()
                .unwrap()
        };
        assert_eq!(sent.len(), 3);
        assert_eq!(
            (by(1).f32(T_LAST_READ), by(1).int(500)),
            (6., 7),
            "unknown field kept"
        );
        assert_eq!(by(4), shiki);
        assert_eq!((by(2).int(T_MEDIA_ID), by(2).int(T_STATUS)), (30, 5));
    }

    #[test]
    fn marks_and_bookmarks_use_mihons_chapter_fields() {
        // The phone read /c3 and bookmarked /c2, and we're reading /c1.
        let mut ch3 = Msg::default();
        ch3.set_str(C_URL, "/c3");
        ch3.set_int(C_READ, 1);
        let mut ch2 = Msg::default();
        ch2.set_str(C_URL, "/c2");
        ch2.set_int(C_BOOKMARK, 1);
        let mut m = new_manga(&series());
        m.push(M_CHAPTERS, &ch3);
        m.push(M_CHAPTERS, &ch2);
        let mut list = vec![series()];
        list[0].in_library = true;
        list[0].progress = Some(Progress {
            chapter_url: "/c1".into(),
            chapter_name: "".into(),
            page: 0,
            pages: 5,
            at: 1,
        });
        let (_, raw) = incoming(&mut list, &m, None, &HashMap::new(), false).unwrap();
        let s = &mut list[0];
        assert_eq!(
            s.marks.get("/c3"),
            Some(&true),
            "read on the phone, so read here too"
        );
        assert!(s.bookmarks.contains("/c2"));

        // Here: unread /c3 again, bookmark /c0, unbookmark /c2.
        s.mark(&["/c3".into()], false);
        s.mark(&["/c0".into()], true);
        s.toggle_bookmark("/c0");
        s.toggle_bookmark("/c2");
        let (out, _) = outgoing(s, Some(raw), 9000);
        let chs: Vec<Msg> = out.all(M_CHAPTERS).filter_map(Msg::parse).collect();
        let by = |u: &str| chs.iter().find(|c| c.str(C_URL) == u).cloned();
        assert_eq!(
            by("/c3").map(|c| (c.bool(C_READ), c.int(C_VERSION))),
            Some((Some(false), 1))
        );
        assert_eq!(by("/c0").and_then(|c| c.bool(C_BOOKMARK)), Some(true));
        assert_eq!(by("/c2").and_then(|c| c.bool(C_BOOKMARK)), Some(false));
        // /c0 is before the current chapter, so it goes up as read too, as Mihon would show it.
        assert_eq!(by("/c0").and_then(|c| c.bool(C_READ)), Some(true));
    }

    #[test]
    fn categories_read_packed_or_not_and_go_out_one_per_entry() {
        let mut m = new_manga(&series());
        m.0.push((M_CATEGORIES, Val::Varint(2)));
        m.0.push((M_CATEGORIES, Val::Bytes(vec![5, 7]))); // packed, as a Go server writes it
        assert_eq!(m.ints(M_CATEGORIES), [2, 5, 7]);

        let mut list = vec![];
        let (_, raw) = incoming(&mut list, &m, None, &HashMap::new(), false).unwrap();
        let s = &mut list[0];
        assert_eq!(s.categories, [2, 5, 7]);
        assert!(!dirty(s, SyncOptions::default()));
        s.categories = vec![3];
        assert!(dirty(s, SyncOptions::default()));
        let (out, _) = outgoing(s, Some(raw), 1000);
        assert_eq!(out.ints(M_CATEGORIES), [3]);
        assert!(
            out.0
                .iter()
                .all(|(k, v)| *k != M_CATEGORIES || matches!(v, Val::Varint(_))),
            "Mihon's unpacked form"
        );
    }

    #[test]
    fn backups_carry_every_chapter_and_restore_to_the_same_series() {
        let mut s = series();
        s.in_library = true;
        s.added_at = 1234;
        s.categories = vec![2];
        s.progress = Some(Progress {
            chapter_url: "/c1".into(),
            chapter_name: "Ch.1".into(),
            page: 4,
            pages: 9,
            at: 777,
        });
        s.mark(&["/c0".into()], true);
        s.bookmarks.insert("/c3".into());
        s.tracks.push(Track {
            tracker: 2,
            media_id: 30,
            status: 1,
            ..Track::default()
        });
        let m = backup_manga(&s, None);
        let chs: Vec<Msg> = m.all(M_CHAPTERS).filter_map(Msg::parse).collect();
        assert_eq!(chs.len(), 4, "unread chapters too, as Mihon expects");
        let by = |u: &str| chs.iter().find(|c| c.str(C_URL) == u).cloned().unwrap();
        assert_eq!(
            (by("/c0").bool(C_READ), by("/c3").bool(C_READ)),
            (Some(true), Some(false))
        );
        assert_eq!(by("/c1").int(C_PAGE), 4);

        let mut list = vec![];
        incoming(&mut list, &m, None, &HashMap::new(), false).unwrap();
        let back = &list[0];
        assert!(back.in_library);
        assert_eq!((back.added_at, back.categories.clone()), (1234, vec![2]));
        assert_eq!(
            back.progress
                .as_ref()
                .map(|p| (p.chapter_url.as_str(), p.page, p.at)),
            Some(("/c1", 4, 777))
        );
        assert!(back.bookmarks.contains("/c3"));
        assert_eq!(back.tracks.len(), 1);
        assert_eq!(back.chapters.len(), 4);
    }

    #[test]
    fn source_ids_survive_a_backup_and_a_sync() {
        let id = json!({ "id": "66f1" });
        let mut s = series();
        s.in_library = true;
        s.manga["memo"] = id.clone();
        Arc::make_mut(&mut s.chapters)[0]["memo"] = json!({ "c": 1 });
        for m in [backup_manga(&s, None), outgoing(&s, None, 1000).0] {
            // Mihon's field number
            assert_eq!(m.str(112), r#"{"id":"66f1"}"#);
            let mut list = vec![];
            incoming(&mut list, &m, None, &HashMap::new(), false).unwrap();
            assert_eq!(list[0].manga["memo"], id);
        }
        let mut list = vec![];
        incoming(
            &mut list,
            &backup_manga(&s, None),
            None,
            &HashMap::new(),
            false,
        )
        .unwrap();
        assert!(
            list[0]
                .chapters
                .iter()
                .any(|c| c["memo"] == json!({ "c": 1 }))
        );

        let mut wrong = series();
        wrong.manga["memo"] = json!({ "id": "other" });
        let mut list = vec![wrong];
        restore_series(&mut list, &[backup_manga(&s, None)], &HashMap::new());
        assert_eq!(list[0].manga["memo"], id);
        restore_series(&mut list, &[backup_manga(&series(), None)], &HashMap::new());
        assert_eq!(list[0].manga["memo"], id);
    }

    #[test]
    fn dropped_ids_come_back_from_the_phones_copy() {
        let dir = std::env::temp_dir().join(format!("nano-memos-{}", std::process::id()));
        let mut s = series();
        s.manga["memo"] = json!({ "id": "66f1" });
        Raw {
            manga: new_manga(&s),
            chapters: HashMap::new(),
        }
        .save(&dir, &s.source, s.url());
        let mut synced = series();
        synced.sync = Some(Meta::default());
        let mut list = vec![synced, series()];
        restore_memos(&mut list, &dir);
        assert_eq!(list[0].manga["memo"], json!({ "id": "66f1" }));
        assert!(list[1].manga["memo"].is_null(), "never synced");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn restoring_an_old_backup_removes_nothing() {
        // The backup has the series out of the library, in category 1.
        let mut old = series();
        old.categories = vec![1];
        old.progress = Some(Progress {
            chapter_url: "/c3".into(),
            chapter_name: "".into(),
            page: 0,
            pages: 5,
            at: 10,
        });
        let m = backup_manga(&old, None);
        // Here it's in the library, in category 2, read further.
        let mut here = series();
        here.in_library = true;
        here.categories = vec![2];
        here.progress = Some(Progress {
            chapter_url: "/c1".into(),
            chapter_name: "".into(),
            page: 2,
            pages: 5,
            at: 99,
        });
        here.marks.insert("/c0".into(), true);
        here.bookmarks.insert("/c2".into());
        let mut list = vec![here];
        assert_eq!(restore_series(&mut list, &[m], &HashMap::new()), 1);
        assert!(list[0].in_library);
        assert_eq!(list[0].categories, [2, 1]);
        assert_eq!(
            list[0].progress.as_ref().map(|p| p.chapter_url.as_str()),
            Some("/c1"),
            "newer progress kept"
        );
        assert_eq!(
            list[0].marks.get("/c0"),
            Some(&true),
            "read here stays read"
        );
        assert!(list[0].bookmarks.contains("/c2"));
        assert!(
            list[0].sync.is_none(),
            "still unsynced, so it goes up next sync"
        );
    }

    #[test]
    fn custom_covers_stay_device_local_through_sync_and_backup() {
        let mut s = series();
        s.in_library = true;
        let name = "secret-cover-0123456789.png";
        s.custom_cover = Some(name.into());
        let has = |bytes: &[u8]| bytes.windows(name.len()).any(|w| w == name.as_bytes());
        for msg in [backup_manga(&s, None), outgoing(&s, None, 1000).0] {
            assert!(
                !has(&msg.encode()),
                "the local filename must not be transmitted"
            );
        }

        let mut list = vec![s.clone()];
        incoming(
            &mut list,
            &backup_manga(&s, None),
            None,
            &HashMap::new(),
            false,
        )
        .unwrap();
        assert_eq!(list[0].custom_cover.as_deref(), Some(name));

        let mut list = vec![s.clone()];
        restore_series(&mut list, &[backup_manga(&series(), None)], &HashMap::new());
        assert_eq!(
            list[0].custom_cover.as_deref(),
            Some(name),
            "a restore keeps the local cover"
        );
    }

    #[test]
    fn history_only_series_stay_on_the_server() {
        let mut m = new_manga(&series());
        m.set_int(M_FAVORITE, 0);
        let mut h = Msg::default();
        h.set_str(H_URL, "/c1");
        h.set_int(H_READ_AT, 1000);
        m.push(M_HISTORY, &h);
        let mut list = vec![];
        assert!(incoming(&mut list, &m, None, &HashMap::new(), false).is_none());
        assert!(list.is_empty());
        let (ix, _) =
            incoming(&mut list, &m, None, &HashMap::new(), true).expect("a restore keeps history");
        assert!(!list[ix].in_library && list[ix].progress.is_some());
    }
    #[test]
    fn the_old_file_keeps_everything_else_and_takes_our_reads() {
        // The phone's file has /m with /c0 read, another series, and an unknown top-level field.
        let mut c0 = Msg::default();
        c0.set_str(C_URL, "/c0");
        c0.set_int(C_READ, 1);
        let mut c9 = Msg::default();
        c9.set_str(C_URL, "/c9");
        let mut phone = new_manga(&series());
        phone.set_int(M_VERSION, 4);
        phone.push(M_CHAPTERS, &c0);
        phone.push(M_CHAPTERS, &c9);
        let mut other = Msg::default();
        other.set_int(M_SOURCE, 1);
        other.set_str(M_URL, "/other");
        let mut remote = Msg::default();
        remote.push(B_MANGA, &phone);
        remote.push(B_MANGA, &other);
        remote.0.push((105, Val::Bytes(vec![1, 2, 3])));

        let mut list = vec![];
        incoming_from(
            &mut list,
            &phone,
            None,
            &HashMap::new(),
            false,
            true,
            SyncOptions::default(),
        )
        .unwrap();
        let s = &mut list[0];
        assert!(!dirty1(s, SyncOptions::default()), "just came from there");
        s.chapters = series().chapters;
        s.mark(&["/c1".into()], true);
        s.progress = Some(Progress {
            chapter_url: "/c2".into(),
            chapter_name: "Ch.2".into(),
            page: 1,
            pages: 10,
            at: 4000,
        });
        assert!(dirty1(s, SyncOptions::default()));

        let (body, sent) = v1_merge(&list, &remote, 5000);
        assert_eq!(sent.len(), 1);
        assert_eq!(body.all(B_MANGA).count(), 2, "their other series stays");
        assert_eq!(
            body.all(105).next(),
            Some(&[1u8, 2, 3][..]),
            "unknown top-level field stays"
        );
        let mine = body
            .all(B_MANGA)
            .filter_map(Msg::parse)
            .find(|m| m.str(M_URL) == "/m")
            .unwrap();
        let urls: Vec<String> = mine
            .all(M_CHAPTERS)
            .filter_map(Msg::parse)
            .map(|c| c.str(C_URL))
            .collect();
        assert!(
            urls.contains(&"/c0".to_string()) && urls.contains(&"/c9".to_string()),
            "their chapters stay: {urls:?}"
        );
        let c1 = mine
            .all(M_CHAPTERS)
            .filter_map(Msg::parse)
            .find(|c| c.str(C_URL) == "/c1")
            .unwrap();
        assert_eq!(c1.bool(C_READ), Some(true), "read before /c2");
        assert_eq!(mine.all(M_HISTORY).count(), 1);
    }

    #[test]
    fn sync_updates_chapter_page_and_keeps_total_pages() {
        let mut s = series();
        s.set_progress(Progress {
            chapter_url: "/c1".into(),
            chapter_name: "Ch.1".into(),
            page: 11,
            pages: 30,
            at: 100,
        });
        let mut list = vec![s];

        let mut ch1 = Msg::default();
        ch1.set_str(C_URL, "/c1");
        ch1.set_str(C_NAME, "Ch.1");
        ch1.set_int(C_PAGE, 20);
        let mut h = Msg::default();
        h.set_str(H_URL, "/c1");
        h.set_int(H_READ_AT, 200);
        let mut m = new_manga(&series());
        m.push(M_CHAPTERS, &ch1);
        m.push(M_HISTORY, &h);

        incoming(&mut list, &m, None, &HashMap::new(), false).unwrap();
        assert_eq!(
            list[0].chapter_progress.get("/c1"),
            Some(&crate::store::ChapterProgress {
                page: 20,
                pages: 30
            })
        );
    }

    #[test]
    fn sync_unread_clears_stale_chapter_progress() {
        let mut s = series();
        s.set_progress(Progress {
            chapter_url: "/c1".into(),
            chapter_name: "Ch.1".into(),
            page: 11,
            pages: 30,
            at: 100,
        });
        s.marks.insert("/c1".into(), true);
        let mut list = vec![s];

        let mut ch1 = Msg::default();
        ch1.set_str(C_URL, "/c1");
        ch1.set_str(C_NAME, "Ch.1");
        ch1.set_int(C_READ, 0);
        let mut m = new_manga(&series());
        m.push(M_CHAPTERS, &ch1);

        incoming(&mut list, &m, None, &HashMap::new(), false).unwrap();
        assert_eq!(list[0].marks.get("/c1"), None);
        assert!(!list[0].chapter_progress.contains_key("/c1"));
    }

    fn one_chapter(read: bool, bookmark: bool) -> Msg {
        let mut c = Msg::default();
        c.set_str(C_URL, "/c1");
        if read {
            c.set_int(C_READ, 1);
        }
        if bookmark {
            c.set_int(C_BOOKMARK, 1);
        }
        let mut m = new_manga(&series());
        m.push(M_CHAPTERS, &c);
        m
    }

    #[test]
    fn unread_on_another_device_arrives_as_a_missing_flag() {
        for v1 in [false, true] {
            let mut list = vec![series()];
            let (_, raw) = incoming_from(
                &mut list,
                &one_chapter(true, true),
                None,
                &HashMap::new(),
                false,
                v1,
                SyncOptions::default(),
            )
            .unwrap();
            assert_eq!(list[0].marks.get("/c1"), Some(&true));
            incoming_from(
                &mut list,
                &one_chapter(false, false),
                Some(raw),
                &HashMap::new(),
                false,
                v1,
                SyncOptions::default(),
            )
            .unwrap();
            assert_eq!(list[0].marks.get("/c1"), None);
            assert!(!list[0].bookmarks.contains("/c1"));
        }
    }

    #[test]
    fn a_read_the_server_never_had_survives() {
        let mut s = series();
        s.mark(&["/c1".into()], true);
        let mut list = vec![s];
        let (_, raw) = incoming(
            &mut list,
            &one_chapter(false, false),
            None,
            &HashMap::new(),
            false,
        )
        .unwrap();
        incoming(
            &mut list,
            &one_chapter(false, false),
            Some(raw),
            &HashMap::new(),
            false,
        )
        .unwrap();
        assert_eq!(list[0].marks.get("/c1"), Some(&true));
    }

    #[test]
    fn an_unread_taken_from_one_server_copy_goes_on_to_the_other() {
        let mut s = series();
        s.mark(&["/c1".into()], true);
        let old = Snapshot::of(&s);
        s.marks.remove("/c1");
        let mut raw = Raw::default();
        raw.update(&one_chapter(true, false));
        let (out, _) = outgoing_since(&s, Some(&old), Some(raw), 1000);
        let sent = out
            .all(M_CHAPTERS)
            .filter_map(Msg::parse)
            .find(|c| c.str(C_URL) == "/c1");
        assert_eq!(sent.and_then(|c| c.bool(C_READ)), Some(false));
    }

    #[test]
    fn default_category_syncs_as_empty_and_distinguishes_order_zero() {
        let m_default = new_manga(&series());
        let mut list = vec![];
        incoming(&mut list, &m_default, None, &HashMap::new(), false).unwrap();
        assert!(list[0].categories.is_empty());
        assert!(crate::store::in_category(
            &list[0].categories,
            crate::store::DEFAULT_CATEGORY
        ));
        assert!(!crate::store::in_category(&list[0].categories, 0));

        let mut m_order_zero = new_manga(&series());
        m_order_zero.0.push((M_CATEGORIES, Val::Varint(0)));
        let mut list_zero = vec![];
        let (_, raw_zero) =
            incoming(&mut list_zero, &m_order_zero, None, &HashMap::new(), false).unwrap();
        assert_eq!(list_zero[0].categories, [0]);
        assert!(!crate::store::in_category(
            &list_zero[0].categories,
            crate::store::DEFAULT_CATEGORY
        ));
        assert!(crate::store::in_category(&list_zero[0].categories, 0));

        assert!(!dirty(&list_zero[0], SyncOptions::default()));
        list_zero[0].categories.clear();
        assert!(dirty(&list_zero[0], SyncOptions::default()));
        let (out, _) = outgoing(&list_zero[0], Some(raw_zero), 1000);
        assert!(out.ints(M_CATEGORIES).is_empty());
    }

    #[test]
    fn reply_from_parses_category_deletions_and_incoming_clears_read() {
        let mut s = series();
        s.chapters = Arc::new(
            (0..4)
                .rev()
                .map(|i| json!({ "url": format!("/c{i}"), "name": format!("Ch.{i}") }))
                .collect(),
        );
        s.mark(&["/c0".into()], true);
        s.progress = Some(Progress {
            chapter_url: "/c2".into(),
            chapter_name: "Ch.2".into(),
            page: 1,
            pages: 10,
            at: 100,
        });
        assert!(s.read_flags(&s.chapters)[3], "/c0 is read locally");

        // Phone marks /c0 unread.
        let mut c0 = Msg::default();
        c0.set_str(C_URL, "/c0");
        c0.set_int(C_READ, 0);
        let mut m = new_manga(&s);
        m.push(M_CHAPTERS, &c0);
        let mut list = vec![s];
        incoming(&mut list, &m, None, &HashMap::new(), false).unwrap();
        assert_ne!(list[0].marks.get("/c0"), Some(&true));
        let vis = list[0].visible();
        let c0_pos = vis.iter().position(|c| c["url"] == "/c0").unwrap();
        assert!(
            !list[0].read_flags(&vis)[c0_pos],
            "/c0 is marked unread locally"
        );

        let mut del = Msg::default();
        del.set_str(DEL_KIND, "category");
        del.set_str(DEL_KEY, "uid:999");
        let mut del_name = Msg::default();
        del_name.set_str(DEL_KIND, "category");
        del_name.set_str(DEL_KEY, "name:To-Read Ongoing");
        let mut backup = Msg::default();
        backup.push(B_DELETIONS, &del);
        backup.push(B_DELETIONS, &del_name);
        let parsed = reply_from(&backup, 5, false);
        assert_eq!(parsed.deleted_category_uids, vec![999]);
        assert_eq!(
            parsed.deleted_category_names,
            vec!["To-Read Ongoing".to_string()]
        );
    }

    #[test]
    fn unmatched_deleted_category_keys_returns_only_still_present_deleted_uids() {
        let categories = vec![
            crate::store::Category {
                name: "Keeping Up".into(),
                order: 0,
                flags: 4,
                uid: 100,
                version: 14,
                modified: 1,
            },
            crate::store::Category {
                name: "To-Read Ongoing".into(),
                order: 6,
                flags: 28,
                uid: 11399073268519161,
                version: 0,
                modified: 1,
            },
            crate::store::Category {
                name: "To-Read Ongoing".into(),
                order: 7,
                flags: 28,
                uid: 11399073268519161,
                version: 0,
                modified: 1,
            },
        ];
        // UID 999 was already removed by the server; 11399073268519161 came back live under a name: key.
        let keys = unmatched_deleted_category_keys(&categories, &[999, 11399073268519161]);
        assert_eq!(keys, vec!["name:To-Read Ongoing".to_string()]);
    }

    #[test]
    fn sync_outgoing_always_includes_categories_when_manga_or_categories_change() {
        let mut store = Store::load(std::env::temp_dir().join("nano-no-such-sync-cats.json"));
        let cats = vec![
            crate::store::Category {
                name: "Reading".into(),
                order: 0,
                flags: 0,
                uid: 101,
                version: 1,
                modified: 1,
            },
            crate::store::Category {
                name: "Done".into(),
                order: 1,
                flags: 0,
                uid: 102,
                version: 1,
                modified: 1,
            },
        ];
        store.take_categories(cats, false);
        let mut s = series();
        s.in_library = true;
        s.categories = vec![0];
        s.sync = Some(Meta {
            sent: Snapshot::of(&s),
        });
        s.categories = vec![1]; // moved between categories without editing any category itself
        store.push_series_for_test(s);

        assert!(!store.categories_changed());
        assert!(store.sync_dirty(SyncOptions::default()));
        let (body, sent, deleted_uids, deleted_names, _) =
            store.sync_outgoing(false, SyncOptions::default());
        assert_eq!(sent.len(), 1);
        assert!(deleted_uids.is_empty());
        assert!(deleted_names.is_empty());
        let sent_cats: Vec<Msg> = body.all(B_CATEGORIES).filter_map(Msg::parse).collect();
        assert_eq!(
            sent_cats.len(),
            2,
            "must include live categories so server maps order ints to UIDs"
        );
        assert_eq!(sent_cats[0].int(CAT_MODIFIED), 1);

        // Reorder and delete a category: versions bump and deleted UID queues for X-Sync-Deleted-Categories.
        assert!(!store.reorder_category_orders(1, 0).is_empty());
        store.drop_category(1);
        let cat_gen = store.categories_gen();
        let (body2, _, deleted2, names2, gen2) = store.sync_outgoing(false, SyncOptions::default());
        assert_eq!(gen2, cat_gen);
        assert_eq!(deleted2, vec![101]);
        assert!(names2.is_empty());
        let cats2: Vec<Msg> = body2.all(B_CATEGORIES).filter_map(Msg::parse).collect();
        assert_eq!(cats2.len(), 1);
        assert_eq!(
            (
                cats2[0].str(CAT_NAME),
                cats2[0].int(CAT_ORDER),
                cats2[0].int(CAT_VERSION)
            ),
            ("Done".into(), 0, 2)
        );
        assert!(cats2[0].int(CAT_MODIFIED) > 0);
        store.ack_categories_synced(gen2, &deleted2, &names2);
        assert!(store.pending_deleted_category_uids().is_empty());
        assert!(!store.categories_changed());
    }

    #[test]
    fn a_category_made_here_is_stamped_and_its_series_go_up_again() {
        let dir = std::env::temp_dir().join(format!("nano-stamp-category-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Already uploaded without a stamp, so the phone dropped it
        let cats = vec![crate::store::Category {
            name: "Reading".into(),
            order: 1,
            flags: 0,
            uid: 101,
            version: 1,
            modified: 0,
        }];
        let mut s = series();
        s.in_library = true;
        s.categories = vec![1];
        s.sync = Some(Meta {
            sent: Snapshot::of(&s),
        });
        std::fs::write(
            dir.join("library.json"),
            json!({ "series": [s], "categories": cats }).to_string(),
        )
        .unwrap();
        let mut store = Store::load(dir.join("library.json"));
        let mut server = new_manga(&s);
        server.set_int(M_VERSION, 5);
        Raw {
            manga: server,
            ..Default::default()
        }
        .save(&store.sync_dir(), &s.source, s.url());

        let phone_synced = now_ms() - 60_000;
        assert!(store.sync_dirty(SyncOptions::default()));
        let (body, _, _, _, _) = store.sync_outgoing(false, SyncOptions::default());
        let cat = Msg::parse(body.all(B_CATEGORIES).next().unwrap()).unwrap();
        // TachiyomiSY only adds a category newer than its last sync
        assert!(cat.int(CAT_MODIFIED) * 1000 > phone_synced);
        assert_eq!(cat.int(CAT_VERSION), 2);
        let manga = Msg::parse(body.all(B_MANGA).next().unwrap()).unwrap();
        assert_eq!(
            (manga.ints(M_CATEGORIES), manga.int(M_VERSION)),
            (vec![1], 6)
        );

        store.take_categories(reply_from(&body, 1, false).categories, false);
        assert_eq!(
            store.categories()[0].modified,
            cat.int(CAT_MODIFIED),
            "kept, so it isn't stamped twice"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_config_defaults_all_sync_options_enabled() {
        let cfg: Config =
            serde_json::from_str(r#"{"host":"http://h","key":"k","cursor":4}"#).unwrap();
        assert_eq!(cfg.options, SyncOptions::default());
        assert!(cfg.options.can_sync());
        assert!(cfg.options.sync_chapters());
        assert!(cfg.options.sync_tracking());
        assert!(cfg.options.sync_history());
    }

    #[test]
    fn excluding_categories_skips_category_upload_and_incoming_changes() {
        let mut store = Store::load(std::env::temp_dir().join("nano-no-such-sync-excl-cats.json"));
        let cats = vec![crate::store::Category {
            name: "Reading".into(),
            order: 0,
            flags: 0,
            uid: 101,
            version: 1,
            modified: 1,
        }];
        store.take_categories(cats, false);
        let mut s = series();
        s.in_library = true;
        s.categories = vec![0];
        s.sync = Some(Meta {
            sent: Snapshot::of(&s),
        });
        s.categories = vec![];
        store.push_series_for_test(s);
        store.drop_category(0);

        let no_cats = SyncOptions {
            categories: false,
            ..SyncOptions::default()
        };
        assert!(
            !store.sync_dirty(no_cats),
            "only categories and series categories changed"
        );

        // Even when another series change causes an upload, M_CATEGORIES, B_CATEGORIES, and deleted_uids stay excluded.
        let mut s2 = series();
        s2.manga = json!({ "url": "/m2", "title": "M2" });
        s2.in_library = true;
        s2.categories = vec![0];
        store.push_series_for_test(s2);

        let (body, sent, deleted_uids, _, _) = store.sync_outgoing(false, no_cats);
        assert_eq!(sent.len(), 1);
        assert!(deleted_uids.is_empty());
        assert_eq!(body.all(B_CATEGORIES).count(), 0);
        let uploaded_m = body.all(B_MANGA).filter_map(Msg::parse).next().unwrap();
        assert!(
            uploaded_m.ints(M_CATEGORIES).is_empty(),
            "M_CATEGORIES must be stripped when categories excluded"
        );
        // Snapshot for excluded categories still reflects prior state (empty), so re-enabling uploads s2's category.
        assert!(sent[0].snapshot.categories.is_empty());

        // Incoming categories and M_CATEGORIES must not overwrite local state when excluded.
        let mut srv_m = new_manga(&series());
        srv_m.0.push((M_CATEGORIES, Val::Varint(9)));
        let mut list = vec![series()];
        list[0].categories = vec![3];
        incoming_from(
            &mut list,
            &srv_m,
            None,
            &HashMap::new(),
            false,
            false,
            no_cats,
        )
        .unwrap();
        assert_eq!(list[0].categories, vec![3]);

        // Re-enabling categories still sees local category edits as dirty.
        let (re_body, _, re_del, _, _) = store.sync_outgoing(false, SyncOptions::default());
        assert_eq!(re_del, vec![101]);
        assert!(re_body.all(B_MANGA).count() >= 1);
    }

    #[test]
    fn excluding_chapters_tracking_or_history_is_bidirectional_and_resumes_cleanly() {
        // 1) Chapters off, History on: page progress & marks/bookmarks stay local and unoverwritten; history still syncs.
        let ch_off = SyncOptions {
            chapters: false,
            ..SyncOptions::default()
        };
        let mut s = series();
        s.in_library = true;
        s.progress = Some(Progress {
            chapter_url: "/c1".into(),
            chapter_name: "Ch.1".into(),
            page: 2,
            pages: 10,
            at: 100,
        });
        s.sync = Some(Meta {
            sent: Snapshot::of(&s),
        });

        // Local mark & bookmark alone should not dirty sync when chapters=false.
        s.mark(&["/c0".into()], true);
        s.bookmarks.insert("/c0".into());
        assert!(!dirty(&s, ch_off));

        // Advancing history updates M_HISTORY without emitting M_CHAPTERS.
        s.progress = Some(Progress {
            chapter_url: "/c1".into(),
            chapter_name: "Ch.1".into(),
            page: 7,
            pages: 10,
            at: 500,
        });
        assert!(dirty(&s, ch_off));
        let (out, _) =
            outgoing_since_with(&s, s.sync.as_ref().map(|m| &m.sent), None, 600_000, ch_off);
        assert_eq!(out.all(M_CHAPTERS).count(), 0);
        assert_eq!(out.all(M_HISTORY).count(), 1);
        let merged_snap = Snapshot::of(&s).merge_enabled(s.sync.as_ref().map(|m| &m.sent), ch_off);
        assert_eq!(merged_snap.progress, Some(("/c1".into(), 2, 500)));
        s.sync = Some(Meta { sent: merged_snap });
        assert!(!dirty(&s, ch_off), "history-only sync must not loop dirty");
        assert!(
            dirty(&s, SyncOptions::default()),
            "re-enabling chapters detects marks, bookmarks, and page 2->7"
        );

        // Incoming chapters/tracking/history respect their respective exclusion flags.
        let mut srv_c = Msg::default();
        srv_c.set_str(C_URL, "/c2");
        srv_c.set_int(C_READ, 1);
        srv_c.set_int(C_BOOKMARK, 1);
        let mut srv_t = Msg::default();
        srv_t.set_int(T_SYNC_ID, 1);
        srv_t.set_int(T_MEDIA_ID, 42);
        let mut srv_h = Msg::default();
        srv_h.set_str(H_URL, "/c2");
        srv_h.set_int(H_READ_AT, 999);
        let mut srv_m = new_manga(&series());
        srv_m.push(M_CHAPTERS, &srv_c);
        srv_m.push(M_TRACKING, &srv_t);
        srv_m.push(M_HISTORY, &srv_h);

        let mut list = vec![series()];
        list[0].in_library = true;
        incoming_from(
            &mut list,
            &srv_m,
            None,
            &HashMap::new(),
            false,
            false,
            ch_off,
        )
        .unwrap();
        assert_ne!(list[0].marks.get("/c2"), Some(&true));
        assert!(!list[0].bookmarks.contains("/c2"));
        assert_eq!(list[0].tracks.len(), 1);
        assert_eq!(
            list[0].progress.as_ref().map(|p| p.chapter_url.as_str()),
            Some("/c2")
        );

        let tr_off = SyncOptions {
            tracking: false,
            history: false,
            ..SyncOptions::default()
        };
        let mut list2 = vec![series()];
        list2[0].in_library = true;
        incoming_from(
            &mut list2,
            &srv_m,
            None,
            &HashMap::new(),
            false,
            false,
            tr_off,
        )
        .unwrap();
        assert_eq!(list2[0].marks.get("/c2"), Some(&true));
        assert!(list2[0].tracks.is_empty());
        assert!(list2[0].progress.is_none());

        // Chapters on, History off: page updates push C_PAGE without M_HISTORY and do not loop dirty.
        let hist_off = SyncOptions {
            history: false,
            ..SyncOptions::default()
        };
        let mut s_hist = series();
        s_hist.in_library = true;
        s_hist.progress = Some(Progress {
            chapter_url: "/c1".into(),
            chapter_name: "Ch.1".into(),
            page: 2,
            pages: 10,
            at: 100,
        });
        s_hist.sync = Some(Meta {
            sent: Snapshot::of(&s_hist),
        });
        s_hist.progress = Some(Progress {
            chapter_url: "/c1".into(),
            chapter_name: "Ch.1".into(),
            page: 6,
            pages: 10,
            at: 200,
        });
        assert!(dirty(&s_hist, hist_off));
        let (out_h, _) = outgoing_since_with(
            &s_hist,
            s_hist.sync.as_ref().map(|m| &m.sent),
            None,
            300_000,
            hist_off,
        );
        assert_eq!(out_h.all(M_HISTORY).count(), 0);
        assert_eq!(
            out_h
                .all(M_CHAPTERS)
                .filter_map(Msg::parse)
                .find(|c| c.str(C_URL) == "/c1")
                .map(|c| c.int(C_PAGE)),
            Some(6)
        );
        let snap_h =
            Snapshot::of(&s_hist).merge_enabled(s_hist.sync.as_ref().map(|m| &m.sent), hist_off);
        assert_eq!(snap_h.progress, Some(("/c1".into(), 6, 100)));
        s_hist.sync = Some(Meta { sent: snap_h });
        assert!(!dirty(&s_hist, hist_off));
        assert!(
            dirty(&s_hist, SyncOptions::default()),
            "re-enabling history sends at 200"
        );
    }

    #[test]
    fn excluding_library_entries_disables_manga_sync_while_keeping_categories() {
        let mut store = Store::load(std::env::temp_dir().join("nano-no-such-sync-excl-lib.json"));
        let mut s = series();
        s.in_library = true;
        store.push_series_for_test(s);

        let cats_only = SyncOptions {
            library_entries: false,
            ..SyncOptions::default()
        };
        assert!(cats_only.can_sync());
        assert!(!cats_only.sync_chapters());
        assert!(!cats_only.sync_tracking());
        assert!(!cats_only.sync_history());
        assert!(
            !store.sync_dirty(cats_only),
            "library changes alone do not dirty when library_entries is off"
        );

        store.take_categories(
            vec![crate::store::Category {
                name: "Reading".into(),
                order: 0,
                flags: 0,
                uid: 101,
                version: 1,
                modified: 1,
            }],
            false,
        );
        store.drop_category(0);
        assert!(
            store.sync_dirty(cats_only),
            "category deletions still dirty when categories is enabled"
        );

        let (body, sent, deleted_uids, deleted_names, _) = store.sync_outgoing(false, cats_only);
        assert!(sent.is_empty());
        assert_eq!(body.all(B_MANGA).count(), 0);
        assert_eq!(deleted_uids, vec![101]);
        assert!(deleted_names.is_empty());

        // Deleting a uid=0 category exposes its exact name in deleted_names and keeps sync_dirty true.
        store.take_categories(
            vec![crate::store::Category {
                name: "To-Read Ongoing".into(),
                order: 1,
                flags: 0,
                uid: 0,
                version: 0,
                modified: 1,
            }],
            false,
        );
        store.drop_category(1);
        assert!(store.sync_dirty(cats_only));
        let (_, _, _, zero_names, _) = store.sync_outgoing(false, cats_only);
        assert_eq!(zero_names, vec!["To-Read Ongoing".to_string()]);

        let none = SyncOptions {
            library_entries: false,
            categories: false,
            ..SyncOptions::default()
        };
        assert!(!none.can_sync());
        assert!(!store.sync_dirty(none));
    }

    #[test]
    fn v1_merge_preserves_remote_data_for_excluded_types() {
        let mut c0 = Msg::default();
        c0.set_str(C_URL, "/c0");
        c0.set_int(C_READ, 1);
        let mut h = Msg::default();
        h.set_str(H_URL, "/c0");
        h.set_int(H_READ_AT, 1000);
        let mut phone = new_manga(&series());
        phone.push(M_CHAPTERS, &c0);
        phone.push(M_HISTORY, &h);
        let mut remote = Msg::default();
        remote.push(B_MANGA, &phone);

        let opts = SyncOptions {
            chapters: false,
            history: false,
            ..SyncOptions::default()
        };
        let mut s = series();
        s.in_library = true;
        s.sync1 = Some(Meta {
            sent: Snapshot::of(&s),
        });
        s.mark(&["/c1".into()], true);
        s.progress = Some(Progress {
            chapter_url: "/c2".into(),
            chapter_name: "Ch.2".into(),
            page: 3,
            pages: 9,
            at: 5000,
        });
        assert!(!dirty1(&s, opts));

        let (merged, sent) = v1_merge_with(&[s], &remote, 6000, opts);
        assert!(sent.is_empty());
        let mine = merged.all(B_MANGA).filter_map(Msg::parse).next().unwrap();
        let ch_urls: Vec<String> = mine
            .all(M_CHAPTERS)
            .filter_map(Msg::parse)
            .map(|c| c.str(C_URL))
            .collect();
        assert_eq!(ch_urls, vec!["/c0"]);
        let h_urls: Vec<String> = mine
            .all(M_HISTORY)
            .filter_map(Msg::parse)
            .map(|h| h.str(H_URL))
            .collect();
        assert_eq!(h_urls, vec!["/c0"]);
    }

    #[test]
    fn sync_summary_and_event_payload_format_cleanly() {
        assert_eq!(
            format_sync_summary(&SyncSummary::default()),
            "Synced · Already up to date"
        );
        assert_eq!(
            format_sync_summary(&SyncSummary {
                pulled: 3,
                uploaded: 2,
                deleted_cats: 1
            }),
            "Synced · 3 updated, 2 uploaded, 1 category removed"
        );
        assert_eq!(
            format_sync_summary(&SyncSummary {
                pulled: 0,
                uploaded: 1,
                deleted_cats: 2
            }),
            "Synced · 1 uploaded, 2 categories removed"
        );

        let mut cfg = Config::default();
        cfg.device_id = "nano-test".into();
        let bytes = sync_event_payload(&cfg, "SYNC_SUCCESS", "  done syncing  ");
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["event"], "SYNC_SUCCESS");
        assert_eq!(body["device_id"], "nano-test");
        assert_eq!(body["device_name"], "Nano-Tail");
        assert_eq!(body["message"], "done syncing");
    }

    #[test]
    fn a_library_id_the_server_dropped_is_put_back() {
        let mut track = Msg::default();
        track.set_int(T_SYNC_ID, 1);
        let mut manga = Msg::default();
        manga.push(M_TRACKING, &track);
        let mut body = Msg::default();
        body.push(B_MANGA, &manga);
        assert!(fill_library_ids(&mut body));
        let manga = Msg::parse(body.all(B_MANGA).next().unwrap()).unwrap();
        let track = Msg::parse(manga.all(M_TRACKING).next().unwrap()).unwrap();
        assert_eq!(track.get(T_LIBRARY_ID), Some(&Val::Varint(0)));
        assert!(!fill_library_ids(&mut body));
    }

    #[test]
    fn a_full_upload_sends_the_series_the_server_may_have_lost_as_it_had_them() {
        let dir = std::env::temp_dir().join(format!("nano-full-upload-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut s = series();
        s.in_library = true;
        s.progress = Some(Progress {
            chapter_url: "/c1".into(),
            chapter_name: "Ch.1".into(),
            page: 2,
            pages: 9,
            at: 5000,
        });
        s.sync = Some(Meta {
            sent: Snapshot::of(&s),
        });
        // The server's copy
        let mut raw = Raw {
            manga: new_manga(&s),
            chapters: HashMap::new(),
        };
        raw.manga.set_int(M_VERSION, 4);
        for (url, read) in [("/c0", true), ("/c1", false)] {
            let mut c = new_chapter(&json!({ "url": url, "name": url }), 0);
            c.set_int(C_VERSION, 3);
            c.set_int(C_READ, read as i64);
            raw.chapters.insert(url.into(), c);
        }
        raw.save(&dir.join("sync"), &s.source, s.url());
        std::fs::write(
            dir.join("library.json"),
            json!({ "series": [s] }).to_string(),
        )
        .unwrap();
        let store = Store::load(dir.join("library.json"));
        let opts = SyncOptions::default();

        let (delta_body, delta_sent, _, _, _) = store.sync_outgoing(false, opts);
        assert!(delta_sent.is_empty());
        assert_eq!(
            delta_body.all(B_MANGA).count(),
            0,
            "nothing changed, so a normal sync sends nothing"
        );

        let (full_body, full_sent, _, _, _) = store.sync_outgoing(true, opts);
        assert!(
            full_sent.is_empty(),
            "what was already marked as sent stays that way"
        );
        let manga = Msg::parse(full_body.all(B_MANGA).next().unwrap()).unwrap();
        assert_eq!(manga.int(M_VERSION), 4);
        let chapters: Vec<(String, i64)> = manga
            .all(M_CHAPTERS)
            .filter_map(Msg::parse)
            .map(|c| (c.str(C_URL), c.int(C_VERSION)))
            .collect();
        assert_eq!(chapters.len(), 2);
        assert!(
            chapters.iter().all(|(_, v)| *v == 3),
            "at their own versions, so a server that has them newer keeps its own"
        );
        let history = Msg::parse(manga.all(M_HISTORY).next().unwrap()).unwrap();
        assert_eq!(
            (history.str(H_URL), history.int(H_READ_AT)),
            ("/c1".to_string(), 5000)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn snapshot_request_cursor_forces_full_pull_on_manual_or_empty_library() {
        assert_eq!(snapshot_request_cursor(42, false, false), (42, false, true));
        assert_eq!(snapshot_request_cursor(42, true, false), (0, false, true));
        assert_eq!(snapshot_request_cursor(42, false, true), (0, true, false));
        assert_eq!(snapshot_request_cursor(0, false, true), (0, true, false));
    }

    #[test]
    fn reapplying_unchanged_snapshot_reports_zero_changes_and_applies_new_reads() {
        let dir = std::env::temp_dir().join(format!("nano-sync-apply-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sync_dir = dir.join("sync");
        let opts = SyncOptions::default();

        let mut list = vec![];
        let mut sources = HashMap::new();
        sources.insert("7537715367149829912".to_string(), "Comix".to_string());

        let mut remote = series();
        remote.in_library = true;
        remote.mark(&["/c0".into()], true);
        let msg1 = outgoing(&remote, None, 1000).0;

        assert!(apply_series_reply(
            &mut list, &msg1, &sync_dir, &sources, false, opts
        ));
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].marks.get("/c0"), Some(&true));

        // Re-applying identical state reports false (no new changes), even on manual cursor=0 pull.
        assert!(!apply_series_reply(
            &mut list, &msg1, &sync_dir, &sources, false, opts
        ));

        // Removing the raw file still recreates it without inflating changed count.
        let raw_path = Raw::path(&sync_dir, &remote.source, remote.url());
        std::fs::remove_file(&raw_path).unwrap();
        assert!(!apply_series_reply(
            &mut list, &msg1, &sync_dir, &sources, false, opts
        ));
        assert!(raw_path.exists());

        // A new read on another chapter reports true and applies locally.
        remote.mark(&["/c1".into()], true);
        let msg2 = outgoing(&remote, None, 2000).0;
        assert!(apply_series_reply(
            &mut list, &msg2, &sync_dir, &sources, false, opts
        ));
        assert_eq!(list[0].marks.get("/c1"), Some(&true));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
