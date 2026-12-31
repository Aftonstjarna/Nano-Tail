//! The library on disk as SQLite, in typed tables. Only what extensions hand us stays opaque, as text: a series' manga details and chapter list.
//!
//! A field added to `Data`, `Series` or anything inside them has to be added here as well, or it is lost on restart.
//! The round trip test builds every struct without `..Default::default()`, so a new field stops it compiling until it is filled in, and then it fails until it is saved.

use super::{
    Category, ChapterProgress, CustomSeriesInfo, Data, PageBookmark, Progress, Series, Track,
};
use crate::downloads::Format;
use crate::extensions::Repo;
use crate::sync::{Meta, Snapshot};
use crate::track::Login;
use rusqlite::types::Value as Sql;
use rusqlite::{Connection, Transaction, params};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;

type Res<T> = Result<T, Box<dyn std::error::Error>>;
type Chapters = Arc<Vec<Value>>;

/// The first layout, which is what `SCHEMA` creates for a new file.
const FIRST: i64 = 2;

const MIGRATIONS: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS chapter_progress (key TEXT NOT NULL REFERENCES series(key) ON DELETE CASCADE, chapter TEXT NOT NULL, page INTEGER NOT NULL, pages INTEGER NOT NULL, PRIMARY KEY (key, chapter)) WITHOUT ROWID;
     INSERT OR IGNORE INTO chapter_progress(key, chapter, page, pages)
     SELECT s.key, s.read_url, s.read_page, s.read_pages FROM series s
     WHERE s.read_url IS NOT NULL AND s.read_page IS NOT NULL AND s.read_pages IS NOT NULL AND s.read_pages > 0
       AND NOT EXISTS (SELECT 1 FROM marks m WHERE m.key = s.key AND m.kind = 0 AND m.chapter = s.read_url AND m.read = 0);",
    "ALTER TABLE trackers ADD COLUMN score_format TEXT NOT NULL DEFAULT '';",
    "ALTER TABLE series ADD COLUMN reading_mode TEXT NOT NULL DEFAULT '';",
    "ALTER TABLE series ADD COLUMN custom_info TEXT NOT NULL DEFAULT '';",
    "ALTER TABLE categories ADD COLUMN modified INTEGER NOT NULL DEFAULT 0;",
    "ALTER TABLE series ADD COLUMN reader_zoom REAL;",
    "ALTER TABLE series ADD COLUMN auto_download INTEGER;",
    "ALTER TABLE series ADD COLUMN custom_cover TEXT;",
    "CREATE TABLE IF NOT EXISTS page_bookmarks (key TEXT NOT NULL REFERENCES series(key) ON DELETE CASCADE, chapter TEXT NOT NULL, page INTEGER NOT NULL, name TEXT NOT NULL, at INTEGER NOT NULL, pos INTEGER NOT NULL, PRIMARY KEY (key, chapter, page)) WITHOUT ROWID;",
    "ALTER TABLE page_bookmarks ADD COLUMN top REAL NOT NULL DEFAULT 0;",
];

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value);
CREATE TABLE IF NOT EXISTS setting_items (key TEXT NOT NULL, sub TEXT NOT NULL, pos INTEGER NOT NULL, value, PRIMARY KEY (key, sub, pos)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS fonts (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS repos (pos INTEGER PRIMARY KEY, url TEXT NOT NULL, name TEXT NOT NULL, key TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS categories (pos INTEGER PRIMARY KEY, name TEXT NOT NULL, sort INTEGER NOT NULL, flags INTEGER NOT NULL, uid INTEGER NOT NULL, version INTEGER NOT NULL, modified INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS trackers (tracker INTEGER PRIMARY KEY, access TEXT NOT NULL, refresh TEXT NOT NULL, expires INTEGER NOT NULL, user TEXT NOT NULL, user_id INTEGER NOT NULL, score_format TEXT NOT NULL DEFAULT '');
CREATE TABLE IF NOT EXISTS series (
    key TEXT PRIMARY KEY, pos INTEGER NOT NULL, source TEXT NOT NULL, source_name TEXT NOT NULL, manga TEXT NOT NULL,
    in_library INTEGER NOT NULL, added_at INTEGER NOT NULL, scanlators_chosen INTEGER NOT NULL, independent_chapters INTEGER NOT NULL,
    history_cleared_at INTEGER NOT NULL, read_url TEXT, read_name TEXT, read_page INTEGER, read_pages INTEGER, read_at INTEGER, reading_mode TEXT NOT NULL DEFAULT '', custom_info TEXT NOT NULL DEFAULT '', reader_zoom REAL, auto_download INTEGER, custom_cover TEXT);
CREATE INDEX IF NOT EXISTS series_pos ON series(pos);
CREATE TABLE IF NOT EXISTS chapters (key TEXT PRIMARY KEY REFERENCES series(key) ON DELETE CASCADE, list TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS hidden_scanlators (key TEXT NOT NULL REFERENCES series(key) ON DELETE CASCADE, pos INTEGER NOT NULL, name TEXT NOT NULL, PRIMARY KEY (key, pos)) WITHOUT ROWID;
-- kind 0 is the series itself, 1 and 2 what the two sync files last saw, so the tables below hold all three.
CREATE TABLE IF NOT EXISTS sent (key TEXT NOT NULL REFERENCES series(key) ON DELETE CASCADE, kind INTEGER NOT NULL, in_library INTEGER NOT NULL, read_url TEXT, read_page INTEGER, read_at INTEGER, PRIMARY KEY (key, kind)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS marks (key TEXT NOT NULL REFERENCES series(key) ON DELETE CASCADE, kind INTEGER NOT NULL, chapter TEXT NOT NULL, read INTEGER NOT NULL, PRIMARY KEY (key, kind, chapter)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS bookmarks (key TEXT NOT NULL REFERENCES series(key) ON DELETE CASCADE, kind INTEGER NOT NULL, chapter TEXT NOT NULL, PRIMARY KEY (key, kind, chapter)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS page_bookmarks (key TEXT NOT NULL REFERENCES series(key) ON DELETE CASCADE, chapter TEXT NOT NULL, page INTEGER NOT NULL, name TEXT NOT NULL, at INTEGER NOT NULL, pos INTEGER NOT NULL, top REAL NOT NULL DEFAULT 0, PRIMARY KEY (key, chapter, page)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS chapter_progress (key TEXT NOT NULL REFERENCES series(key) ON DELETE CASCADE, chapter TEXT NOT NULL, page INTEGER NOT NULL, pages INTEGER NOT NULL, PRIMARY KEY (key, chapter)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS series_categories (key TEXT NOT NULL REFERENCES series(key) ON DELETE CASCADE, kind INTEGER NOT NULL, pos INTEGER NOT NULL, category INTEGER NOT NULL, PRIMARY KEY (key, kind, pos)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS tracks (
    key TEXT NOT NULL REFERENCES series(key) ON DELETE CASCADE, kind INTEGER NOT NULL, pos INTEGER NOT NULL, tracker INTEGER NOT NULL, library_id INTEGER NOT NULL,
    media_id INTEGER NOT NULL, url TEXT NOT NULL, title TEXT NOT NULL, last_read REAL NOT NULL, total INTEGER NOT NULL, score REAL NOT NULL, status INTEGER NOT NULL,
    started INTEGER NOT NULL, finished INTEGER NOT NULL, private INTEGER NOT NULL, PRIMARY KEY (key, kind, pos)) WITHOUT ROWID;
";

/// What a series row looks like on disk, so a save can skip what hasn't changed.
struct Saved {
    pos: usize,
    body: u64,
    chapters: Chapters,
}

pub struct Db {
    path: PathBuf,
    conn: Option<Connection>,
    series: HashMap<String, Saved>,
    groups: HashMap<&'static str, u64>,
}

fn hash(s: &str) -> u64 {
    let mut h = DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

/// A row key per series, counting repeats so two with the same source and url, or none, both survive.
fn keys(series: &[Series]) -> Vec<String> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    series
        .iter()
        .map(|s| {
            let base = format!("{}\u{1}{}", s.source, s.url());
            let n = seen.entry(base.clone()).or_insert(0);
            *n += 1;
            if *n == 1 {
                base
            } else {
                format!("{base}\u{1}{n}")
            }
        })
        .collect()
}

/// Copies the library to `to` as a consistent snapshot, replacing the last one only once the new one checks out.
pub fn backup(from: &Path, to: &Path) -> Res<()> {
    let tmp = to.with_extension("bak.new");
    let _ = std::fs::remove_file(&tmp);
    Connection::open(from)?.execute("VACUUM INTO ?1", params![tmp.to_string_lossy()])?;
    let verdict: String =
        Connection::open(&tmp)?.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
    if verdict != "ok" {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("the copy failed its check: {verdict}").into());
    }
    let _ = std::fs::remove_file(to);
    std::fs::rename(&tmp, to)?;
    Ok(())
}

fn flag(v: bool) -> Sql {
    Sql::Integer(v as i64)
}

fn int(v: i64) -> Sql {
    Sql::Integer(v)
}

fn text(v: &str) -> Sql {
    Sql::Text(v.into())
}

fn parse_rect(v: &str) -> Option<[f32; 4]> {
    let mut parts = v.split(',').map(|p| p.trim().parse::<f32>().ok());
    let rect = [
        parts.next()??,
        parts.next()??,
        parts.next()??,
        parts.next()??,
    ];
    (rect[2] > 0. && rect[3] > 0.).then_some(rect)
}

/// What `Data` keeps outside the series, as rows. The lists and maps are rows of `setting_items`, a map's empty entries marked by position -1.
#[derive(Debug, Default)]
struct Settings {
    scalars: Vec<(&'static str, Sql)>,
    items: Vec<(&'static str, String, i64, Sql)>,
    fonts: Vec<(String, String)>,
}

fn invert_str(i: crate::store::TapInvert) -> &'static str {
    match i {
        crate::store::TapInvert::None => "none",
        crate::store::TapInvert::Horizontal => "horizontal",
        crate::store::TapInvert::Vertical => "vertical",
        crate::store::TapInvert::Both => "both",
    }
}

fn invert_from(s: &str) -> crate::store::TapInvert {
    match s {
        "horizontal" => crate::store::TapInvert::Horizontal,
        "vertical" => crate::store::TapInvert::Vertical,
        "both" => crate::store::TapInvert::Both,
        _ => crate::store::TapInvert::None,
    }
}

fn format_name(f: Format) -> &'static str {
    match f {
        Format::Pages => "pages",
        Format::Cbz => "cbz",
    }
}

fn sort_name(s: crate::store::LibrarySort) -> &'static str {
    match s {
        crate::store::LibrarySort::LastRead => "last_read",
        crate::store::LibrarySort::LatestChapter => "latest_chapter",
        crate::store::LibrarySort::MostNew => "most_new",
        crate::store::LibrarySort::UnreadChapters => "unread_chapters",
        crate::store::LibrarySort::Title => "title",
        crate::store::LibrarySort::TotalChapters => "total_chapters",
        crate::store::LibrarySort::LastUpdate => "last_update",
        crate::store::LibrarySort::DateAdded => "date_added",
        crate::store::LibrarySort::TrackerScore => "tracker_score",
        crate::store::LibrarySort::Random => "random",
    }
}

fn sort_from(s: &str) -> crate::store::LibrarySort {
    match s {
        "latest_chapter" => crate::store::LibrarySort::LatestChapter,
        "most_new" => crate::store::LibrarySort::MostNew,
        "unread_chapters" => crate::store::LibrarySort::UnreadChapters,
        "title" => crate::store::LibrarySort::Title,
        "total_chapters" => crate::store::LibrarySort::TotalChapters,
        "last_update" => crate::store::LibrarySort::LastUpdate,
        "date_added" => crate::store::LibrarySort::DateAdded,
        "tracker_score" => crate::store::LibrarySort::TrackerScore,
        "random" => crate::store::LibrarySort::Random,
        _ => crate::store::LibrarySort::LastRead,
    }
}

/// Parses a per-category sort value, like `"latest_chapter:false"`.
fn category_sort_from(s: &str) -> Option<(crate::store::LibrarySort, bool)> {
    let (name, asc) = s.split_once(':')?;
    Some((sort_from(name), asc == "true"))
}

fn group_name(g: crate::store::LibraryGroup) -> &'static str {
    match g {
        crate::store::LibraryGroup::Default => "default",
        crate::store::LibraryGroup::Source => "source",
        crate::store::LibraryGroup::Tag => "tag",
        crate::store::LibraryGroup::Status => "status",
        crate::store::LibraryGroup::TrackStatus => "track_status",
        crate::store::LibraryGroup::Ungrouped => "ungrouped",
    }
}

fn group_from(s: &str) -> crate::store::LibraryGroup {
    match s {
        "source" => crate::store::LibraryGroup::Source,
        "tag" => crate::store::LibraryGroup::Tag,
        "status" => crate::store::LibraryGroup::Status,
        "track_status" => crate::store::LibraryGroup::TrackStatus,
        "ungrouped" => crate::store::LibraryGroup::Ungrouped,
        _ => crate::store::LibraryGroup::Default,
    }
}

fn display_mode_name(m: crate::store::LibraryDisplayMode) -> &'static str {
    match m {
        crate::store::LibraryDisplayMode::ComfortableGrid => "comfortable_grid",
        crate::store::LibraryDisplayMode::CompactGrid => "compact_grid",
        crate::store::LibraryDisplayMode::CoverOnlyGrid => "cover_only_grid",
        crate::store::LibraryDisplayMode::List => "list",
    }
}

fn display_mode_from(s: &str) -> crate::store::LibraryDisplayMode {
    match s {
        "compact_grid" => crate::store::LibraryDisplayMode::CompactGrid,
        "cover_only_grid" => crate::store::LibraryDisplayMode::CoverOnlyGrid,
        "list" => crate::store::LibraryDisplayMode::List,
        _ => crate::store::LibraryDisplayMode::ComfortableGrid,
    }
}

fn tri(v: crate::store::TriState) -> Sql {
    int(v as i64)
}

fn auto_track_mark_name(v: crate::store::AutoTrackOnMarkRead) -> &'static str {
    match v {
        crate::store::AutoTrackOnMarkRead::Never => "never",
        crate::store::AutoTrackOnMarkRead::Ask => "ask",
        crate::store::AutoTrackOnMarkRead::Always => "always",
    }
}

fn auto_track_mark_from(s: &str) -> crate::store::AutoTrackOnMarkRead {
    match s {
        "ask" => crate::store::AutoTrackOnMarkRead::Ask,
        "always" => crate::store::AutoTrackOnMarkRead::Always,
        _ => crate::store::AutoTrackOnMarkRead::Never,
    }
}

fn tri_from(n: i64) -> crate::store::TriState {
    match n {
        1 => crate::store::TriState::Include,
        2 => crate::store::TriState::Exclude,
        _ => crate::store::TriState::Ignore,
    }
}

fn doh_name(v: crate::store::DohProvider) -> &'static str {
    match v {
        crate::store::DohProvider::Off => "off",
        crate::store::DohProvider::Cloudflare => "cloudflare",
        crate::store::DohProvider::Google => "google",
        crate::store::DohProvider::Quad9 => "quad9",
        crate::store::DohProvider::AdGuard => "adguard",
        crate::store::DohProvider::Custom => "custom",
    }
}

fn doh_from(s: &str) -> crate::store::DohProvider {
    match s {
        "cloudflare" => crate::store::DohProvider::Cloudflare,
        "google" => crate::store::DohProvider::Google,
        "quad9" => crate::store::DohProvider::Quad9,
        "adguard" => crate::store::DohProvider::AdGuard,
        "custom" => crate::store::DohProvider::Custom,
        _ => crate::store::DohProvider::Off,
    }
}

fn content_filter_name(v: crate::store::ContentFilter) -> &'static str {
    match v {
        crate::store::ContentFilter::Safe => "safe",
        crate::store::ContentFilter::Mixed => "mixed",
        crate::store::ContentFilter::All => "all",
    }
}

fn content_filter_from(s: &str) -> crate::store::ContentFilter {
    match s {
        "safe" => crate::store::ContentFilter::Safe,
        "all" => crate::store::ContentFilter::All,
        _ => crate::store::ContentFilter::Mixed,
    }
}

fn source_rating_name(v: crate::store::SourceRating) -> &'static str {
    match v {
        crate::store::SourceRating::Normal => "normal",
        crate::store::SourceRating::Mixed => "mixed",
        crate::store::SourceRating::Nsfw => "nsfw",
    }
}

fn source_rating_from(s: &str) -> Option<crate::store::SourceRating> {
    match s {
        "normal" => Some(crate::store::SourceRating::Normal),
        "mixed" => Some(crate::store::SourceRating::Mixed),
        "nsfw" => Some(crate::store::SourceRating::Nsfw),
        _ => None,
    }
}

fn zoom_start_name(v: crate::store::ZoomStartPosition) -> &'static str {
    match v {
        crate::store::ZoomStartPosition::Automatic => "automatic",
        crate::store::ZoomStartPosition::Left => "left",
        crate::store::ZoomStartPosition::Right => "right",
        crate::store::ZoomStartPosition::Center => "center",
    }
}

fn zoom_start_from(s: &str) -> crate::store::ZoomStartPosition {
    match s {
        "left" => crate::store::ZoomStartPosition::Left,
        "right" => crate::store::ZoomStartPosition::Right,
        "center" => crate::store::ZoomStartPosition::Center,
        _ => crate::store::ZoomStartPosition::Automatic,
    }
}

fn flash_color_name(v: crate::store::FlashColor) -> &'static str {
    match v {
        crate::store::FlashColor::Black => "black",
        crate::store::FlashColor::White => "white",
        crate::store::FlashColor::WhiteAndBlack => "white_and_black",
    }
}

fn flash_color_from(s: &str) -> crate::store::FlashColor {
    match s {
        "white" => crate::store::FlashColor::White,
        "white_and_black" => crate::store::FlashColor::WhiteAndBlack,
        _ => crate::store::FlashColor::Black,
    }
}

fn settings(d: &Data) -> Settings {
    let (p, n, s) = (&d.prefs, &d.prefs.nsfw, &d.sync);
    let opt = |v: Option<u32>| v.map_or(Sql::Null, |v| int(v as i64));
    let real = |v: Option<f32>| v.map_or(Sql::Null, |v| Sql::Real(v as f64));
    let mut out = Settings {
        scalars: vec![
            ("host_heap_mb", opt(p.host_heap_mb)),
            (
                "density",
                text(match p.density {
                    crate::store::Density::Touch => "touch",
                    crate::store::Density::Touch7 => "touch7",
                    crate::store::Density::Classic => "classic",
                }),
            ),
            (
                "theme_mode",
                text(match p.theme_mode {
                    crate::store::ThemeMode::System => "system",
                    crate::store::ThemeMode::Light => "light",
                    crate::store::ThemeMode::Dark => "dark",
                }),
            ),
            ("app_theme", text(&p.app_theme)),
            ("pure_black", flag(p.pure_black)),
            ("custom_theme.base", text(&p.custom_theme.base)),
            ("custom_theme.primary", text(&p.custom_theme.primary)),
            ("custom_theme.container", text(&p.custom_theme.container)),
            ("custom_theme.badges", text(&p.custom_theme.badges)),
            (
                "reader_filter.custom_brightness",
                flag(p.reader_filter.custom_brightness),
            ),
            (
                "reader_filter.brightness",
                int(p.reader_filter.brightness as i64),
            ),
            ("reader_filter.enabled", flag(p.reader_filter.enabled)),
            ("reader_filter.r", int(p.reader_filter.r as i64)),
            ("reader_filter.g", int(p.reader_filter.g as i64)),
            ("reader_filter.b", int(p.reader_filter.b as i64)),
            ("reader_filter.a", int(p.reader_filter.a as i64)),
            (
                "reader_filter.blend_mode",
                text(match p.reader_filter.blend_mode {
                    crate::store::ColorBlendMode::Default => "default",
                    crate::store::ColorBlendMode::Multiply => "multiply",
                    crate::store::ColorBlendMode::Screen => "screen",
                    crate::store::ColorBlendMode::Overlay => "overlay",
                    crate::store::ColorBlendMode::Lighten => "lighten",
                    crate::store::ColorBlendMode::Darken => "darken",
                }),
            ),
            ("reader_filter.grayscale", flag(p.reader_filter.grayscale)),
            ("reader_filter.inverted", flag(p.reader_filter.inverted)),
            (
                "reader_background",
                text(match p.reader_background {
                    crate::store::ReaderBackground::Theme => "theme",
                    crate::store::ReaderBackground::Black => "black",
                    crate::store::ReaderBackground::Gray => "gray",
                    crate::store::ReaderBackground::White => "white",
                    crate::store::ReaderBackground::Automatic => "auto",
                }),
            ),
            ("show_page_number", flag(p.show_page_number)),
            (
                "page_number_position",
                text(match p.page_number_position {
                    crate::store::PageNumberPosition::BottomLeft => "bottom_left",
                    crate::store::PageNumberPosition::BottomCenter => "bottom_center",
                    crate::store::PageNumberPosition::BottomRight => "bottom_right",
                    crate::store::PageNumberPosition::TopLeft => "top_left",
                    crate::store::PageNumberPosition::TopCenter => "top_center",
                    crate::store::PageNumberPosition::TopRight => "top_right",
                }),
            ),
            (
                "image_scale",
                text(match p.image_scale {
                    crate::store::ImageScale::FitScreen => "fit_screen",
                    crate::store::ImageScale::FitWidth => "fit_width",
                    crate::store::ImageScale::FitHeight => "fit_height",
                    crate::store::ImageScale::Original => "original",
                }),
            ),
            ("webtoon_side_padding", int(p.webtoon_side_padding as i64)),
            ("vertical_reader", flag(p.vertical_reader)),
            ("right_to_left", flag(p.right_to_left)),
            ("double_page", flag(p.double_page)),
            (
                "page_layout",
                text(match p.page_layout {
                    crate::store::PageLayout::Single => "single",
                    crate::store::PageLayout::Double => "double",
                    crate::store::PageLayout::Automatic => "automatic",
                }),
            ),
            ("invert_double_pages", flag(p.invert_double_pages)),
            ("navigate_to_pan", flag(p.navigate_to_pan)),
            (
                "double_tap_anim_speed",
                text(match p.double_tap_anim_speed {
                    crate::store::DoubleTapAnimSpeed::Normal => "normal",
                    crate::store::DoubleTapAnimSpeed::Fast => "fast",
                    crate::store::DoubleTapAnimSpeed::Off => "off",
                }),
            ),
            ("preload_size", int(p.preload_size_clamped() as i64)),
            ("folder_per_manga", flag(p.folder_per_manga)),
            ("show_reading_mode", flag(p.show_reading_mode)),
            ("webtoon_double_tap_zoom", flag(p.webtoon_double_tap_zoom)),
            ("webtoon_disable_zoom_out", flag(p.webtoon_disable_zoom_out)),
            ("split_wide_vertical", flag(p.split_wide_vertical)),
            (
                "split_wide_vertical_invert",
                flag(p.split_wide_vertical_invert),
            ),
            ("detect_webtoons", flag(p.detect_webtoons)),
            (
                "autoscroll_interval_tenths",
                int(p.autoscroll_interval_tenths.clamp(5, 150) as i64),
            ),
            ("smooth_auto_scroll", flag(p.smooth_auto_scroll)),
            ("page_gap", int(p.page_gap as i64)),
            ("wheel_percent", opt(p.wheel_percent)),
            ("skip_hidden_scanlators", flag(p.skip_hidden_scanlators)),
            (
                "scrubber_position",
                text(match p.scrubber_position {
                    crate::store::ScrubberPosition::Auto => "auto",
                    crate::store::ScrubberPosition::Bottom => "bottom",
                    crate::store::ScrubberPosition::Left => "left",
                    crate::store::ScrubberPosition::Right => "right",
                }),
            ),
            ("scrubber_height_pct", int(p.scrubber_height_pct as i64)),
            (
                "tap_zones",
                text(match p.tap_zones {
                    crate::store::TapZonePreset::RightAndLeft => "right_and_left",
                    crate::store::TapZonePreset::Edge => "edge",
                    crate::store::TapZonePreset::LShaped => "l_shaped",
                    crate::store::TapZonePreset::Kindle => "kindle",
                    crate::store::TapZonePreset::Disabled => "disabled",
                    crate::store::TapZonePreset::Custom => "custom",
                }),
            ),
            ("tap_zones_seen", flag(p.tap_zones_seen)),
            (
                "vertical_tap_zones",
                text(match p.vertical_tap_zones {
                    None => "",
                    Some(crate::store::TapZonePreset::RightAndLeft) => "right_and_left",
                    Some(crate::store::TapZonePreset::Edge) => "edge",
                    Some(crate::store::TapZonePreset::LShaped) => "l_shaped",
                    Some(crate::store::TapZonePreset::Kindle) => "kindle",
                    Some(crate::store::TapZonePreset::Disabled) => "disabled",
                    Some(crate::store::TapZonePreset::Custom) => "custom",
                }),
            ),
            ("custom_tap_zones", text(&p.custom_tap_zones)),
            ("tap_invert", text(invert_str(p.tap_invert))),
            (
                "vertical_tap_invert",
                text(invert_str(p.vertical_tap_invert)),
            ),
            ("tap_zones_always_show", flag(p.tap_zones_always_show)),
            ("split_wide_pages", flag(p.split_wide_pages)),
            ("split_wide_invert", flag(p.split_wide_invert)),
            ("crop_borders_paged", flag(p.crop_borders_paged)),
            ("crop_borders_vertical", flag(p.crop_borders_vertical)),
            ("allow_screen_sleep", flag(p.allow_screen_sleep)),
            ("skip_read", flag(p.skip_read)),
            ("skip_filtered", flag(p.skip_filtered)),
            ("skip_dupe", flag(p.skip_dupe)),
            ("wheel_turn_pages", flag(p.wheel_turn_pages)),
            (
                "wheel_turn_sensitivity",
                int(p.wheel_turn_sensitivity as i64),
            ),
            ("wheel_turn_invert", flag(p.wheel_turn_invert)),
            ("page_transitions", flag(p.page_transitions)),
            ("show_chapter_transition", flag(p.show_chapter_transition)),
            (
                "reader_bar_position",
                text(match p.reader_bar_position {
                    crate::store::ReaderBarPosition::Bottom => "bottom",
                    crate::store::ReaderBarPosition::Top => "top",
                    crate::store::ReaderBarPosition::Left => "left",
                    crate::store::ReaderBarPosition::Right => "right",
                }),
            ),
            ("reader_bar_width", int(p.reader_bar_width as i64)),
            ("reader_bar_height", int(p.reader_bar_height as i64)),
            (
                "reader_bar_vertical_width",
                int(p.reader_bar_vertical_width as i64),
            ),
            (
                "reader_bar_vertical_height",
                int(p.reader_bar_vertical_height as i64),
            ),
            (
                "reader_bar_hidden",
                text(
                    &p.reader_bar_hidden
                        .iter()
                        .map(|b| match b {
                            crate::store::ReaderBarButton::Chapters => "chapters",
                            crate::store::ReaderBarButton::ReadingMode => "reading_mode",
                            crate::store::ReaderBarButton::PageLayout => "page_layout",
                            crate::store::ReaderBarButton::PageGap => "page_gap",
                            crate::store::ReaderBarButton::Zoom => "zoom",
                        })
                        .collect::<Vec<_>>()
                        .join(","),
                ),
            ),
            ("reader_zoom", real(p.reader_zoom)),
            ("sidebar_collapsed", flag(p.sidebar_collapsed)),
            ("sidebar_icons", flag(p.sidebar_icons)),
            ("window_maximized", flag(p.window_maximized)),
            (
                "window_rect",
                text(
                    &p.window_rect
                        .map(|r| format!("{}, {}, {}, {}", r[0], r[1], r[2], r[3]))
                        .unwrap_or_default(),
                ),
            ),
            ("category_dial", flag(p.category_dial)),
            ("categorized_display", flag(p.categorized_display)),
            ("auto_download", flag(p.auto_download)),
            ("remove_after_read", flag(p.remove_after_read)),
            (
                "auto_download_unread_only",
                flag(p.auto_download_unread_only),
            ),
            ("auto_by_category", flag(p.auto_by_category)),
            ("auto_update_track", flag(p.auto_update_track)),
            (
                "auto_update_track_on_mark_read",
                text(auto_track_mark_name(p.auto_update_track_on_mark_read)),
            ),
            ("no_smart_track_sync", flag(p.no_smart_track_sync)),
            ("track_on_add", flag(p.track_on_add)),
            ("download_slots", int(p.download_slots as i64)),
            ("download_speed_limit", int(p.download_speed_limit)),
            ("download_ahead", int(p.download_ahead as i64)),
            ("download_filename_hash", flag(p.download_filename_hash)),
            ("remove_bookmarked", flag(p.remove_bookmarked)),
            ("remove_after_read_offset", int(p.remove_after_read_offset)),
            ("reader_fullscreen", flag(p.reader_fullscreen)),
            ("chapters_oldest_first", flag(p.chapters_oldest_first)),
            ("hide_cover_hero", flag(p.hide_cover_hero)),
            ("updates_off", flag(p.updates_off)),
            ("ext_updates_off", flag(p.ext_updates_off)),
            (
                "library_update_interval_hours",
                int(p.library_update_interval_hours),
            ),
            ("library_update_check", int(p.library_update_check)),
            ("background_skip_busy", flag(p.background_skip_busy)),
            ("sync_on_focus", flag(p.sync_on_focus)),
            ("close_to_tray", flag(p.close_to_tray)),
            ("update_skip_unread", flag(p.update_skip_unread)),
            ("update_skip_unstarted", flag(p.update_skip_unstarted)),
            ("update_skip_completed", flag(p.update_skip_completed)),
            ("hide_updates_badge", flag(p.hide_updates_badge)),
            ("update_notifications", flag(p.update_notifications)),
            ("start_on", text(&p.start_on)),
            ("hide_komga_source_name", flag(p.hide_komga_source_name)),
            (
                "library_display_mode",
                text(display_mode_name(p.library_display_mode)),
            ),
            ("library_badges.unread", flag(p.library_badges.unread)),
            (
                "library_badges.downloaded",
                flag(p.library_badges.downloaded),
            ),
            ("library_badges.local", flag(p.library_badges.local)),
            ("library_badges.language", flag(p.library_badges.language)),
            ("library_source_buttons", flag(p.library_source_buttons)),
            (
                "library_source_buttons_pinned_only",
                flag(p.library_source_buttons_pinned_only),
            ),
            ("hide_continue_reading", flag(p.hide_continue_reading)),
            ("migrate_skip_chapters", flag(p.migrate_skip_chapters)),
            ("migrate_skip_categories", flag(p.migrate_skip_categories)),
            ("migrate_delete_downloads", flag(p.migrate_delete_downloads)),
            ("last_update_check", int(p.last_update_check)),
            ("last_ext_update_check", int(p.last_ext_update_check)),
            ("dismissed_update", text(&p.dismissed_update)),
            ("download_dir", text(&p.download_dir)),
            ("download_format", text(format_name(p.download_format))),
            ("download_sources", opt(p.download_sources)),
            ("download_pages", opt(p.download_pages)),
            ("cover_source_icon", flag(p.cover_source_icon)),
            ("last_chapter_check", int(p.last_chapter_check)),
            ("launch_check_off", flag(p.launch_check_off)),
            ("nsfw.all", flag(n.all)),
            ("nsfw.mixed", flag(n.mixed)),
            ("nsfw.library", flag(n.library)),
            ("nsfw.updates", flag(n.updates)),
            ("nsfw.history", flag(n.history)),
            ("nsfw.bookmarks", flag(n.bookmarks)),
            ("nsfw.downloaded", flag(n.downloaded)),
            ("nsfw.sources", flag(n.sources)),
            ("nsfw.extensions", flag(n.extensions)),
            ("zoom", real(d.zoom)),
            ("solver_url", text(&d.solver_url)),
            ("page_cache_mb", opt(d.page_cache_mb)),
            ("categories_changed", flag(d.categories_changed)),
            ("sync.host", text(&s.host)),
            ("sync.key", text(&s.key)),
            ("sync.device_id", text(&s.device_id)),
            ("sync.cursor", int(s.cursor)),
            ("sync.v1_etag", text(&s.v1_etag)),
            (
                "sync.options.library_entries",
                flag(s.options.library_entries),
            ),
            ("sync.options.categories", flag(s.options.categories)),
            ("sync.options.chapters", flag(s.options.chapters)),
            ("sync.options.tracking", flag(s.options.tracking)),
            ("sync.options.history", flag(s.options.history)),
            ("library_sort", text(sort_name(p.library_sort))),
            ("library_group", text(group_name(p.library_group))),
            ("library_sort_asc", flag(p.library_sort_asc)),
            ("library_random_seed", int(p.library_random_seed)),
            (
                "library_filters.downloaded",
                tri(p.library_filters.downloaded),
            ),
            ("library_filters.unread", tri(p.library_filters.unread)),
            ("library_filters.started", tri(p.library_filters.started)),
            (
                "library_filters.bookmarked",
                tri(p.library_filters.bookmarked),
            ),
            (
                "library_filters.completed",
                tri(p.library_filters.completed),
            ),
            ("library_filters.tracked", tri(p.library_filters.tracked)),
            (
                "library_filters.suggestive",
                tri(p.library_filters.suggestive),
            ),
            ("incognito", flag(p.incognito)),
            ("verbose_logging", flag(p.verbose_logging)),
            ("custom_user_agent", text(&p.custom_user_agent)),
            ("doh_provider", text(doh_name(p.doh_provider))),
            ("doh_custom_url", text(&p.doh_custom_url)),
            ("doh_bootstrap", text(&p.doh_bootstrap)),
            ("solver_enabled", flag(p.solver_enabled)),
            ("solver_timeout_secs", int(p.solver_timeout_secs as i64)),
            ("torrserver_enabled", flag(p.torrserver_enabled)),
            ("torrserver_port", int(p.torrserver_port as i64)),
            (
                "content_filter",
                text(content_filter_name(p.content_filter)),
            ),
            ("content_filter_installed", flag(p.content_filter_installed)),
            ("zoom_start", text(zoom_start_name(p.zoom_start))),
            ("flash_on_page_change", flag(p.flash_on_page_change)),
            ("flash_duration_ms", int(p.flash_duration_ms as i64)),
            ("flash_interval", int(p.flash_interval as i64)),
            ("flash_color", text(flash_color_name(p.flash_color))),
            ("long_tap_menu", flag(p.long_tap_menu)),
            ("export_dir", text(&p.export_dir)),
        ],
        ..Default::default()
    };
    let mut list = |key: &'static str, sub: &str, values: Vec<Sql>| {
        if values.is_empty() {
            out.items.push((key, sub.to_string(), -1, Sql::Null));
        }
        out.items.extend(
            values
                .into_iter()
                .enumerate()
                .map(|(i, v)| (key, sub.to_string(), i as i64, v)),
        );
    };
    let strings = |v: &[String]| v.iter().map(|s| text(s)).collect::<Vec<_>>();
    // A plain list that is empty needs no marker, only the entries of a map do.
    for (key, values) in [
        ("source_order", strings(&p.source_order)),
        ("pinned", strings(&p.pinned)),
        ("nsfw_sources", strings(&p.nsfw_sources)),
        ("mixed_sources", strings(&p.mixed_sources)),
        ("paused_sources", strings(&p.paused_sources)),
        ("disabled_sources", strings(&p.disabled_sources)),
        ("disabled_repos", strings(&p.disabled_repos)),
        ("incognito_extensions", strings(&p.incognito_extensions)),
        ("untrusted_extensions", strings(&p.untrusted_extensions)),
        ("deleted_categories", strings(&d.deleted_categories)),
    ] {
        if !values.is_empty() {
            list(key, "", values);
        }
    }
    if !d.pending_deleted_category_uids.is_empty() {
        list(
            "pending_deleted_category_uids",
            "",
            d.pending_deleted_category_uids
                .iter()
                .map(|c| int(*c))
                .collect(),
        );
    }
    if !p.category_tab_order.is_empty() {
        list(
            "category_tab_order",
            "",
            p.category_tab_order.iter().map(|c| int(*c)).collect(),
        );
    }
    if !p.nsfw_categories.is_empty() {
        list(
            "nsfw_categories",
            "",
            p.nsfw_categories.iter().map(|c| int(*c)).collect(),
        );
    }
    if !p.remove_exclude_categories.is_empty() {
        list(
            "remove_exclude_categories",
            "",
            p.remove_exclude_categories
                .iter()
                .map(|c| int(*c))
                .collect(),
        );
    }
    if !p.auto_download_include.is_empty() {
        list(
            "auto_download_include",
            "",
            p.auto_download_include.iter().map(|c| int(*c)).collect(),
        );
    }
    if !p.auto_download_exclude.is_empty() {
        list(
            "auto_download_exclude",
            "",
            p.auto_download_exclude.iter().map(|c| int(*c)).collect(),
        );
    }
    if !p.library_update_include.is_empty() {
        list(
            "library_update_include",
            "",
            p.library_update_include.iter().map(|c| int(*c)).collect(),
        );
    }
    if !p.library_update_exclude.is_empty() {
        list(
            "library_update_exclude",
            "",
            p.library_update_exclude.iter().map(|c| int(*c)).collect(),
        );
    }
    if !p.paused_categories.is_empty() {
        list(
            "paused_categories",
            "",
            p.paused_categories.iter().map(|c| int(*c)).collect(),
        );
    }
    if !p.auto_categories.is_empty() {
        list(
            "auto_categories",
            "",
            p.auto_categories.iter().map(|c| int(*c)).collect(),
        );
    }
    if !d.renamed_categories.is_empty() {
        list(
            "renamed_categories",
            "",
            d.renamed_categories.iter().map(|c| int(*c)).collect(),
        );
    }
    for (key, map) in [("languages", &d.languages), ("sites", &d.sites)] {
        for (name, values) in map {
            list(key, name, strings(values));
        }
    }
    // A sort per category, one `category_sort` item row per category.
    for (order, (sort, asc)) in &p.category_sorts {
        out.items.push((
            "category_sort",
            order.to_string(),
            0,
            text(&format!("{}:{}", sort_name(*sort), asc)),
        ));
    }
    for (source_id, rating) in &p.source_ratings {
        out.items.push((
            "source_rating",
            source_id.clone(),
            0,
            text(source_rating_name(*rating)),
        ));
    }
    out.fonts = p
        .fonts
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    out.items
        .sort_by(|a, b| (a.0, &a.1, a.2).cmp(&(b.0, &b.1, b.2)));
    out.fonts.sort();
    out
}

/// Reads settings back over the defaults, so a key this version doesn't know about yet keeps its default.
fn apply_settings(
    d: &mut Data,
    scalars: HashMap<String, Sql>,
    items: Vec<(String, String, Sql)>,
    fonts: Vec<(String, String)>,
) {
    let on = |k: &str, d: bool| match scalars.get(k) {
        Some(Sql::Integer(v)) => *v != 0,
        _ => d,
    };
    let num = |k: &str, d: i64| match scalars.get(k) {
        Some(Sql::Integer(v)) => *v,
        _ => d,
    };
    let opt = |k: &str, d: Option<u32>| match scalars.get(k) {
        Some(Sql::Integer(v)) => Some(*v as u32),
        Some(Sql::Null) => None,
        _ => d,
    };
    let real = |k: &str, d: Option<f32>| match scalars.get(k) {
        Some(Sql::Real(v)) => Some(*v as f32),
        Some(Sql::Null) => None,
        _ => d,
    };
    let txt = |k: &str, d: &str| match scalars.get(k) {
        Some(Sql::Text(v)) => v.clone(),
        _ => d.to_string(),
    };
    let p = &mut d.prefs;
    p.host_heap_mb = opt("host_heap_mb", p.host_heap_mb);
    p.density = match scalars.get("density") {
        Some(Sql::Text(v)) if v == "classic" => crate::store::Density::Classic,
        Some(Sql::Text(v)) if v == "touch7" => crate::store::Density::Touch7,
        Some(Sql::Text(_)) => crate::store::Density::Touch,
        _ => p.density,
    };
    p.theme_mode = match scalars.get("theme_mode") {
        Some(Sql::Text(v)) if v == "light" => crate::store::ThemeMode::Light,
        Some(Sql::Text(v)) if v == "dark" => crate::store::ThemeMode::Dark,
        Some(Sql::Text(_)) => crate::store::ThemeMode::System,
        _ => p.theme_mode,
    };
    p.app_theme = txt("app_theme", &p.app_theme);
    p.pure_black = on("pure_black", p.pure_black);
    p.custom_theme.base = txt("custom_theme.base", &p.custom_theme.base);
    p.custom_theme.primary = txt("custom_theme.primary", &p.custom_theme.primary);
    p.custom_theme.container = txt("custom_theme.container", &p.custom_theme.container);
    p.custom_theme.badges = txt("custom_theme.badges", &p.custom_theme.badges);
    p.reader_filter.enabled = on("reader_filter.enabled", p.reader_filter.enabled);
    p.reader_filter.custom_brightness = on(
        "reader_filter.custom_brightness",
        p.reader_filter.custom_brightness,
    );
    p.reader_filter.brightness = num(
        "reader_filter.brightness",
        p.reader_filter.brightness as i64,
    )
    .clamp(-75, 100) as i8;
    p.reader_filter.r = num("reader_filter.r", p.reader_filter.r as i64).clamp(0, 255) as u8;
    p.reader_filter.g = num("reader_filter.g", p.reader_filter.g as i64).clamp(0, 255) as u8;
    p.reader_filter.b = num("reader_filter.b", p.reader_filter.b as i64).clamp(0, 255) as u8;
    p.reader_filter.a = num("reader_filter.a", p.reader_filter.a as i64).clamp(0, 255) as u8;
    p.reader_filter.blend_mode = match txt("reader_filter.blend_mode", "").as_str() {
        "multiply" => crate::store::ColorBlendMode::Multiply,
        "screen" => crate::store::ColorBlendMode::Screen,
        "overlay" => crate::store::ColorBlendMode::Overlay,
        "lighten" => crate::store::ColorBlendMode::Lighten,
        "darken" => crate::store::ColorBlendMode::Darken,
        _ => crate::store::ColorBlendMode::Default,
    };
    p.reader_filter.grayscale = on("reader_filter.grayscale", p.reader_filter.grayscale);
    p.reader_filter.inverted = on("reader_filter.inverted", p.reader_filter.inverted);
    // Migrate legacy dim/tint filter settings once on load if the new keys aren't present yet.
    if !scalars.contains_key("reader_filter.custom_brightness") {
        let legacy_dim = num("reader_filter.dim", 0).clamp(0, 75);
        if p.reader_filter.enabled && legacy_dim > 0 {
            p.reader_filter.custom_brightness = true;
            p.reader_filter.brightness = -(legacy_dim as i8);
        }
    }
    if !scalars.contains_key("reader_filter.a") {
        let rgba = match txt("reader_filter.tint", "").as_str() {
            "warm" => Some((255, 170, 68, 36)),
            "sepia" => Some((200, 150, 80, 48)),
            "cool" => Some((85, 136, 255, 30)),
            _ => None,
        };
        if let Some((r, g, b, a)) = rgba {
            (
                p.reader_filter.r,
                p.reader_filter.g,
                p.reader_filter.b,
                p.reader_filter.a,
            ) = (r, g, b, a);
        } else if p.reader_filter.custom_brightness {
            p.reader_filter.enabled = false;
        }
    }
    p.reader_background = match txt("reader_background", "").as_str() {
        "black" => crate::store::ReaderBackground::Black,
        "gray" => crate::store::ReaderBackground::Gray,
        "white" => crate::store::ReaderBackground::White,
        "auto" => crate::store::ReaderBackground::Automatic,
        _ => crate::store::ReaderBackground::Theme,
    };
    p.show_page_number = on("show_page_number", p.show_page_number);
    p.page_number_position = match txt("page_number_position", "").as_str() {
        "bottom_left" => crate::store::PageNumberPosition::BottomLeft,
        "bottom_right" => crate::store::PageNumberPosition::BottomRight,
        "top_left" => crate::store::PageNumberPosition::TopLeft,
        "top_center" => crate::store::PageNumberPosition::TopCenter,
        "top_right" => crate::store::PageNumberPosition::TopRight,
        _ => crate::store::PageNumberPosition::BottomCenter,
    };
    p.image_scale = match txt("image_scale", "").as_str() {
        "fit_width" => crate::store::ImageScale::FitWidth,
        "fit_height" => crate::store::ImageScale::FitHeight,
        "original" => crate::store::ImageScale::Original,
        _ => crate::store::ImageScale::FitScreen,
    };
    p.webtoon_side_padding =
        num("webtoon_side_padding", p.webtoon_side_padding as i64).clamp(0, 25) as u8;
    p.vertical_reader = on("vertical_reader", p.vertical_reader);
    p.right_to_left = on("right_to_left", p.right_to_left);
    p.double_page = on("double_page", p.double_page);
    p.page_layout = match scalars.get("page_layout") {
        Some(Sql::Text(v)) if v == "double" => crate::store::PageLayout::Double,
        Some(Sql::Text(v)) if v == "automatic" => crate::store::PageLayout::Automatic,
        Some(Sql::Text(_)) => crate::store::PageLayout::Single,
        _ => {
            if p.double_page {
                crate::store::PageLayout::Double
            } else {
                crate::store::PageLayout::Single
            }
        }
    };
    p.invert_double_pages = on("invert_double_pages", p.invert_double_pages);
    p.navigate_to_pan = on("navigate_to_pan", p.navigate_to_pan);
    p.double_tap_anim_speed = match scalars.get("double_tap_anim_speed") {
        Some(Sql::Text(v)) if v == "fast" => crate::store::DoubleTapAnimSpeed::Fast,
        Some(Sql::Text(v)) if v == "off" => crate::store::DoubleTapAnimSpeed::Off,
        Some(Sql::Text(_)) => crate::store::DoubleTapAnimSpeed::Normal,
        _ => p.double_tap_anim_speed,
    };
    p.preload_size = num("preload_size", p.preload_size as i64).clamp(4, 20) as u8;
    p.folder_per_manga = on("folder_per_manga", p.folder_per_manga);
    p.show_reading_mode = on("show_reading_mode", p.show_reading_mode);
    p.webtoon_double_tap_zoom = on("webtoon_double_tap_zoom", p.webtoon_double_tap_zoom);
    p.webtoon_disable_zoom_out = on("webtoon_disable_zoom_out", p.webtoon_disable_zoom_out);
    p.split_wide_vertical = on("split_wide_vertical", p.split_wide_vertical);
    p.split_wide_vertical_invert = on("split_wide_vertical_invert", p.split_wide_vertical_invert);
    p.detect_webtoons = on("detect_webtoons", p.detect_webtoons);
    p.autoscroll_interval_tenths = num(
        "autoscroll_interval_tenths",
        p.autoscroll_interval_tenths as i64,
    )
    .clamp(5, 150) as u8;
    p.smooth_auto_scroll = on("smooth_auto_scroll", p.smooth_auto_scroll);
    p.page_gap = num("page_gap", p.page_gap as i64).max(0) as u32;
    p.wheel_percent = opt("wheel_percent", p.wheel_percent);
    p.skip_hidden_scanlators = on("skip_hidden_scanlators", p.skip_hidden_scanlators);
    p.scrubber_position = match scalars.get("scrubber_position") {
        Some(Sql::Text(v)) if v == "bottom" => crate::store::ScrubberPosition::Bottom,
        Some(Sql::Text(v)) if v == "left" => crate::store::ScrubberPosition::Left,
        Some(Sql::Text(v)) if v == "right" => crate::store::ScrubberPosition::Right,
        Some(Sql::Text(_)) => crate::store::ScrubberPosition::Auto,
        _ => p.scrubber_position,
    };
    p.scrubber_height_pct =
        num("scrubber_height_pct", p.scrubber_height_pct as i64).clamp(0, u8::MAX as i64) as u8;
    p.tap_zones = match scalars.get("tap_zones") {
        Some(Sql::Text(v)) if v == "edge" => crate::store::TapZonePreset::Edge,
        Some(Sql::Text(v)) if v == "l_shaped" => crate::store::TapZonePreset::LShaped,
        Some(Sql::Text(v)) if v == "kindle" => crate::store::TapZonePreset::Kindle,
        Some(Sql::Text(v)) if v == "disabled" => crate::store::TapZonePreset::Disabled,
        Some(Sql::Text(v)) if v == "custom" => crate::store::TapZonePreset::Custom,
        Some(Sql::Text(_)) => crate::store::TapZonePreset::RightAndLeft,
        _ => p.tap_zones,
    };
    p.tap_zones_seen = on("tap_zones_seen", p.tap_zones_seen);
    p.custom_tap_zones = txt("custom_tap_zones", &p.custom_tap_zones);
    p.vertical_tap_zones = match txt("vertical_tap_zones", "").as_str() {
        "right_and_left" => Some(crate::store::TapZonePreset::RightAndLeft),
        "edge" => Some(crate::store::TapZonePreset::Edge),
        "l_shaped" => Some(crate::store::TapZonePreset::LShaped),
        "kindle" => Some(crate::store::TapZonePreset::Kindle),
        "disabled" => Some(crate::store::TapZonePreset::Disabled),
        "custom" => Some(crate::store::TapZonePreset::Custom),
        _ => None,
    };
    p.tap_invert = invert_from(&txt("tap_invert", ""));
    p.vertical_tap_invert = invert_from(&txt("vertical_tap_invert", ""));
    p.tap_zones_always_show = on("tap_zones_always_show", p.tap_zones_always_show);
    p.split_wide_pages = on("split_wide_pages", p.split_wide_pages);
    p.split_wide_invert = on("split_wide_invert", p.split_wide_invert);
    p.crop_borders_paged = on("crop_borders_paged", p.crop_borders_paged);
    p.crop_borders_vertical = on("crop_borders_vertical", p.crop_borders_vertical);
    p.allow_screen_sleep = on("allow_screen_sleep", p.allow_screen_sleep);
    p.skip_read = on("skip_read", p.skip_read);
    p.skip_filtered = on("skip_filtered", p.skip_filtered);
    p.skip_dupe = on("skip_dupe", p.skip_dupe);
    p.wheel_turn_pages = on("wheel_turn_pages", p.wheel_turn_pages);
    p.wheel_turn_sensitivity = num("wheel_turn_sensitivity", 100).clamp(25, 200) as u8;
    p.wheel_turn_invert = on("wheel_turn_invert", p.wheel_turn_invert);
    p.page_transitions = on("page_transitions", p.page_transitions);
    p.show_chapter_transition = on("show_chapter_transition", p.show_chapter_transition);
    p.reader_bar_position = match scalars.get("reader_bar_position") {
        Some(Sql::Text(v)) if v == "top" => crate::store::ReaderBarPosition::Top,
        Some(Sql::Text(v)) if v == "left" => crate::store::ReaderBarPosition::Left,
        Some(Sql::Text(v)) if v == "right" => crate::store::ReaderBarPosition::Right,
        Some(Sql::Text(_)) => crate::store::ReaderBarPosition::Bottom,
        _ => p.reader_bar_position,
    };
    let clamp_w = |raw: i64| {
        if raw <= 0 {
            0
        } else {
            raw.clamp(
                crate::store::READER_BAR_WIDTH_MIN as i64,
                crate::store::READER_BAR_WIDTH_MAX as i64,
            ) as u16
        }
    };
    let clamp_h = |raw: i64| {
        if raw <= 0 {
            0
        } else {
            raw.clamp(
                crate::store::READER_BAR_HEIGHT_MIN as i64,
                crate::store::READER_BAR_HEIGHT_MAX as i64,
            ) as u16
        }
    };
    let bar_w = clamp_w(num("reader_bar_width", 0));
    let bar_h = clamp_h(num("reader_bar_height", 0));
    let has_vert_keys = scalars.contains_key("reader_bar_vertical_width")
        || scalars.contains_key("reader_bar_vertical_height");
    if !has_vert_keys && p.reader_bar_position.is_vertical() && (bar_w > 0 || bar_h > 0) {
        p.reader_bar_width = 0;
        p.reader_bar_height = 0;
        p.reader_bar_vertical_width = bar_w;
        p.reader_bar_vertical_height = bar_h;
    } else {
        p.reader_bar_width = bar_w;
        p.reader_bar_height = bar_h;
        p.reader_bar_vertical_width = clamp_w(num("reader_bar_vertical_width", 0));
        p.reader_bar_vertical_height = clamp_h(num("reader_bar_vertical_height", 0));
    }
    if let Some(Sql::Text(v)) = scalars.get("reader_bar_hidden") {
        p.reader_bar_hidden = v
            .split(',')
            .filter_map(|s| match s.trim() {
                "chapters" => Some(crate::store::ReaderBarButton::Chapters),
                "reading_mode" => Some(crate::store::ReaderBarButton::ReadingMode),
                "page_layout" => Some(crate::store::ReaderBarButton::PageLayout),
                "page_gap" => Some(crate::store::ReaderBarButton::PageGap),
                "zoom" => Some(crate::store::ReaderBarButton::Zoom),
                _ => None,
            })
            .collect();
    }
    p.reader_zoom = real("reader_zoom", p.reader_zoom);
    p.sidebar_collapsed = on("sidebar_collapsed", p.sidebar_collapsed);
    p.sidebar_icons = on("sidebar_icons", p.sidebar_icons);
    p.window_maximized = on("window_maximized", p.window_maximized);
    p.window_rect = match scalars.get("window_rect") {
        Some(Sql::Text(v)) => parse_rect(v),
        _ => p.window_rect,
    };
    p.category_dial = on("category_dial", p.category_dial);
    p.categorized_display = on("categorized_display", p.categorized_display);
    p.auto_download = on("auto_download", p.auto_download);
    p.remove_after_read = on("remove_after_read", p.remove_after_read);
    p.auto_download_unread_only = on("auto_download_unread_only", p.auto_download_unread_only);
    p.auto_by_category = on("auto_by_category", p.auto_by_category);
    p.auto_update_track = on("auto_update_track", p.auto_update_track);
    p.auto_update_track_on_mark_read =
        auto_track_mark_from(&txt("auto_update_track_on_mark_read", "never"));
    p.no_smart_track_sync = on("no_smart_track_sync", p.no_smart_track_sync);
    p.track_on_add = on("track_on_add", p.track_on_add);
    p.download_slots = num("download_slots", p.download_slots as i64) as u32;
    p.download_speed_limit = num("download_speed_limit", p.download_speed_limit);
    p.download_ahead = num("download_ahead", p.download_ahead as i64).max(0) as u32;
    p.download_filename_hash = on("download_filename_hash", p.download_filename_hash);
    p.remove_bookmarked = on("remove_bookmarked", p.remove_bookmarked);
    p.remove_after_read_offset = num("remove_after_read_offset", p.remove_after_read_offset);
    p.reader_fullscreen = on("reader_fullscreen", p.reader_fullscreen);
    p.chapters_oldest_first = on("chapters_oldest_first", p.chapters_oldest_first);
    p.hide_cover_hero = on("hide_cover_hero", p.hide_cover_hero);
    p.updates_off = on("updates_off", p.updates_off);
    p.ext_updates_off = on("ext_updates_off", p.ext_updates_off);
    p.library_update_interval_hours = num(
        "library_update_interval_hours",
        p.library_update_interval_hours,
    );
    p.library_update_check = num("library_update_check", p.library_update_check);
    p.background_skip_busy = on("background_skip_busy", true);
    p.sync_on_focus = on("sync_on_focus", p.sync_on_focus);
    p.close_to_tray = on("close_to_tray", p.close_to_tray);
    p.update_skip_unread = on("update_skip_unread", p.update_skip_unread);
    p.update_skip_unstarted = on("update_skip_unstarted", p.update_skip_unstarted);
    p.update_skip_completed = on("update_skip_completed", p.update_skip_completed);
    p.hide_updates_badge = on("hide_updates_badge", p.hide_updates_badge);
    p.update_notifications = on("update_notifications", p.update_notifications);
    p.library_display_mode = display_mode_from(&txt("library_display_mode", "comfortable_grid"));
    p.library_badges.unread = on("library_badges.unread", p.library_badges.unread);
    p.library_badges.downloaded = on("library_badges.downloaded", p.library_badges.downloaded);
    p.library_badges.local = on("library_badges.local", p.library_badges.local);
    p.library_badges.language = on("library_badges.language", p.library_badges.language);
    p.library_source_buttons = on("library_source_buttons", p.library_source_buttons);
    p.library_source_buttons_pinned_only = on(
        "library_source_buttons_pinned_only",
        p.library_source_buttons_pinned_only,
    );
    p.hide_continue_reading = on("hide_continue_reading", p.hide_continue_reading);
    p.start_on = txt("start_on", &p.start_on);
    p.hide_komga_source_name = on("hide_komga_source_name", p.hide_komga_source_name);
    p.migrate_skip_chapters = on("migrate_skip_chapters", p.migrate_skip_chapters);
    p.migrate_skip_categories = on("migrate_skip_categories", p.migrate_skip_categories);
    p.migrate_delete_downloads = on("migrate_delete_downloads", p.migrate_delete_downloads);
    p.last_update_check = num("last_update_check", p.last_update_check);
    p.last_ext_update_check = num("last_ext_update_check", p.last_ext_update_check);
    p.dismissed_update = txt("dismissed_update", &p.dismissed_update);
    p.download_dir = txt("download_dir", &p.download_dir);
    p.download_sources = opt("download_sources", p.download_sources);
    p.download_pages = opt("download_pages", p.download_pages);
    p.cover_source_icon = on("cover_source_icon", p.cover_source_icon);
    p.last_chapter_check = num("last_chapter_check", p.last_chapter_check);
    p.launch_check_off = on("launch_check_off", p.launch_check_off);
    p.download_format = match scalars.get("download_format") {
        Some(Sql::Text(v)) if v == "cbz" => Format::Cbz,
        Some(Sql::Text(_)) => Format::Pages,
        _ => p.download_format,
    };
    let n = &mut p.nsfw;
    n.all = on("nsfw.all", n.all);
    n.mixed = on("nsfw.mixed", n.mixed);
    n.library = on("nsfw.library", n.library);
    n.updates = on("nsfw.updates", n.updates);
    n.history = on("nsfw.history", n.history);
    n.bookmarks = on("nsfw.bookmarks", n.bookmarks);
    n.downloaded = on("nsfw.downloaded", n.downloaded);
    n.sources = on("nsfw.sources", n.sources);
    n.extensions = on("nsfw.extensions", n.extensions);
    d.zoom = real("zoom", d.zoom);
    d.solver_url = txt("solver_url", &d.solver_url);
    d.page_cache_mb = opt("page_cache_mb", d.page_cache_mb);
    d.categories_changed = on("categories_changed", d.categories_changed);
    d.sync.host = txt("sync.host", &d.sync.host);
    d.sync.key = txt("sync.key", &d.sync.key);
    d.sync.device_id = txt("sync.device_id", &d.sync.device_id);
    d.sync.cursor = num("sync.cursor", d.sync.cursor);
    d.sync.v1_etag = txt("sync.v1_etag", &d.sync.v1_etag);
    d.sync.options.library_entries = on(
        "sync.options.library_entries",
        d.sync.options.library_entries,
    );
    d.sync.options.categories = on("sync.options.categories", d.sync.options.categories);
    d.sync.options.chapters = on("sync.options.chapters", d.sync.options.chapters);
    d.sync.options.tracking = on("sync.options.tracking", d.sync.options.tracking);
    d.sync.options.history = on("sync.options.history", d.sync.options.history);
    p.library_sort = sort_from(&txt("library_sort", "last_read"));
    p.library_group = group_from(&txt("library_group", "default"));
    p.library_sort_asc = on("library_sort_asc", p.library_sort_asc);
    p.library_random_seed = num("library_random_seed", p.library_random_seed);
    p.library_filters.downloaded = tri_from(num(
        "library_filters.downloaded",
        p.library_filters.downloaded as i64,
    ));
    p.library_filters.unread = tri_from(num(
        "library_filters.unread",
        p.library_filters.unread as i64,
    ));
    p.library_filters.started = tri_from(num(
        "library_filters.started",
        p.library_filters.started as i64,
    ));
    p.library_filters.bookmarked = tri_from(num(
        "library_filters.bookmarked",
        p.library_filters.bookmarked as i64,
    ));
    p.library_filters.completed = tri_from(num(
        "library_filters.completed",
        p.library_filters.completed as i64,
    ));
    p.library_filters.tracked = tri_from(num(
        "library_filters.tracked",
        p.library_filters.tracked as i64,
    ));
    p.library_filters.suggestive = tri_from(num(
        "library_filters.suggestive",
        p.library_filters.suggestive as i64,
    ));
    p.incognito = on("incognito", p.incognito);
    p.verbose_logging = on("verbose_logging", p.verbose_logging);
    p.custom_user_agent = txt("custom_user_agent", &p.custom_user_agent);
    p.doh_provider = doh_from(&txt("doh_provider", "off"));
    p.doh_custom_url = txt("doh_custom_url", &p.doh_custom_url);
    p.doh_bootstrap = txt("doh_bootstrap", &p.doh_bootstrap);
    p.solver_enabled = on("solver_enabled", true);
    p.solver_timeout_secs = num("solver_timeout_secs", 60).clamp(15, 300) as u32;
    p.torrserver_enabled = on("torrserver_enabled", true);
    p.torrserver_port =
        num("torrserver_port", crate::torrserver::DEFAULT_PORT as i64).clamp(1024, 65535) as u16;
    p.content_filter = content_filter_from(&txt("content_filter", "mixed"));
    p.content_filter_installed = on("content_filter_installed", p.content_filter_installed);
    p.zoom_start = zoom_start_from(&txt("zoom_start", "automatic"));
    p.flash_on_page_change = on("flash_on_page_change", p.flash_on_page_change);
    p.flash_duration_ms = num("flash_duration_ms", 250).clamp(100, 1000) as u32;
    p.flash_interval = num("flash_interval", 1).clamp(1, 10) as u32;
    p.flash_color = flash_color_from(&txt("flash_color", "black"));
    p.long_tap_menu = on("long_tap_menu", true);
    p.export_dir = txt("export_dir", &p.export_dir);
    d.prefs.fonts = fonts.into_iter().collect();
    for (key, sub, value) in items {
        let word = || {
            if let Sql::Text(t) = &value {
                Some(t.clone())
            } else {
                None
            }
        };
        match key.as_str() {
            "source_order" => d.prefs.source_order.extend(word()),
            "pinned" => d.prefs.pinned.extend(word()),
            "nsfw_sources" => d.prefs.nsfw_sources.extend(word()),
            "mixed_sources" => d.prefs.mixed_sources.extend(word()),
            "paused_sources" => d.prefs.paused_sources.extend(word()),
            "disabled_sources" => d.prefs.disabled_sources.extend(word()),
            "disabled_repos" => d.prefs.disabled_repos.extend(word()),
            "incognito_extensions" => d.prefs.incognito_extensions.extend(word()),
            "untrusted_extensions" => d.prefs.untrusted_extensions.extend(word()),
            "deleted_categories" => d.deleted_categories.extend(word()),
            "pending_deleted_category_uids" => {
                if let Sql::Integer(c) = value {
                    d.pending_deleted_category_uids.push(c);
                }
            }
            "category_tab_order" => {
                if let Sql::Integer(c) = value {
                    d.prefs.category_tab_order.push(c);
                }
            }
            "nsfw_categories" => {
                if let Sql::Integer(c) = value {
                    d.prefs.nsfw_categories.push(c);
                }
            }
            "remove_exclude_categories" => {
                if let Sql::Integer(c) = value {
                    d.prefs.remove_exclude_categories.push(c);
                }
            }
            "auto_download_include" => {
                if let Sql::Integer(c) = value {
                    d.prefs.auto_download_include.push(c);
                }
            }
            "auto_download_exclude" => {
                if let Sql::Integer(c) = value {
                    d.prefs.auto_download_exclude.push(c);
                }
            }
            "library_update_include" => {
                if let Sql::Integer(c) = value {
                    d.prefs.library_update_include.push(c);
                }
            }
            "library_update_exclude" => {
                if let Sql::Integer(c) = value {
                    d.prefs.library_update_exclude.push(c);
                }
            }
            "paused_categories" => {
                if let Sql::Integer(c) = value {
                    d.prefs.paused_categories.push(c);
                }
            }
            "auto_categories" => {
                if let Sql::Integer(c) = value {
                    d.prefs.auto_categories.push(c);
                }
            }
            "renamed_categories" => {
                if let Sql::Integer(c) = value {
                    d.renamed_categories.push(c);
                }
            }
            "languages" | "sites" => {
                let map = if key == "languages" {
                    &mut d.languages
                } else {
                    &mut d.sites
                };
                let entry = map.entry(sub).or_default();
                entry.extend(word());
            }
            "category_sort" => {
                if let Some((sort, asc)) = word().as_deref().and_then(category_sort_from)
                    && let Ok(order) = sub.parse::<i64>()
                {
                    d.prefs.category_sorts.insert(order, (sort, asc));
                }
            }
            "source_rating" => {
                if let Some(rating) = word().as_deref().and_then(source_rating_from) {
                    d.prefs.source_ratings.insert(sub, rating);
                }
            }
            _ => {}
        }
    }
}

/// The marks, bookmarks, categories and tracks of the series itself or of one of its sync snapshots.
struct View<'a> {
    kind: i64,
    marks: &'a BTreeMap<String, bool>,
    bookmarks: &'a BTreeSet<String>,
    categories: &'a [i64],
    tracks: &'a [Track],
    sent: Option<&'a Snapshot>,
}

fn views(s: &Series) -> Vec<View<'_>> {
    let mut v = vec![View {
        kind: 0,
        marks: &s.marks,
        bookmarks: &s.bookmarks,
        categories: &s.categories,
        tracks: &s.tracks,
        sent: None,
    }];
    for (kind, meta) in [(1, &s.sync), (2, &s.sync1)] {
        if let Some(m) = meta {
            let x = &m.sent;
            v.push(View {
                kind,
                marks: &x.marks,
                bookmarks: &x.bookmarks,
                categories: &x.categories,
                tracks: &x.tracks,
                sent: Some(x),
            });
        }
    }
    v
}

struct Part<'a> {
    marks: &'a mut BTreeMap<String, bool>,
    bookmarks: &'a mut BTreeSet<String>,
    categories: &'a mut Vec<i64>,
    tracks: &'a mut Vec<Track>,
}

fn part(s: &mut Series, kind: i64) -> Option<Part<'_>> {
    match kind {
        0 => Some(Part {
            marks: &mut s.marks,
            bookmarks: &mut s.bookmarks,
            categories: &mut s.categories,
            tracks: &mut s.tracks,
        }),
        1 | 2 => {
            let m = if kind == 1 {
                s.sync.as_mut()
            } else {
                s.sync1.as_mut()
            }?;
            Some(Part {
                marks: &mut m.sent.marks,
                bookmarks: &mut m.sent.bookmarks,
                categories: &mut m.sent.categories,
                tracks: &mut m.sent.tracks,
            })
        }
        _ => None,
    }
}

/// The series as one text, minus its chapters, which only exists to tell whether anything changed.
fn body(s: &mut Series) -> Res<String> {
    let chapters = std::mem::take(&mut s.chapters);
    let body = serde_json::to_string(&*s);
    s.chapters = chapters;
    Ok(body?)
}

fn write_series(tx: &Transaction, key: &str, pos: usize, s: &Series) -> Res<()> {
    let read = s.progress.as_ref();
    let reading_mode = match s.reading_mode {
        crate::store::SeriesReadingMode::Default => "",
        crate::store::SeriesReadingMode::Ltr => "ltr",
        crate::store::SeriesReadingMode::Rtl => "rtl",
        crate::store::SeriesReadingMode::Vertical => "vertical",
    };
    let custom_info = match &s.custom_info {
        Some(ci) if !ci.is_empty() => serde_json::to_string(ci)?,
        _ => String::new(),
    };
    tx.prepare_cached(
        "INSERT INTO series(key, pos, source, source_name, manga, in_library, added_at, scanlators_chosen, independent_chapters, history_cleared_at, read_url, read_name, read_page, read_pages, read_at, reading_mode, custom_info, reader_zoom, auto_download, custom_cover)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)
         ON CONFLICT(key) DO UPDATE SET pos = excluded.pos, source = excluded.source, source_name = excluded.source_name, manga = excluded.manga, in_library = excluded.in_library,
            added_at = excluded.added_at, scanlators_chosen = excluded.scanlators_chosen, independent_chapters = excluded.independent_chapters, history_cleared_at = excluded.history_cleared_at,
            read_url = excluded.read_url, read_name = excluded.read_name, read_page = excluded.read_page, read_pages = excluded.read_pages, read_at = excluded.read_at, reading_mode = excluded.reading_mode, custom_info = excluded.custom_info,
            reader_zoom = excluded.reader_zoom, auto_download = excluded.auto_download, custom_cover = excluded.custom_cover",
    )?
    .execute(params![
        key,
        pos as i64,
        s.source,
        s.source_name,
        s.manga.to_string(),
        s.in_library,
        s.added_at,
        s.scanlators_chosen,
        s.independent_chapters,
        s.history_cleared_at,
        read.map(|p| p.chapter_url.as_str()),
        read.map(|p| p.chapter_name.as_str()),
        read.map(|p| p.page as i64),
        read.map(|p| p.pages as i64),
        read.map(|p| p.at),
        reading_mode,
        custom_info,
        s.reader_zoom,
        s.auto_download,
        s.custom_cover.as_deref(),
    ])?;
    for table in [
        "hidden_scanlators",
        "sent",
        "marks",
        "bookmarks",
        "page_bookmarks",
        "chapter_progress",
        "series_categories",
        "tracks",
    ] {
        tx.prepare_cached(&format!("DELETE FROM {table} WHERE key = ?1"))?
            .execute([key])?;
    }
    let mut hidden =
        tx.prepare_cached("INSERT INTO hidden_scanlators(key, pos, name) VALUES(?1, ?2, ?3)")?;
    for (i, name) in s.hidden_scanlators.iter().enumerate() {
        hidden.execute(params![key, i as i64, name])?;
    }
    let mut sent = tx.prepare_cached("INSERT INTO sent(key, kind, in_library, read_url, read_page, read_at) VALUES(?1, ?2, ?3, ?4, ?5, ?6)")?;
    let mut mark =
        tx.prepare_cached("INSERT INTO marks(key, kind, chapter, read) VALUES(?1, ?2, ?3, ?4)")?;
    let mut bookmark =
        tx.prepare_cached("INSERT INTO bookmarks(key, kind, chapter) VALUES(?1, ?2, ?3)")?;
    let mut category = tx.prepare_cached(
        "INSERT INTO series_categories(key, kind, pos, category) VALUES(?1, ?2, ?3, ?4)",
    )?;
    let mut track = tx.prepare_cached(
        "INSERT INTO tracks(key, kind, pos, tracker, library_id, media_id, url, title, last_read, total, score, status, started, finished, private)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
    )?;
    for v in views(s) {
        if let Some(x) = v.sent {
            let p = x.progress.as_ref();
            sent.execute(params![
                key,
                v.kind,
                x.in_library,
                p.map(|p| p.0.as_str()),
                p.map(|p| p.1 as i64),
                p.map(|p| p.2)
            ])?;
        }
        for (chapter, read) in v.marks {
            mark.execute(params![key, v.kind, chapter, read])?;
        }
        for chapter in v.bookmarks {
            bookmark.execute(params![key, v.kind, chapter])?;
        }
        for (i, c) in v.categories.iter().enumerate() {
            category.execute(params![key, v.kind, i as i64, c])?;
        }
        for (i, t) in v.tracks.iter().enumerate() {
            track.execute(params![
                key,
                v.kind,
                i as i64,
                t.tracker,
                t.library_id,
                t.media_id,
                t.url,
                t.title,
                t.last_read as f64,
                t.total,
                t.score as f64,
                t.status,
                t.started,
                t.finished,
                t.private
            ])?;
        }
    }
    let mut pb = tx.prepare_cached("INSERT INTO page_bookmarks(key, chapter, page, name, at, pos, top) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)")?;
    for (i, b) in s.page_bookmarks.iter().enumerate() {
        pb.execute(params![
            key,
            b.chapter_url,
            b.page as i64,
            b.chapter_name,
            b.at,
            i as i64,
            b.top as f64
        ])?;
    }
    let mut cp = tx.prepare_cached(
        "INSERT INTO chapter_progress(key, chapter, page, pages) VALUES(?1, ?2, ?3, ?4)",
    )?;
    for (chapter, p) in &s.chapter_progress {
        cp.execute(params![key, chapter, p.page as i64, p.pages as i64])?;
    }
    Ok(())
}

/// Replaces the rows of the small tables, which are cheap enough to rewrite whole when any of them changes.
fn write_group(tx: &Transaction, group: &str, d: &Data) -> Res<()> {
    match group {
        "settings" => {
            let s = settings(d);
            for t in ["settings", "setting_items", "fonts"] {
                tx.execute(&format!("DELETE FROM {t}"), [])?;
            }
            let mut put = tx.prepare_cached("INSERT INTO settings(key, value) VALUES(?1, ?2)")?;
            for (k, v) in &s.scalars {
                put.execute(params![k, v])?;
            }
            let mut put = tx.prepare_cached(
                "INSERT INTO setting_items(key, sub, pos, value) VALUES(?1, ?2, ?3, ?4)",
            )?;
            for (k, sub, pos, v) in &s.items {
                put.execute(params![k, sub, pos, v])?;
            }
            let mut put = tx.prepare_cached("INSERT INTO fonts(key, value) VALUES(?1, ?2)")?;
            for (k, v) in &s.fonts {
                put.execute(params![k, v])?;
            }
        }
        "repos" => {
            tx.execute("DELETE FROM repos", [])?;
            let mut put =
                tx.prepare_cached("INSERT INTO repos(pos, url, name, key) VALUES(?1, ?2, ?3, ?4)")?;
            for (i, r) in d.repos.iter().enumerate() {
                put.execute(params![i as i64, r.url, r.name, r.key])?;
            }
        }
        "categories" => {
            tx.execute("DELETE FROM categories", [])?;
            let mut put = tx.prepare_cached("INSERT INTO categories(pos, name, sort, flags, uid, version, modified) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)")?;
            for (i, c) in d.categories.iter().enumerate() {
                put.execute(params![
                    i as i64, c.name, c.order, c.flags, c.uid, c.version, c.modified
                ])?;
            }
        }
        _ => {
            tx.execute("DELETE FROM trackers", [])?;
            let mut put = tx.prepare_cached("INSERT INTO trackers(tracker, access, refresh, expires, user, user_id, score_format) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)")?;
            for (id, l) in &d.trackers {
                put.execute(params![
                    id,
                    l.access,
                    l.refresh,
                    l.expires,
                    l.user,
                    l.user_id,
                    l.score_format
                ])?;
            }
        }
    }
    Ok(())
}

/// What each group would write, hashed, so a save can tell which groups changed.
fn group_hashes(d: &Data) -> [(&'static str, u64); 4] {
    [
        ("settings", hash(&format!("{:?}", settings(d)))),
        ("repos", hash(&format!("{:?}", d.repos))),
        ("categories", hash(&format!("{:?}", d.categories))),
        ("trackers", hash(&format!("{:?}", d.trackers))),
    ]
}

/// Whether a newer Nano-Tail wrote this library, so this one can't read it.
pub fn too_new(path: &Path) -> bool {
    let read = |c: Connection| c.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0));
    path.exists()
        && Connection::open(path)
            .and_then(read)
            .is_ok_and(|v| v > FIRST + MIGRATIONS.len() as i64)
}

/// Brings a file up to the latest layout, or creates it. A file from another Nano is refused rather than guessed at.
fn prepare(conn: &mut Connection, steps: &[&str]) -> Res<()> {
    let latest = FIRST + steps.len() as i64;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    let tables: i64 = conn.query_row(
        "SELECT count(*) FROM sqlite_master WHERE type = 'table'",
        [],
        |r| r.get(0),
    )?;
    if tables > 0 {
        if !(FIRST..=latest).contains(&version) {
            return Err(format!("this library is laid out for another version of Nano-Tail (layout {version}, this one reads {FIRST} to {latest})").into());
        }
        for (i, sql) in steps.iter().enumerate() {
            let to = FIRST + 1 + i as i64;
            if version < to {
                let tx = conn.transaction()?;
                tx.execute_batch(sql)?;
                tx.pragma_update(None, "user_version", to)?;
                tx.commit()?;
            }
        }
    }
    conn.execute_batch(SCHEMA)?;
    conn.pragma_update(None, "user_version", latest)?;
    Ok(())
}

impl Db {
    pub fn new(path: PathBuf) -> Self {
        Db {
            path,
            conn: None,
            series: HashMap::new(),
            groups: HashMap::new(),
        }
    }

    pub fn exists(&self) -> bool {
        self.path.exists()
    }

    fn open(&mut self) -> Res<&mut Connection> {
        if self.conn.is_none() {
            let mut conn = Connection::open(&self.path)?;
            conn.busy_timeout(std::time::Duration::from_secs(5))?;
            let _: String = conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))?;
            conn.pragma_update(None, "synchronous", "NORMAL")?;
            conn.pragma_update(None, "foreign_keys", "ON")?;
            prepare(&mut conn, MIGRATIONS)?;
            self.conn = Some(conn);
        }
        Ok(self.conn.as_mut().unwrap())
    }

    /// Reads everything back, or None when there is no database yet.
    pub fn load(&mut self) -> Res<Option<Data>> {
        if !self.exists() {
            return Ok(None);
        }
        let conn = self.open()?;
        let mut data = Data::default();
        let mut hashes = HashMap::new();
        {
            let scalars: HashMap<String, Sql> = conn
                .prepare("SELECT key, value FROM settings")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()?;
            let items: Vec<(String, String, Sql)> = conn
                .prepare("SELECT key, sub, value FROM setting_items ORDER BY key, sub, pos")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<Result<_, _>>()?;
            let fonts: Vec<(String, String)> = conn
                .prepare("SELECT key, value FROM fonts")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()?;
            apply_settings(&mut data, scalars, items, fonts);
            data.repos = conn
                .prepare("SELECT url, name, key FROM repos ORDER BY pos")?
                .query_map([], |r| {
                    Ok(Repo {
                        url: r.get(0)?,
                        name: r.get(1)?,
                        key: r.get(2)?,
                    })
                })?
                .collect::<Result<_, _>>()?;
            data.categories = conn
                .prepare(
                    "SELECT name, sort, flags, uid, version, modified FROM categories ORDER BY pos",
                )?
                .query_map([], |r| {
                    Ok(Category {
                        name: r.get(0)?,
                        order: r.get(1)?,
                        flags: r.get(2)?,
                        uid: r.get(3)?,
                        version: r.get(4)?,
                        modified: r.get(5)?,
                    })
                })?
                .collect::<Result<_, _>>()?;
            for row in conn.prepare("SELECT tracker, access, refresh, expires, user, user_id, score_format FROM trackers")?.query_map([], |r| {
                Ok((r.get::<_, i64>(0)?, Login { access: r.get(1)?, refresh: r.get(2)?, expires: r.get(3)?, user: r.get(4)?, user_id: r.get(5)?, score_format: r.get(6)? }))
            })? {
                let (id, login) = row?;
                data.trackers.insert(id, login);
            }
            for (group, h) in group_hashes(&data) {
                hashes.insert(group, h);
            }
        }
        let mut keys: Vec<String> = vec![];
        {
            let mut stmt = conn.prepare(
                "SELECT s.key, s.source, s.source_name, s.manga, s.in_library, s.added_at, s.scanlators_chosen, s.independent_chapters, s.history_cleared_at,
                        s.read_url, s.read_name, s.read_page, s.read_pages, s.read_at, c.list, s.reading_mode, s.custom_info, s.reader_zoom, s.auto_download, s.custom_cover
                 FROM series s LEFT JOIN chapters c ON c.key = s.key ORDER BY s.pos",
            )?;
            let rows = stmt.query_map([], |r| {
                let mut s = Series::new(r.get(1)?, r.get(2)?, Value::Null);
                s.in_library = r.get(4)?;
                s.added_at = r.get(5)?;
                s.scanlators_chosen = r.get(6)?;
                s.independent_chapters = r.get(7)?;
                s.history_cleared_at = r.get(8)?;
                if let Some(chapter_url) = r.get::<_, Option<String>>(9)? {
                    s.progress = Some(Progress {
                        chapter_url,
                        chapter_name: r.get(10)?,
                        page: r.get::<_, i64>(11)? as usize,
                        pages: r.get::<_, i64>(12)? as usize,
                        at: r.get(13)?,
                    });
                }
                s.reading_mode = match r.get::<_, String>(15)?.as_str() {
                    "ltr" => crate::store::SeriesReadingMode::Ltr,
                    "rtl" => crate::store::SeriesReadingMode::Rtl,
                    "vertical" => crate::store::SeriesReadingMode::Vertical,
                    _ => crate::store::SeriesReadingMode::Default,
                };
                s.reader_zoom = r.get(17)?;
                s.auto_download = r.get(18)?;
                s.custom_cover = r.get(19)?;
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(14)?,
                    r.get::<_, String>(16)?,
                    s,
                ))
            })?;
            for row in rows {
                let (key, manga, list, custom_info, mut s) = row?;
                s.manga = serde_json::from_str(&manga)?;
                if !custom_info.is_empty() {
                    s.custom_info = serde_json::from_str::<CustomSeriesInfo>(&custom_info)
                        .ok()
                        .filter(|c| !c.is_empty());
                }
                if let Some(list) = list {
                    s.chapters = Arc::new(serde_json::from_str(&list)?);
                }
                keys.push(key);
                data.series.push(s);
            }
        }
        let index: HashMap<&str, usize> = keys
            .iter()
            .enumerate()
            .map(|(i, k)| (k.as_str(), i))
            .collect();
        for row in conn
            .prepare("SELECT key, pos, name FROM hidden_scanlators ORDER BY key, pos")?
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(2)?)))?
        {
            let (key, name) = row?;
            if let Some(&i) = index.get(key.as_str()) {
                data.series[i].hidden_scanlators.push(name);
            }
        }
        for row in conn
            .prepare("SELECT key, kind, in_library, read_url, read_page, read_at FROM sent")?
            .query_map([], |r| {
                let progress = match r.get::<_, Option<String>>(3)? {
                    Some(url) => Some((url, r.get::<_, i64>(4)? as usize, r.get::<_, i64>(5)?)),
                    None => None,
                };
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    Snapshot {
                        in_library: r.get(2)?,
                        progress,
                        ..Default::default()
                    },
                ))
            })?
        {
            let (key, kind, snapshot) = row?;
            if let Some(&i) = index.get(key.as_str()) {
                let s = &mut data.series[i];
                match kind {
                    1 => s.sync = Some(Meta { sent: snapshot }),
                    2 => s.sync1 = Some(Meta { sent: snapshot }),
                    _ => {}
                }
            }
        }
        for row in conn
            .prepare("SELECT key, kind, chapter, read FROM marks")?
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, bool>(3)?,
                ))
            })?
        {
            let (key, kind, chapter, read) = row?;
            if let Some(p) = index
                .get(key.as_str())
                .and_then(|&i| part(&mut data.series[i], kind))
            {
                p.marks.insert(chapter, read);
            }
        }
        for row in conn
            .prepare("SELECT key, kind, chapter FROM bookmarks")?
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?
        {
            let (key, kind, chapter) = row?;
            if let Some(p) = index
                .get(key.as_str())
                .and_then(|&i| part(&mut data.series[i], kind))
            {
                p.bookmarks.insert(chapter);
            }
        }
        for row in conn
            .prepare(
                "SELECT key, chapter, page, name, at, top FROM page_bookmarks ORDER BY key, pos",
            )?
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    PageBookmark {
                        chapter_url: r.get(1)?,
                        page: r.get::<_, i64>(2)?.max(0) as usize,
                        chapter_name: r.get(3)?,
                        at: r.get(4)?,
                        top: r.get::<_, f64>(5)? as f32,
                    },
                ))
            })?
        {
            let (key, b) = row?;
            if let Some(&i) = index.get(key.as_str()) {
                data.series[i].page_bookmarks.push(b);
            }
        }
        for row in conn
            .prepare("SELECT key, chapter, page, pages FROM chapter_progress")?
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            })?
        {
            let (key, chapter, page, pages) = row?;
            if let Some(&i) = index.get(key.as_str()) {
                data.series[i].chapter_progress.insert(
                    chapter,
                    ChapterProgress {
                        page: page.max(0) as usize,
                        pages: pages.max(0) as usize,
                    },
                );
            }
        }
        for row in conn
            .prepare("SELECT key, kind, category FROM series_categories ORDER BY key, kind, pos")?
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })?
        {
            let (key, kind, category) = row?;
            if let Some(p) = index
                .get(key.as_str())
                .and_then(|&i| part(&mut data.series[i], kind))
            {
                p.categories.push(category);
            }
        }
        for row in conn
            .prepare("SELECT key, kind, tracker, library_id, media_id, url, title, last_read, total, score, status, started, finished, private FROM tracks ORDER BY key, kind, pos")?
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    Track {
                        tracker: r.get(2)?,
                        library_id: r.get(3)?,
                        media_id: r.get(4)?,
                        url: r.get(5)?,
                        title: r.get(6)?,
                        last_read: r.get::<_, f64>(7)? as f32,
                        total: r.get(8)?,
                        score: r.get::<_, f64>(9)? as f32,
                        status: r.get(10)?,
                        started: r.get(11)?,
                        finished: r.get(12)?,
                        private: r.get(13)?,
                    },
                ))
            })?
        {
            let (key, kind, t) = row?;
            if let Some(p) = index.get(key.as_str()).and_then(|&i| part(&mut data.series[i], kind)) {
                p.tracks.push(t);
            }
        }
        let mut saved = HashMap::new();
        for (pos, (key, s)) in keys.iter().zip(data.series.iter_mut()).enumerate() {
            saved.insert(
                key.clone(),
                Saved {
                    pos,
                    body: hash(&body(s)?),
                    chapters: s.chapters.clone(),
                },
            );
        }
        self.groups = hashes;
        self.series = saved;
        Ok(Some(data))
    }

    /// Writes what changed since the last save and answers how many rows that took.
    pub fn save(&mut self, mut data: Data) -> Res<usize> {
        let mut series = std::mem::take(&mut data.series);
        let keys = keys(&series);
        let bodies: Vec<String> = series.iter_mut().map(body).collect::<Result<_, _>>()?;
        let groups = group_hashes(&data);
        let (old_series, old_groups) = (
            std::mem::take(&mut self.series),
            std::mem::take(&mut self.groups),
        );
        match self.write(
            &data,
            &groups,
            &series,
            &keys,
            &bodies,
            &old_series,
            &old_groups,
        ) {
            Ok((writes, next_series)) => {
                self.series = next_series;
                self.groups = groups.into_iter().collect();
                Ok(writes)
            }
            Err(e) => {
                // The transaction rolled back, so disk still matches what it was before.
                self.series = old_series;
                self.groups = old_groups;
                Err(e)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn write(
        &mut self,
        data: &Data,
        groups: &[(&'static str, u64); 4],
        series: &[Series],
        keys: &[String],
        bodies: &[String],
        old_series: &HashMap<String, Saved>,
        old_groups: &HashMap<&'static str, u64>,
    ) -> Res<(usize, HashMap<String, Saved>)> {
        let conn = self.open()?;
        let tx = conn.transaction()?;
        let mut writes = 0;
        for (group, h) in groups {
            if old_groups.get(group) != Some(h) {
                write_group(&tx, group, data)?;
                writes += 1;
            }
        }
        let mut next_series = HashMap::with_capacity(series.len());
        {
            let mut mv = tx.prepare_cached("UPDATE series SET pos = ?2 WHERE key = ?1")?;
            let mut chapters = tx.prepare_cached("INSERT INTO chapters(key, list) VALUES(?1, ?2) ON CONFLICT(key) DO UPDATE SET list = excluded.list")?;
            for (pos, ((s, key), body)) in series.iter().zip(keys).zip(bodies).enumerate() {
                let h = hash(body);
                let old = old_series.get(key);
                match old {
                    Some(o) if o.body == h => {
                        if o.pos != pos {
                            mv.execute(params![key, pos as i64])?;
                            writes += 1;
                        }
                    }
                    _ => {
                        write_series(&tx, key, pos, s)?;
                        writes += 1;
                    }
                }
                let changed = match old {
                    Some(o) => !Arc::ptr_eq(&o.chapters, &s.chapters),
                    None => !s.chapters.is_empty(),
                };
                if changed {
                    chapters.execute(params![key, serde_json::to_string(&*s.chapters)?])?;
                    writes += 1;
                }
                next_series.insert(
                    key.clone(),
                    Saved {
                        pos,
                        body: h,
                        chapters: s.chapters.clone(),
                    },
                );
            }
        }
        let gone: HashSet<&String> = old_series
            .keys()
            .filter(|k| !next_series.contains_key(*k))
            .collect();
        for k in gone {
            tx.execute("DELETE FROM series WHERE key = ?1", params![k])?;
            writes += 1;
        }
        tx.commit()?;
        Ok((writes, next_series))
    }
}

/// Updates only `library_update_check` and changed `chapters` rows so background runs never
/// overwrite reading progress, marks, categories, or sync state in a concurrent session.
pub fn save_background_update(
    path: &Path,
    checked_at: i64,
    updated_chapters: &[(String, String, Vec<Value>)],
) -> Res<()> {
    if !path.exists() {
        return Ok(());
    }
    let mut conn = Connection::open(path)?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    let _: String = conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    prepare(&mut conn, MIGRATIONS)?;
    let tx = conn.transaction()?;
    tx.execute(
        "INSERT OR REPLACE INTO settings(key, value) VALUES (?1, ?2)",
        params!["library_update_check", checked_at],
    )?;
    {
        let mut find_key = tx.prepare_cached(
            "SELECT key FROM series WHERE source = ?1 AND json_extract(manga, '$.url') = ?2 LIMIT 1",
        )?;
        let mut put_chapters =
            tx.prepare_cached("INSERT OR REPLACE INTO chapters(key, list) VALUES (?1, ?2)")?;
        for (source, url, chapters) in updated_chapters {
            if let Ok(key) = find_key.query_row(params![source, url], |r| r.get::<_, String>(0)) {
                put_chapters.execute(params![key, serde_json::to_string(chapters)?])?;
            }
        }
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{CustomLink, Progress, Series};
    use super::*;
    use serde_json::json;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("nano-db-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn series(url: &str, chapters: usize) -> Series {
        let mut s = Series::new("1".into(), "S".into(), json!({ "url": url, "title": url }));
        s.chapters = Arc::new(
            (0..chapters)
                .rev()
                .map(|i| json!({ "url": format!("{url}/c{i}"), "name": format!("Ch.{i}") }))
                .collect(),
        );
        s
    }

    fn data() -> Data {
        let mut d = Data::default();
        let mut a = series("/a", 5);
        a.in_library = true;
        a.progress = Some(Progress {
            chapter_url: "/a/c1".into(),
            chapter_name: "Ch.1".into(),
            page: 2,
            pages: 9,
            at: 100,
        });
        a.marks.insert("/a/c0".into(), true);
        d.series = vec![a, series("/b", 3), series("", 0), series("", 2)];
        d.zoom = Some(1.5);
        d
    }

    /// Every struct is spelled out with no `..Default::default()`, so adding a field to any of them stops this compiling until it is given a value here.
    /// Every value differs from its default, so the round trip fails for a field this file doesn't save.
    fn full() -> Data {
        use crate::{
            downloads::Format,
            extensions::Repo,
            store::{Nsfw, Prefs},
            sync::{Config, Meta, Snapshot, SyncOptions},
            track::Login,
        };
        let track = |n: i64| Track {
            tracker: n,
            library_id: n + 1,
            media_id: n + 2,
            url: format!("/t{n}"),
            title: format!("T{n}"),
            last_read: 1.5,
            total: n + 3,
            score: 7.5,
            status: n + 4,
            started: n + 5,
            finished: n + 6,
            private: true,
        };
        let snapshot = |n: i64| Snapshot {
            in_library: true,
            progress: Some((format!("/s{n}/c1"), n as usize + 2, n + 300)),
            marks: [(format!("/s{n}/c1"), true), (format!("/s{n}/c2"), false)].into(),
            bookmarks: [format!("/s{n}/c3")].into(),
            categories: vec![n, n + 1],
            tracks: vec![track(n)],
        };
        let series = Series {
            page_bookmarks: vec![crate::store::PageBookmark {
                chapter_url: "/c1".into(),
                chapter_name: "Ch. 1".into(),
                page: 3,
                at: 7,
                top: 0.5,
            }],
            source: "9".into(),
            source_name: "Source".into(),
            manga: json!({ "url": "/full", "title": "Full", "extra": { "nested": [1, 2] } }),
            in_library: true,
            added_at: 11,
            chapters: Arc::new(vec![
                json!({ "url": "/full/c1", "name": "Ch.1", "scanlator": "Group" }),
            ]),
            progress: Some(Progress {
                chapter_url: "/full/c1".into(),
                chapter_name: "Ch.1".into(),
                page: 4,
                pages: 20,
                at: 12,
            }),
            hidden_scanlators: vec!["Group".into(), "Other".into()],
            scanlators_chosen: true,
            sync: Some(Meta { sent: snapshot(10) }),
            sync1: Some(Meta { sent: snapshot(20) }),
            marks: [
                ("/full/c1".to_string(), true),
                ("/full/c2".to_string(), false),
            ]
            .into(),
            bookmarks: ["/full/c1".to_string(), "/full/c2".to_string()].into(),
            categories: vec![3, 1],
            tracks: vec![track(1), track(2)],
            independent_chapters: false,
            history_cleared_at: 13,
            chapter_progress: [(
                "/full/c1".to_string(),
                ChapterProgress { page: 4, pages: 20 },
            )]
            .into(),
            reading_mode: crate::store::SeriesReadingMode::Rtl,
            custom_info: Some(CustomSeriesInfo {
                title: Some("Custom Full".into()),
                author: Some("Custom Author".into()),
                artist: Some("Custom Artist".into()),
                description: Some("Custom description".into()),
                genre: Some(vec!["Action".into(), "Drama".into()]),
                status: Some(2),
                links: vec![CustomLink {
                    label: "Wiki".into(),
                    url: "https://example.org/wiki".into(),
                }],
                source_title: Some("Full".into()),
                source_author: Some("Source Author".into()),
                source_artist: Some("Source Artist".into()),
                source_description: Some("Source desc".into()),
                source_genre: Some(json!("Action")),
                source_status: Some(1),
            }),
            reader_zoom: Some(1.75),
            auto_download: Some(false),
            custom_cover: Some("custom-1.png".into()),
        };
        Data {
            series: vec![series],
            languages: [
                ("1".to_string(), vec!["en".to_string(), "ja".to_string()]),
                ("2".to_string(), vec![]),
            ]
            .into(),
            sites: [
                ("3".to_string(), vec!["a.example".to_string()]),
                ("4".to_string(), vec![]),
            ]
            .into(),
            zoom: Some(1.25),
            solver_url: "http://solver".into(),
            page_cache_mb: Some(512),
            prefs: Prefs {
                ext_updates_off: true,
                last_ext_update_check: 19,
                host_heap_mb: Some(2048),
                density: crate::store::Density::Classic,
                theme_mode: crate::store::ThemeMode::Light,
                app_theme: "classic".into(),
                pure_black: true,
                custom_theme: crate::store::CustomTheme {
                    base: "nord".into(),
                    primary: "tidal_wave".into(),
                    container: "tokyo_night".into(),
                    badges: "green_apple".into(),
                },
                reader_filter: crate::store::ReaderFilter {
                    custom_brightness: true,
                    brightness: -30,
                    enabled: true,
                    r: 255,
                    g: 170,
                    b: 68,
                    a: 36,
                    blend_mode: crate::store::ColorBlendMode::Multiply,
                    grayscale: true,
                    inverted: true,
                },
                reader_background: crate::store::ReaderBackground::Automatic,
                show_page_number: true,
                page_number_position: crate::store::PageNumberPosition::TopRight,
                image_scale: crate::store::ImageScale::FitWidth,
                webtoon_side_padding: 10,
                vertical_reader: true,
                right_to_left: true,
                double_page: true,
                page_layout: crate::store::PageLayout::Automatic,
                invert_double_pages: true,
                navigate_to_pan: false,
                double_tap_anim_speed: crate::store::DoubleTapAnimSpeed::Fast,
                preload_size: 10,
                folder_per_manga: true,
                show_reading_mode: false,
                webtoon_double_tap_zoom: false,
                webtoon_disable_zoom_out: true,
                split_wide_vertical: true,
                split_wide_vertical_invert: true,
                detect_webtoons: false,
                autoscroll_interval_tenths: 65,
                smooth_auto_scroll: false,
                page_gap: 16,
                wheel_percent: Some(150),
                skip_hidden_scanlators: true,
                scrubber_position: crate::store::ScrubberPosition::Left,
                scrubber_height_pct: 65,
                tap_zones: crate::store::TapZonePreset::Edge,
                tap_zones_seen: true,
                vertical_tap_zones: Some(crate::store::TapZonePreset::LShaped),
                tap_invert: crate::store::TapInvert::Horizontal,
                vertical_tap_invert: crate::store::TapInvert::Both,
                tap_zones_always_show: true,
                custom_tap_zones: "pnmpmnmmn".into(),
                split_wide_pages: true,
                split_wide_invert: true,
                crop_borders_paged: true,
                crop_borders_vertical: true,
                allow_screen_sleep: true,
                skip_read: true,
                skip_filtered: false,
                skip_dupe: true,
                wheel_turn_pages: true,
                wheel_turn_sensitivity: 150,
                wheel_turn_invert: true,
                page_transitions: false,
                show_chapter_transition: false,
                reader_bar_position: crate::store::ReaderBarPosition::Left,
                reader_bar_width: 480,
                reader_bar_height: 56,
                reader_bar_vertical_width: 80,
                reader_bar_vertical_height: 420,
                reader_bar_hidden: vec![
                    crate::store::ReaderBarButton::PageGap,
                    crate::store::ReaderBarButton::Zoom,
                ],
                reader_zoom: Some(1.5),
                sidebar_collapsed: true,
                sidebar_icons: !crate::store::default_sidebar_icons(),
                window_maximized: true,
                window_rect: Some([12.0, 34.0, 1280.0, 860.0]),
                category_dial: true,
                categorized_display: true,
                auto_download: true,
                remove_after_read: true,
                remove_bookmarked: true,
                remove_after_read_offset: 2,
                remove_exclude_categories: vec![1, 2],
                auto_download_unread_only: true,
                auto_by_category: true,
                auto_categories: vec![0, 2],
                auto_update_track: true,
                auto_update_track_on_mark_read: crate::store::AutoTrackOnMarkRead::Ask,
                no_smart_track_sync: true,
                track_on_add: true,
                auto_download_include: vec![1],
                auto_download_exclude: vec![2],
                library_update_interval_hours: 24,
                library_update_check: 5,
                library_update_include: vec![1],
                library_update_exclude: vec![2],
                update_skip_unread: true,
                update_skip_unstarted: true,
                update_skip_completed: true,
                hide_updates_badge: true,
                update_notifications: true,
                download_slots: 3,
                download_speed_limit: 512,
                download_ahead: 2,
                download_filename_hash: true,
                fonts: [("ui".to_string(), "Inter".to_string())].into(),
                reader_fullscreen: true,
                chapters_oldest_first: true,
                hide_cover_hero: true,
                cover_source_icon: true,
                updates_off: true,
                migrate_skip_chapters: true,
                migrate_skip_categories: true,
                migrate_delete_downloads: true,
                last_update_check: 14,
                dismissed_update: "0.9.9".into(),
                source_order: vec!["2".into(), "1".into()],
                pinned: vec!["p.two".into(), "p.one".into()],
                disabled_sources: vec!["s1".into()],
                disabled_repos: vec!["https://off.example/index.json".into()],
                incognito_extensions: vec!["pkg.inc".into()],
                untrusted_extensions: vec!["pkg.bad".into()],
                incognito: true,
                verbose_logging: true,
                custom_user_agent: "CustomAgent/1.0".into(),
                doh_provider: crate::store::DohProvider::Custom,
                doh_custom_url: "https://dns.example/dns-query".into(),
                doh_bootstrap: "1.1.1.1, 8.8.8.8".into(),
                solver_enabled: false,
                solver_timeout_secs: 90,
                torrserver_enabled: false,
                torrserver_port: 8091,
                content_filter: crate::store::ContentFilter::Safe,
                content_filter_installed: true,
                zoom_start: crate::store::ZoomStartPosition::Center,
                flash_on_page_change: true,
                flash_duration_ms: 500,
                flash_interval: 3,
                flash_color: crate::store::FlashColor::WhiteAndBlack,
                long_tap_menu: false,
                export_dir: "/exports".into(),
                background_skip_busy: false,
                sync_on_focus: true,
                close_to_tray: true,
                download_dir: "/dl".into(),
                download_format: Format::Cbz,
                download_sources: Some(3),
                download_pages: Some(10),
                last_chapter_check: 18,
                launch_check_off: true,
                paused_sources: vec!["8".into()],
                paused_categories: vec![2],
                nsfw: Nsfw {
                    all: true,
                    mixed: true,
                    library: true,
                    updates: true,
                    history: true,
                    downloaded: true,
                    sources: true,
                    extensions: true,
                    bookmarks: true,
                },
                nsfw_sources: vec!["5".into(), "6".into()],
                mixed_sources: vec!["7".into()],
                source_ratings: [
                    ("komga-2".into(), crate::store::SourceRating::Mixed),
                    ("komga-3".into(), crate::store::SourceRating::Nsfw),
                ]
                .into(),
                nsfw_categories: vec![2, 1],
                library_sort: crate::store::LibrarySort::DateAdded,
                library_group: crate::store::LibraryGroup::Tag,
                library_sort_asc: false,
                category_sorts: [
                    (1, (crate::store::LibrarySort::LatestChapter, true)),
                    (2, (crate::store::LibrarySort::UnreadChapters, false)),
                ]
                .into(),
                category_tab_order: vec![
                    crate::store::DEFAULT_CATEGORY,
                    1,
                    crate::store::ALL_CATEGORY,
                    2,
                ],
                library_random_seed: 42,
                library_filters: crate::store::LibraryFilters {
                    downloaded: crate::store::TriState::Include,
                    unread: crate::store::TriState::Exclude,
                    started: crate::store::TriState::Include,
                    bookmarked: crate::store::TriState::Exclude,
                    completed: crate::store::TriState::Exclude,
                    tracked: crate::store::TriState::Include,
                    suggestive: crate::store::TriState::Exclude,
                },
                library_display_mode: crate::store::LibraryDisplayMode::CompactGrid,
                library_badges: crate::store::LibraryBadges {
                    unread: false,
                    downloaded: true,
                    local: false,
                    language: true,
                },
                library_source_buttons: true,
                library_source_buttons_pinned_only: true,
                hide_continue_reading: true,
                start_on: "history".into(),
                hide_komga_source_name: true,
            },
            sync: Config {
                host: "http://sync".into(),
                key: "k".into(),
                device_id: "d".into(),
                cursor: 15,
                v1_etag: "e".into(),
                options: SyncOptions {
                    library_entries: false,
                    categories: false,
                    chapters: false,
                    tracking: false,
                    history: false,
                },
            },
            repos: vec![Repo {
                url: "https://r.example/index.json".into(),
                name: "R".into(),
                key: "ab".repeat(32),
            }],
            categories: vec![Category {
                name: "Reading".into(),
                order: 1,
                flags: 2,
                uid: 3,
                version: 4,
                modified: 5,
            }],
            categories_changed: true,
            deleted_categories: vec!["Old".into(), "Older".into()],
            pending_deleted_category_uids: vec![9, 10],
            renamed_categories: vec![2],
            trackers: [(
                1,
                Login {
                    access: "a".into(),
                    refresh: "r".into(),
                    expires: 16,
                    user: "u".into(),
                    user_id: 17,
                    score_format: "POINT_100".into(),
                },
            )]
            .into(),
        }
    }

    #[test]
    fn every_field_survives_a_round_trip() {
        let path = dir("full").join("library.db");
        let d = full();
        Db::new(path.clone()).save(d.clone()).unwrap();
        let back = Db::new(path.clone()).load().unwrap().unwrap();
        assert_eq!(
            json_of(&back),
            json_of(&d),
            "a field was not saved, add it to db.rs"
        );
        // And once more through a library that was already loaded, which saves nothing it didn't change.
        let mut db = Db::new(path);
        let loaded = db.load().unwrap().unwrap();
        assert_eq!(db.save(loaded).unwrap(), 0);
    }

    fn json_of(d: &Data) -> Value {
        serde_json::to_value(d).unwrap()
    }

    #[test]
    fn everything_survives_a_round_trip_including_repeated_keys() {
        let path = dir("round").join("library.db");
        let d = data();
        Db::new(path.clone()).save(d.clone()).unwrap();
        let back = Db::new(path).load().unwrap().unwrap();
        assert_eq!(json_of(&back), json_of(&d));
        assert_eq!(back.series.len(), 4);
        assert_eq!(back.series[3].chapters.len(), 2);
    }

    #[test]
    fn a_save_writes_only_what_changed() {
        let path = dir("incremental").join("library.db");
        let mut db = Db::new(path.clone());
        let d = data();
        assert!(db.save(d.clone()).unwrap() > 0);
        assert_eq!(db.save(d.clone()).unwrap(), 0, "nothing changed");

        // A reload must not look changed either.
        let mut db = Db::new(path);
        let mut d = db.load().unwrap().unwrap();
        assert_eq!(
            db.save(d.clone()).unwrap(),
            0,
            "a loaded library saves nothing"
        );

        // Reading on rewrites one small row and leaves the chapter list alone.
        d.series[0].progress.as_mut().unwrap().page = 3;
        assert_eq!(db.save(d.clone()).unwrap(), 1);

        // A new chapter list writes that list, and the row only if the series itself changed.
        d.series[1].chapters = Arc::new(vec![json!({ "url": "/b/c9" })]);
        assert_eq!(db.save(d.clone()).unwrap(), 1);

        // A setting is one row too.
        d.zoom = Some(2.0);
        assert_eq!(db.save(d.clone()).unwrap(), 1);

        // Removing a series removes its row and its chapters.
        d.series.remove(1);
        assert_eq!(
            db.save(d.clone()).unwrap(),
            1 + 2,
            "the row, then the two series after it move up"
        );
        let back = Db::new(db.path.clone()).load().unwrap().unwrap();
        assert_eq!(json_of(&back), json_of(&d));
    }

    #[test]
    fn moving_a_series_only_updates_its_position() {
        let path = dir("order").join("library.db");
        let mut db = Db::new(path.clone());
        let mut d = data();
        db.save(d.clone()).unwrap();
        d.series.swap(0, 1);
        assert_eq!(db.save(d.clone()).unwrap(), 2);
        let back = Db::new(path).load().unwrap().unwrap();
        assert_eq!(back.series[0].url(), "/b");
        assert_eq!(back.series[1].url(), "/a");
    }

    #[test]
    fn a_backup_reads_back_the_same_and_replaces_the_last_one() {
        let d = dir("backup");
        let (path, copy) = (d.join("library.db"), d.join("library.db.bak"));
        let mut db = Db::new(path.clone());
        let mut data = data();
        db.save(data.clone()).unwrap();
        backup(&path, &copy).unwrap();
        data.zoom = Some(3.0);
        db.save(data.clone()).unwrap();
        backup(&path, &copy).unwrap();
        let back = Db::new(copy).load().unwrap().unwrap();
        assert_eq!(json_of(&back), json_of(&data));
        assert!(!d.join("library.db.bak.new").exists());
    }

    /// A real layout 2 file, kept so a change to the tables that forgets its upgrade step fails here instead of for people who already have one.
    fn layout_2() -> PathBuf {
        let copy = dir("layout2").join("library.db");
        std::fs::copy(
            concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/layout2.db"),
            &copy,
        )
        .unwrap();
        copy
    }

    #[test]
    fn custom_cover_round_trips_and_can_be_cleared() {
        let path = dir("custom-cover").join("library.db");
        let mut db = Db::new(path.clone());
        let mut d = data();
        d.series[0].custom_cover = Some("abc123.png".into());
        db.save(d).unwrap();
        let back = Db::new(path.clone()).load().unwrap().unwrap();
        assert_eq!(back.series[0].custom_cover.as_deref(), Some("abc123.png"));
        let mut db = Db::new(path.clone());
        let mut loaded = db.load().unwrap().unwrap();
        loaded.series[0].custom_cover = None;
        db.save(loaded).unwrap();
        let back = Db::new(path).load().unwrap().unwrap();
        assert_eq!(back.series[0].custom_cover, None);
    }

    #[test]
    fn a_layout_2_database_still_loads() {
        let path = layout_2();
        let mut db = Db::new(path.clone());
        let back = db
            .load()
            .expect("add an upgrade step to MIGRATIONS for the change to the tables")
            .unwrap();
        let mut expected = full();
        // Settings added since the file was written
        expected.prefs.pinned.clear();
        expected.prefs.remove_after_read = false;
        expected.prefs.remove_bookmarked = false;
        expected.prefs.remove_after_read_offset = 0;
        expected.prefs.remove_exclude_categories.clear();
        expected.prefs.auto_download_unread_only = false;
        expected.prefs.auto_update_track = false;
        expected.prefs.auto_update_track_on_mark_read = crate::store::AutoTrackOnMarkRead::Never;
        expected.prefs.no_smart_track_sync = false;
        expected.prefs.track_on_add = false;
        expected.prefs.auto_download_include.clear();
        expected.prefs.auto_download_exclude.clear();
        expected.prefs.library_update_interval_hours = 0;
        expected.prefs.library_update_check = 0;
        expected.prefs.background_skip_busy = true;
        expected.prefs.sync_on_focus = false;
        expected.prefs.close_to_tray = false;
        expected.prefs.library_update_include.clear();
        expected.prefs.library_update_exclude.clear();
        expected.prefs.update_skip_unread = false;
        expected.prefs.update_skip_unstarted = false;
        expected.prefs.update_skip_completed = false;
        expected.prefs.hide_updates_badge = false;
        expected.prefs.update_notifications = false;
        expected.prefs.download_slots = 0;
        expected.prefs.download_speed_limit = 0;
        expected.prefs.download_ahead = 0;
        expected.prefs.download_filename_hash = false;
        expected.renamed_categories.clear();
        expected.prefs.double_page = false;
        expected.prefs.page_layout = crate::store::PageLayout::Single;
        expected.prefs.invert_double_pages = false;
        expected.prefs.navigate_to_pan = true;
        expected.prefs.double_tap_anim_speed = crate::store::DoubleTapAnimSpeed::Normal;
        expected.prefs.preload_size = 4;
        expected.prefs.folder_per_manga = false;
        expected.prefs.show_reading_mode = true;
        expected.prefs.webtoon_double_tap_zoom = true;
        expected.prefs.webtoon_disable_zoom_out = false;
        expected.prefs.split_wide_vertical = false;
        expected.prefs.split_wide_vertical_invert = false;
        expected.prefs.detect_webtoons = true;
        expected.prefs.autoscroll_interval_tenths = 30;
        expected.prefs.smooth_auto_scroll = true;
        expected.prefs.page_gap = 0;
        expected.prefs.wheel_percent = None;
        expected.prefs.skip_hidden_scanlators = false;
        expected.prefs.scrubber_position = crate::store::ScrubberPosition::Auto;
        expected.prefs.scrubber_height_pct = 0;
        expected.prefs.tap_zones = crate::store::TapZonePreset::RightAndLeft;
        expected.prefs.tap_zones_seen = false;
        expected.prefs.vertical_tap_zones = None;
        expected.prefs.tap_invert = Default::default();
        expected.prefs.vertical_tap_invert = Default::default();
        expected.prefs.tap_zones_always_show = false;
        expected.prefs.custom_tap_zones.clear();
        (
            expected.prefs.split_wide_pages,
            expected.prefs.split_wide_invert,
        ) = (false, false);
        (
            expected.prefs.crop_borders_paged,
            expected.prefs.crop_borders_vertical,
        ) = (false, false);
        expected.prefs.allow_screen_sleep = false;
        expected.prefs.skip_read = false;
        expected.prefs.skip_filtered = true;
        expected.prefs.skip_dupe = false;
        expected.prefs.wheel_turn_pages = false;
        expected.prefs.wheel_turn_sensitivity = 100;
        expected.prefs.wheel_turn_invert = false;
        expected.prefs.page_transitions = true;
        expected.prefs.show_chapter_transition = true;
        expected.prefs.reader_bar_position = crate::store::ReaderBarPosition::Bottom;
        expected.prefs.reader_bar_width = 0;
        expected.prefs.reader_bar_height = 0;
        expected.prefs.reader_bar_vertical_width = 0;
        expected.prefs.reader_bar_vertical_height = 0;
        expected.prefs.reader_bar_hidden.clear();
        expected.prefs.sidebar_icons = crate::store::default_sidebar_icons();
        expected.prefs.window_maximized = false;
        expected.prefs.window_rect = None;
        expected.prefs.category_dial = false;
        expected.prefs.categorized_display = false;
        expected.prefs.category_sorts.clear();
        expected.prefs.category_tab_order.clear();
        expected.prefs.density = crate::store::Density::Touch;
        expected.prefs.theme_mode = crate::store::ThemeMode::System;
        expected.prefs.app_theme.clear();
        expected.prefs.pure_black = false;
        expected.prefs.custom_theme = Default::default();
        expected.prefs.reader_filter = Default::default();
        expected.prefs.reader_background = Default::default();
        expected.prefs.hide_cover_hero = false;
        expected.prefs.cover_source_icon = false;
        expected.prefs.reader_zoom = None;
        (
            expected.prefs.download_sources,
            expected.prefs.download_pages,
        ) = (None, None);
        expected.prefs.last_chapter_check = 0;
        expected.prefs.launch_check_off = false;
        expected.prefs.ext_updates_off = false;
        expected.prefs.nsfw.bookmarks = false;
        expected.prefs.last_ext_update_check = 0;
        expected.prefs.paused_sources.clear();
        expected.prefs.paused_categories.clear();
        expected.prefs.auto_by_category = false;
        expected.prefs.auto_categories.clear();
        expected.prefs.show_page_number = false;
        expected.prefs.page_number_position = Default::default();
        expected.prefs.image_scale = Default::default();
        expected.prefs.webtoon_side_padding = 0;
        (
            expected.prefs.migrate_skip_chapters,
            expected.prefs.migrate_skip_categories,
            expected.prefs.migrate_delete_downloads,
        ) = (false, false, false);
        expected.prefs.library_sort = crate::store::LibrarySort::LastRead;
        expected.prefs.library_group = crate::store::LibraryGroup::Default;
        expected.prefs.library_sort_asc = false;
        expected.prefs.library_random_seed = 0;
        expected.prefs.library_filters = Default::default();
        expected.prefs.library_display_mode = Default::default();
        expected.prefs.library_badges = Default::default();
        expected.prefs.incognito = false;
        expected.prefs.disabled_sources.clear();
        expected.prefs.disabled_repos.clear();
        expected.prefs.incognito_extensions.clear();
        expected.prefs.untrusted_extensions.clear();
        expected.prefs.verbose_logging = false;
        expected.prefs.custom_user_agent.clear();
        expected.prefs.doh_provider = crate::store::DohProvider::Off;
        expected.prefs.doh_custom_url.clear();
        expected.prefs.doh_bootstrap.clear();
        expected.prefs.solver_enabled = true;
        expected.prefs.solver_timeout_secs = 60;
        expected.prefs.torrserver_enabled = true;
        expected.prefs.torrserver_port = crate::torrserver::DEFAULT_PORT;
        expected.prefs.content_filter = crate::store::ContentFilter::Mixed;
        expected.prefs.content_filter_installed = false;
        expected.prefs.zoom_start = crate::store::ZoomStartPosition::Automatic;
        expected.prefs.flash_on_page_change = false;
        expected.prefs.flash_duration_ms = 250;
        expected.prefs.flash_interval = 1;
        expected.prefs.flash_color = crate::store::FlashColor::Black;
        expected.prefs.long_tap_menu = true;
        expected.prefs.export_dir.clear();
        expected.prefs.library_source_buttons = false;
        expected.prefs.library_source_buttons_pinned_only = false;
        expected.prefs.hide_continue_reading = false;
        expected.prefs.start_on.clear();
        expected.prefs.hide_komga_source_name = false;
        expected.prefs.source_ratings.clear();
        expected.sync.options = Default::default();
        expected.pending_deleted_category_uids.clear();
        expected.categories[0].modified = 0;
        for l in expected.trackers.values_mut() {
            l.score_format.clear();
        }
        let s = &mut expected.series[0];
        s.reading_mode = Default::default();
        s.custom_info = None;
        s.reader_zoom = None;
        s.auto_download = None;
        s.custom_cover = None;
        s.page_bookmarks.clear();
        s.chapter_progress.clear();
        if let Some(p) = &s.progress {
            s.chapter_progress.insert(
                p.chapter_url.clone(),
                ChapterProgress {
                    page: p.page,
                    pages: p.pages,
                },
            );
        }
        assert_eq!(
            json_of(&back),
            json_of(&expected),
            "layout 2 holds the library full() built then, update this if full() grew a field the old file can't have"
        );
        assert_eq!(db.save(back).unwrap(), 0, "a loaded library saves nothing");
        let version: i64 = Connection::open(&path)
            .unwrap()
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            version,
            FIRST + MIGRATIONS.len() as i64,
            "the file is marked as upgraded"
        );
    }

    /// Run once to make testdata/layout2.db again. Don't, unless layout 2 itself changes: its point is to be the old file.
    #[test]
    #[ignore]
    fn write_the_layout_2_fixture() {
        let (src, out) = (
            dir("fixture").join("library.db"),
            concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/layout2.db"),
        );
        Db::new(src.clone()).save(full()).unwrap();
        let _ = std::fs::remove_file(out);
        Connection::open(&src)
            .unwrap()
            .execute("VACUUM INTO ?1", params![out])
            .unwrap();
    }

    #[test]
    fn an_older_layout_is_upgraded_in_place_without_losing_anything() {
        let path = dir("upgrade").join("library.db");
        Db::new(path.clone()).save(full()).unwrap();
        let steps = [
            "ALTER TABLE series ADD COLUMN note TEXT NOT NULL DEFAULT 'none'",
            "CREATE INDEX series_source ON series(source)",
        ];
        let mut conn = Connection::open(&path).unwrap();
        conn.pragma_update(None, "user_version", FIRST).unwrap();
        prepare(&mut conn, &steps).unwrap();
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, FIRST + 2);
        let note: String = conn
            .query_row("SELECT note FROM series", [], |r| r.get(0))
            .unwrap();
        assert_eq!(note, "none", "old rows get the default");
        assert_eq!(
            conn.query_row("SELECT count(*) FROM marks", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            6,
            "the other tables are untouched"
        );
        prepare(&mut conn, &steps).unwrap();
        let again: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(again, FIRST + 2, "a second launch runs nothing");
    }

    #[test]
    fn a_step_that_fails_changes_nothing() {
        let path = dir("failing").join("library.db");
        Db::new(path.clone()).save(full()).unwrap();
        let mut conn = Connection::open(&path).unwrap();
        conn.pragma_update(None, "user_version", FIRST).unwrap();
        let steps =
            ["ALTER TABLE series ADD COLUMN half TEXT; ALTER TABLE nothing_here ADD COLUMN x TEXT"];
        assert!(prepare(&mut conn, &steps).is_err());
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, FIRST, "still the old layout");
        assert!(
            conn.query_row("SELECT half FROM series", [], |r| r.get::<_, String>(0))
                .is_err(),
            "and the first half of the step was undone"
        );
    }

    #[test]
    fn a_file_from_another_nano_is_refused() {
        let path = dir("other").join("library.db");
        Db::new(path.clone()).save(full()).unwrap();
        let mut conn = Connection::open(&path).unwrap();
        conn.pragma_update(None, "user_version", FIRST + 5).unwrap();
        assert!(
            prepare(&mut conn, &[]).is_err(),
            "newer than this Nano knows"
        );
        conn.pragma_update(None, "user_version", 0).unwrap();
        assert!(
            prepare(&mut conn, &[]).is_err(),
            "the unnumbered layout from before layout 2"
        );
    }

    #[test]
    fn no_database_means_nothing_to_load() {
        assert!(
            Db::new(dir("none").join("library.db"))
                .load()
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn save_background_update_updates_only_chapters_and_timestamp() {
        let path = dir("bg-upd").join("library.db");
        let original = full();
        Db::new(path.clone()).save(original.clone()).unwrap();

        let new_chapters = vec![
            serde_json::json!({ "url": "/full/c2", "name": "Ch.2" }),
            serde_json::json!({ "url": "/full/c1", "name": "Ch.1", "scanlator": "Group" }),
        ];
        save_background_update(
            &path,
            987_654_321,
            &[("9".into(), "/full".into(), new_chapters.clone())],
        )
        .unwrap();

        let loaded = Db::new(path).load().unwrap().unwrap();
        assert_eq!(loaded.prefs.library_update_check, 987_654_321);
        assert_eq!(
            loaded.series[0].chapters.as_slice(),
            new_chapters.as_slice()
        );
        assert!(loaded.series[0].progress == original.series[0].progress);
        assert_eq!(loaded.series[0].marks, original.series[0].marks);
        assert_eq!(loaded.series[0].categories, original.series[0].categories);
        assert!(loaded.series[0].sync.is_some());
    }

    #[test]
    fn legacy_vertical_reader_bar_size_migrates_when_vertical_keys_missing() {
        let path = dir("legacy-bar").join("library.db");
        Db::new(path.clone()).save(full()).unwrap();
        let conn = Connection::open(&path).unwrap();
        conn.execute("DELETE FROM settings WHERE key IN ('reader_bar_vertical_width', 'reader_bar_vertical_height')", [])
            .unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('reader_bar_position', 'right')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('reader_bar_width', 80)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('reader_bar_height', 420)",
            [],
        )
        .unwrap();
        drop(conn);

        let loaded = Db::new(path).load().unwrap().unwrap();
        assert_eq!(
            loaded.prefs.reader_bar_position,
            crate::store::ReaderBarPosition::Right
        );
        assert_eq!(loaded.prefs.reader_bar_width, 0);
        assert_eq!(loaded.prefs.reader_bar_height, 0);
        assert_eq!(loaded.prefs.reader_bar_vertical_width, 80);
        assert_eq!(loaded.prefs.reader_bar_vertical_height, 420);
        assert_eq!(loaded.prefs.reader_bar_size(), (80, 420));
    }

    #[test]
    fn touch7_density_survives_round_trip() {
        let path = dir("touch7").join("library.db");
        let mut d = full();
        d.prefs.density = crate::store::Density::Touch7;
        Db::new(path.clone()).save(d).unwrap();
        let loaded = Db::new(path).load().unwrap().unwrap();
        assert_eq!(loaded.prefs.density, crate::store::Density::Touch7);
    }
}
