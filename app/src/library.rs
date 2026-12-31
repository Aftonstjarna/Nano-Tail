//! The library screen: what you're reading, your saved series, and their new chapters.

use crate::browse::OpenManga;
use crate::covers::{CARD_H, CARD_W, Covers, Fetch, cover, grid};
use crate::images::ImageCache;
use crate::registry::Registry;
use crate::store::{
    LibraryBadges, LibraryDisplayMode, LibraryFilters, LibraryGroup, LibrarySort, Prefs, Series,
    Store, TriState, ago, now_ms,
};
use crate::u;
use crate::{Source, heading, pill};
use gpui::{
    AnimationExt, App, ClickEvent, Div, MouseButton, MouseDownEvent, Pixels, Point, Task, px,
};
use gpui::{
    AnyElement, AppContext, Context, Entity, EventEmitter, FontWeight, InteractiveElement,
    IntoElement, ListAlignment, ListState, ParentElement, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, StyledImage, Subscription, Window, div, list, point,
    prelude::FluentBuilder, relative, rgb,
};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

static BAR: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Room the selection bar takes at the bottom of the window, or 0.
pub fn bar_room() -> f32 {
    BAR.load(std::sync::atomic::Ordering::Relaxed) as f32
}
/// How many recent chapters the Updates page lists.
const UPDATES: usize = 100;
const CONTINUE_READING_SIZE: usize = 10;
/// Failures in a row before a check gives up on a source.
const TRIES: usize = 3;

/// A source that failed during a check
#[derive(Clone)]
struct Failing {
    id: String,
    name: String,
    /// Failures in a row
    run: usize,
    error: String,
    /// Addresses of its series that weren't checked
    left: Vec<String>,
}

impl Failing {
    /// Whether to skip this series, noting it if so
    fn skips(all: &mut [Failing], source: &str, url: &str) -> bool {
        let Some(f) = all.iter_mut().find(|f| f.id == source && f.run >= TRIES) else {
            return false;
        };
        f.left.push(url.into());
        true
    }

    fn note(all: &mut Vec<Failing>, id: &str, name: &str, url: &str, error: Option<&str>) {
        let i = all.iter().position(|f| f.id == id).unwrap_or_else(|| {
            all.push(Failing {
                id: id.into(),
                name: name.into(),
                run: 0,
                error: String::new(),
                left: vec![],
            });
            all.len() - 1
        });
        match error {
            // A removed series says nothing about the site
            Some(e) if !e.contains("HTTP error 404") && !e.contains("HTTP error 410") => {
                all[i].run += 1;
                all[i].error = e.into();
                all[i].left.push(url.into());
            }
            _ => all[i].run = 0,
        }
    }
}

#[derive(Clone)]
struct DraggedTab(i64);

pub struct Resume {
    pub source: Source,
    pub manga: Value,
    pub chapters: Arc<Vec<Value>>,
    pub index: usize,
    pub page: usize,
}

pub struct Shared(pub Entity<Library>);
impl gpui::Global for Shared {}

/// Re-runs the library update check from anywhere, e.g. Settings → Updates.
pub fn refresh(cx: &mut gpui::App) {
    if let Some(shared) = cx.try_global::<Shared>() {
        let library = shared.0.clone();
        library.update(cx, |library, cx| library.check_for_updates(true, cx));
    }
}

/// Clears decoded/disk covers and refreshes cover URLs for library series from their sources.
pub fn refresh_covers(cx: &mut gpui::App) -> usize {
    crate::covers::clear_cache();
    let Some(shared) = cx.try_global::<Shared>().map(|s| s.0.clone()) else {
        return 0;
    };
    let (store, targets) = shared.update(cx, |library, cx| {
        library.covers.reset();
        let evicted = library.cache.update(cx, |c, _| c.clear());
        crate::drop_images(cx, None, evicted);
        cx.notify();
        let registry = library.registry.read(cx);
        let targets: Vec<(Source, Value)> = library
            .store
            .read(cx)
            .library()
            .iter()
            .filter(|s| s.source != crate::local::ID)
            .filter_map(|s| Some((registry.source(&s.source)?, s.manga.clone())))
            .collect();
        (library.store.clone(), targets)
    });
    let count = targets.len();
    if count == 0 {
        return 0;
    }
    cx.spawn(async move |cx| {
        for (source, manga) in targets {
            let Ok(v) = source
                .call(cx, "update", json!({ "manga": manga, "chapters": [], "needsDetails": true, "needsChapters": false }))
                .await
            else {
                continue;
            };
            let Some(thumb) = v["manga"]["thumbnailUrl"].as_str().filter(|t| !t.trim().is_empty()).map(str::to_string) else {
                continue;
            };
            let _ = cx.update(|cx| {
                store.update(cx, |store, cx| {
                    let url = manga["url"].as_str().unwrap_or_default();
                    if store.get(&source.id, url).is_none() {
                        return;
                    }
                    store.update(&source.id, &source.name, &manga, cx, |s| {
                        if let Some(obj) = s.manga.as_object_mut() {
                            obj.insert("thumbnailUrl".into(), Value::String(thumb));
                        }
                    });
                });
                shared.update(cx, |_, cx| cx.notify());
            });
        }
    })
    .detach();
    count
}

/// Refreshes manga titles (and details) across installed library series from their sources.
pub fn update_library_titles(cx: &mut gpui::App) -> usize {
    let Some(shared) = cx.try_global::<Shared>().map(|s| s.0.clone()) else {
        return 0;
    };
    let (store, targets) = shared.update(cx, |library, cx| {
        let registry = library.registry.read(cx);
        let targets: Vec<(Source, Value)> = library
            .store
            .read(cx)
            .library()
            .iter()
            .filter(|s| s.source != crate::local::ID)
            .filter_map(|s| Some((registry.source(&s.source)?, s.manga.clone())))
            .collect();
        (library.store.clone(), targets)
    });
    let count = targets.len();
    if count == 0 {
        return 0;
    }
    cx.spawn(async move |cx| {
        for (source, manga) in targets {
            let Ok(v) = source
                .call(cx, "update", json!({ "manga": manga, "chapters": [], "needsDetails": true, "needsChapters": false }))
                .await
            else {
                continue;
            };
            let Some(fresh) = v["manga"].as_object().cloned() else {
                continue;
            };
            let Some(title) = fresh.get("title").and_then(|t| t.as_str()).map(str::trim).filter(|t| !t.is_empty()).map(str::to_string) else {
                continue;
            };
            let _ = title;
            let _ = cx.update(|cx| {
                store.update(cx, |store, cx| {
                    let url = manga["url"].as_str().unwrap_or_default();
                    if store.get(&source.id, url).is_none() {
                        return;
                    }
                    store.update(&source.id, &source.name, &manga, cx, |s| {
                        s.apply_source_fields(&fresh);
                    });
                });
                shared.update(cx, |_, cx| cx.notify());
            });
        }
    })
    .detach();
    count
}

pub struct GoBrowse;

/// The add or rename dialog for a category. `order` is None when adding.
struct CatEdit {
    order: Option<i64>,
    input: Entity<crate::input::TextInput>,
}

#[derive(Clone, Copy)]
enum Item {
    Heading,
    Shelf,
    UpdatesControls,
    Tabs,
    Controls,
    Empty,
    NoMatch,
    Row(usize),
    Line(usize),
    /// A group header under a non-default grouping, as an index into `groups`.
    Group(usize),
    /// A row of cards within one group: `(group, row)`, the row over that group's items.
    GroupRow(usize, usize),
    /// A day heading on the Updates page, then that day's series.
    Day(usize),
    /// A row of drops from one day, as an index into `drop_rows`.
    Drops(usize),
    /// Extra bottom space for the selection bar.
    Foot,
}

const DISPLAY_MODES: [(LibraryDisplayMode, &str); 4] = [
    (LibraryDisplayMode::ComfortableGrid, "Comfortable"),
    (LibraryDisplayMode::CompactGrid, "Compact"),
    (LibraryDisplayMode::CoverOnlyGrid, "Cover only"),
    (LibraryDisplayMode::List, "List"),
];

fn display_mode_label(mode: LibraryDisplayMode) -> &'static str {
    match mode {
        LibraryDisplayMode::ComfortableGrid => "Comfortable",
        LibraryDisplayMode::CompactGrid => "Compact",
        LibraryDisplayMode::CoverOnlyGrid => "Cover only",
        LibraryDisplayMode::List => "List",
    }
}

/// Whether a library series should be checked during a library update under category and smart rules.
pub(crate) fn should_update_series(
    s: &Series,
    include: &[i64],
    exclude: &[i64],
    skip_unread: bool,
    skip_unstarted: bool,
    skip_completed: bool,
) -> bool {
    let allowed = crate::store::matches_category_scope(&s.categories, include, exclude);
    if !allowed {
        return false;
    }
    if skip_completed && s.manga["status"].as_i64() == Some(2) {
        return false;
    }
    if skip_unread || skip_unstarted {
        let visible = s.visible();
        if !visible.is_empty() {
            let flags = s.read_flags(&visible);
            if skip_unread && flags.iter().any(|&r| !r) {
                return false;
            }
            if skip_unstarted && s.progress.is_none() && !flags.iter().any(|&r| r) {
                return false;
            }
        }
    }
    true
}

/// Filters newly discovered chapters for auto-download according to category scope, unread-only,
/// and the updated scanlator visibility, ordered oldest-first.
/// Counts newly added unread chapters from visible scanlators; returns 0 on an initial fetch.
pub(crate) fn count_new_unread_chapters(s: &Series, new_chapters: &[Value]) -> usize {
    if s.chapters.is_empty() {
        return 0;
    }
    let known: std::collections::HashSet<&str> = s
        .chapters
        .iter()
        .filter_map(|c| c["url"].as_str())
        .filter(|u| !u.is_empty())
        .collect();
    new_chapters
        .iter()
        .filter(|c| {
            let Some(url) = c["url"].as_str().filter(|u| !u.is_empty()) else {
                return false;
            };
            if known.contains(url) || s.marks.get(url) == Some(&true) {
                return false;
            }
            if s.scanlators_chosen {
                let group = c["scanlator"].as_str().unwrap_or_default();
                if s.hidden_scanlators.iter().any(|h| h == group) {
                    return false;
                }
            }
            true
        })
        .count()
}

pub(crate) fn new_chapters_for_download(
    s: &Series,
    chapters: &[Value],
    auto: bool,
    unread_only: bool,
    include: &[i64],
    exclude: &[i64],
) -> Vec<Value> {
    let known: std::collections::HashSet<String> = s
        .chapters
        .iter()
        .filter_map(|c| c["url"].as_str().map(str::to_string))
        .collect();
    // Only when the list was known before, or a first check would download everything.
    if !auto
        || !s.in_library
        || known.is_empty()
        || !crate::store::matches_category_scope(&s.categories, include, exclude)
    {
        return vec![];
    }
    let fresh: Vec<Value> = chapters
        .iter()
        .filter(|c| {
            let url = c["url"].as_str().unwrap_or_default();
            !known.contains(url) && (!unread_only || !s.marks.get(url).copied().unwrap_or(false))
        })
        .cloned()
        .collect();
    if fresh.is_empty() {
        return vec![];
    }
    let mut updated = s.clone();
    updated.chapters = Arc::new(chapters.to_vec());
    let visible = updated.visible();
    fresh
        .into_iter()
        .filter(|c| visible.iter().any(|v| v["url"] == c["url"]))
        .rev()
        .collect()
}

fn unread_updates_in<'a>(series: impl Iterator<Item = &'a Series>) -> usize {
    let mut updates: Vec<(i64, bool)> = series
        .flat_map(|s| {
            let visible = s.visible();
            let flags = s.read_flags(&visible);
            visible
                .into_iter()
                .zip(flags)
                .take(UPDATES)
                .filter_map(|(c, read)| Some((c["dateUpload"].as_i64().filter(|d| *d > 0)?, !read)))
                .collect::<Vec<_>>()
        })
        .collect();
    updates.sort_by_key(|u| -u.0);
    updates
        .into_iter()
        .take(UPDATES)
        .filter(|(_, unread)| *unread)
        .count()
}

/// How many recent library chapters on the Updates feed are still unread.
pub fn unread_updates_count(store: &Store) -> usize {
    unread_updates_in(
        store
            .library()
            .into_iter()
            .filter(|s| !store.hides_series(crate::store::Area::Updates, s)),
    )
}

fn matches_library_query(s: &Series, query: &str) -> bool {
    let tokens: Vec<String> = query.split_whitespace().map(|t| t.to_lowercase()).collect();
    if tokens.is_empty() {
        return true;
    }
    let haystack = format!(
        "{} {} {} {} {}",
        s.title(),
        s.source_name,
        s.manga["author"].as_str().unwrap_or_default(),
        s.manga["artist"].as_str().unwrap_or_default(),
        s.manga["genre"].as_str().unwrap_or_default(),
    )
    .to_lowercase();
    tokens.iter().all(|t| haystack.contains(t))
}

/// The sort modes the library offers, in menu order.
const SORTS: [LibrarySort; 10] = [
    LibrarySort::LastRead,
    LibrarySort::LatestChapter,
    LibrarySort::MostNew,
    LibrarySort::UnreadChapters,
    LibrarySort::Title,
    LibrarySort::TotalChapters,
    LibrarySort::LastUpdate,
    LibrarySort::DateAdded,
    LibrarySort::TrackerScore,
    LibrarySort::Random,
];

fn sort_label(sort: LibrarySort) -> &'static str {
    match sort {
        LibrarySort::LastRead => "Last read",
        LibrarySort::LatestChapter => "Latest chapter",
        LibrarySort::MostNew => "Most new",
        LibrarySort::UnreadChapters => "Unread chapters",
        LibrarySort::Title => "Title",
        LibrarySort::TotalChapters => "Total chapters",
        LibrarySort::LastUpdate => "Last update",
        LibrarySort::DateAdded => "Date added",
        LibrarySort::TrackerScore => "Tracker score",
        LibrarySort::Random => "Random",
    }
}

/// The direction marker shown on the active sort and the button: ↻ has no direction.
fn sort_arrow(sort: LibrarySort, asc: bool) -> &'static str {
    if sort == LibrarySort::Random {
        "↻"
    } else if asc {
        "↑"
    } else {
        "↓"
    }
}

/// Orders two series by total unread chapter count, keeping 0-unread series at the bottom
/// in both ascending (fewest unread first) and descending (most unread first) directions.
fn compare_unread_chapters(a: usize, b: usize, asc: bool) -> std::cmp::Ordering {
    match (a, b) {
        (x, y) if x == y => std::cmp::Ordering::Equal,
        (0, _) => std::cmp::Ordering::Greater,
        (_, 0) => std::cmp::Ordering::Less,
        (x, y) if asc => x.cmp(&y),
        (x, y) => y.cmp(&x),
    }
}

/// Orders two series by latest chapter timestamp (`0` = undated), keeping undated series
/// last in both ascending and descending directions.
fn compare_latest_chapter(a: i64, b: i64, asc: bool) -> std::cmp::Ordering {
    match (a <= 0, b <= 0) {
        (true, true) => std::cmp::Ordering::Equal,
        (true, false) => std::cmp::Ordering::Greater,
        (false, true) => std::cmp::Ordering::Less,
        (false, false) => {
            if asc {
                a.cmp(&b)
            } else {
                b.cmp(&a)
            }
        }
    }
}

fn category_header_counts(
    series: &[Series],
    stats: &[crate::store::Stats],
    category: Option<i64>,
) -> (usize, usize) {
    series
        .iter()
        .zip(stats.iter())
        .filter(|(s, _)| category.is_none_or(|c| crate::store::in_category(&s.categories, c)))
        .fold((0, 0), |(count, unread), (_, st)| {
            (count + 1, unread + st.unread)
        })
}

/// The sort in force for the selected category. With categorized display on, a category's own
/// sort wins and falls back to the global one when it has none set.
fn effective_sort(p: &Prefs, category: Option<i64>) -> (LibrarySort, bool) {
    if p.categorized_display {
        if let Some(order) = category {
            if let Some(&(sort, asc)) = p.category_sorts.get(&order) {
                return (sort, asc);
            }
        }
    }
    (p.library_sort, p.library_sort_asc)
}

/// The grouping modes the library offers, in menu order.
const GROUPS: [LibraryGroup; 6] = [
    LibraryGroup::Default,
    LibraryGroup::Source,
    LibraryGroup::Tag,
    LibraryGroup::Status,
    LibraryGroup::TrackStatus,
    LibraryGroup::Ungrouped,
];

fn group_label(group: LibraryGroup) -> &'static str {
    match group {
        LibraryGroup::Default => "Default",
        LibraryGroup::Source => "Source",
        LibraryGroup::Tag => "Tag",
        LibraryGroup::Status => "Status",
        LibraryGroup::TrackStatus => "Track status",
        LibraryGroup::Ungrouped => "Ungrouped",
    }
}

/// The publication status label for `manga["status"]`.
fn status_label(status: i64) -> &'static str {
    match status {
        1 => "Ongoing",
        2 => "Completed",
        3 => "Licensed",
        4 => "Publishing finished",
        5 => "Cancelled",
        6 => "On hiatus",
        _ => "Unknown",
    }
}

/// The display order Animetail uses for publication status groups.
fn status_order(status: i64) -> i64 {
    match status {
        1 => 0, // Ongoing
        3 => 1, // Licensed
        5 => 2, // Cancelled
        6 => 3, // On hiatus
        4 => 4, // Publishing finished
        2 => 5, // Completed
        _ => 6, // Unknown
    }
}

/// A tracker's own status number mapped to a common reading-list state, with the order Animetail
/// groups them in. The per-tracker numbers differ (MangaUpdates counts from zero, Kitsu has no
/// repeating, and so on), so the raw number alone means the wrong thing.
fn track_status(tracker: i64, status: i64) -> Option<(i64, &'static str)> {
    let (order, label) = match tracker {
        1 => match status {
            1 => (0, "Reading"),
            7 => (1, "Repeating"),
            6 => (2, "Plan to read"),
            3 => (3, "On hold"),
            2 => (4, "Completed"),
            4 => (5, "Dropped"),
            _ => return None,
        },
        2 => match status {
            1 => (0, "Reading"),
            6 => (1, "Repeating"),
            5 => (2, "Plan to read"),
            3 => (3, "On hold"),
            2 => (4, "Completed"),
            4 => (5, "Dropped"),
            _ => return None,
        },
        3 => match status {
            1 => (0, "Reading"),
            5 => (2, "Plan to read"),
            3 => (3, "On hold"),
            2 => (4, "Completed"),
            4 => (5, "Dropped"),
            _ => return None,
        },
        7 => match status {
            0 => (0, "Reading"),
            1 => (2, "Plan to read"),
            4 => (3, "On hold"),
            2 => (4, "Completed"),
            3 => (5, "Dropped"),
            _ => return None,
        },
        11 => match status {
            1 => (0, "Reading"),
            6 => (1, "Repeating"),
            5 => (2, "Plan to read"),
            2 => (4, "Completed"),
            4 => (5, "Dropped"),
            _ => return None,
        },
        _ => return None,
    };
    Some((order, label))
}

/// A library group under a non-default grouping: its header name and its members' positions in `shown`.
struct Group {
    name: String,
    items: Vec<usize>,
}

/// Appends `index` to the group named `name`, creating it in first-appearance order.
fn add_to_group(groups: &mut Vec<(String, Vec<usize>)>, name: String, index: usize) {
    match groups.iter_mut().find(|(n, _)| *n == name) {
        Some((_, items)) => items.push(index),
        None => groups.push((name, vec![index])),
    }
}

/// Selects all `members` if any are unselected, or removes all `members` if all are already selected.
/// Returns `true` when members were selected, `false` when deselected.
fn toggle_group_members(selected: &mut BTreeSet<usize>, members: &[usize]) -> bool {
    if members.is_empty() {
        return false;
    }
    if members.iter().all(|i| selected.contains(i)) {
        for i in members {
            selected.remove(i);
        }
        false
    } else {
        for &i in members {
            selected.insert(i);
        }
        true
    }
}

/// A group's header: its name in bold with the member count beside it.
fn group_header(name: &str, count: usize) -> Div {
    div().flex().items_center().gap(u(10.)).child(
        div()
            .flex()
            .items_baseline()
            .gap_2()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(u(17.))
                    .child(name.to_string()),
            )
            .child(
                div()
                    .font_family(crate::fonts::mono())
                    .text_size(u(12.))
                    .text_color(rgb(crate::theme().on_surface_faint))
                    .child(format!("· {count}")),
            ),
    )
}

/// A splitmix64 step, for a deterministic Random shuffle.
fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// A stable pseudo-random key for one series index under a seed, so the Random sort is repeatable.
fn random_key(seed: i64, index: usize) -> u64 {
    splitmix64(splitmix64(seed as u64) ^ (index as u64))
}

/// The filter rows' labels, in panel order.
const FILTER_LABELS: [&str; 7] = [
    "Downloaded",
    "Unread",
    "Started",
    "Bookmarked",
    "Completed",
    "Tracked",
    "Suggestive / Ecchi / NSFW",
];

fn filter_state(filters: LibraryFilters, i: usize) -> TriState {
    match i {
        0 => filters.downloaded,
        1 => filters.unread,
        2 => filters.started,
        3 => filters.bookmarked,
        4 => filters.completed,
        5 => filters.tracked,
        _ => filters.suggestive,
    }
}

fn filter_set(filters: &mut LibraryFilters, i: usize, state: TriState) {
    match i {
        0 => filters.downloaded = state,
        1 => filters.unread = state,
        2 => filters.started = state,
        3 => filters.bookmarked = state,
        4 => filters.completed = state,
        5 => filters.tracked = state,
        _ => filters.suggestive = state,
    }
}

fn is_suggestive_or_nsfw(series: &Series, prefs: &crate::store::Prefs) -> bool {
    if prefs.effective_source_rating(&series.source) == crate::store::SourceRating::Nsfw
        || prefs
            .nsfw_categories
            .iter()
            .any(|&c| crate::store::in_category(&series.categories, c))
    {
        return true;
    }
    const TAGS: [&str; 13] = [
        "suggestive",
        "ecchi",
        "erotica",
        "smut",
        "fanservice",
        "fan service",
        "nsfw",
        "hentai",
        "pornographic",
        "adult",
        "18+",
        "r18",
        "r-18",
    ];
    let matches_tag = |raw: &str| {
        let trimmed = raw
            .split(':')
            .next_back()
            .unwrap_or(raw)
            .trim()
            .to_lowercase();
        TAGS.contains(&trimmed.as_str())
    };
    match &series.manga["genre"] {
        Value::String(s) => s.split(',').any(matches_tag),
        Value::Array(items) => items.iter().filter_map(|v| v.as_str()).any(matches_tag),
        _ => false,
    }
}

fn count_tab_entries(
    series: &[Series],
    matching: &[bool],
    shelves: &[crate::store::Category],
) -> (usize, usize, Vec<usize>) {
    let mut all = 0;
    let mut default = 0;
    let mut counts = vec![0; shelves.len()];
    for (s, &ok) in series.iter().zip(matching.iter()) {
        if !ok {
            continue;
        }
        all += 1;
        if s.categories.is_empty() {
            default += 1;
        } else {
            for (idx, shelf) in shelves.iter().enumerate() {
                if s.categories.contains(&shelf.order) {
                    counts[idx] += 1;
                }
            }
        }
    }
    (all, default, counts)
}

/// The three tri-state choices, in order: Any (Ignore), Only (Include), Not (Exclude).
const TRI_CHOICES: [(TriState, &str); 3] = [
    (TriState::Ignore, "Any"),
    (TriState::Include, "Only"),
    (TriState::Exclude, "Not"),
];

/// One series' chapters that came out on the same day.
struct Drop {
    at: i64,
    day: String,
    series: usize,
    chapters: Vec<usize>,
}

pub struct Library {
    /// The same data drives the Updates page, so new chapters are only checked once.
    pub updates_page: bool,
    page_seen: bool,
    store: Entity<Store>,
    registry: Entity<Registry>,
    cache: Entity<ImageCache>,
    covers: Covers,
    source_icons: Covers,
    source_buttons_seen: (bool, bool, Vec<String>),
    list: ListState,
    /// The list caches row heights, so re-measure after a zoom change.
    zoom_seen: f32,
    items: Vec<Item>,
    cols: usize,
    card_w: f32,
    width: f32,
    /// This frame's library, plus the (series, chapter) pairs for Latest Updates.
    /// The library first, then the series being read if it isn't saved, for the hero.
    series: Vec<Series>,
    library_len: usize,
    updates: Vec<(usize, usize)>,
    drops: Vec<Drop>,
    drop_rows: Vec<Vec<usize>>,
    drop_w: f32,
    checking: Option<(usize, usize)>,
    checked: bool,
    list_override: bool,
    display_mode_seen: LibraryDisplayMode,
    relayout: bool,
    /// Categories, as tabs. `category` is the chosen one's order, `Some(DEFAULT_CATEGORY)` for Default, or `None` for All.
    shelves: Vec<crate::store::Category>,
    tab_order: Vec<i64>,
    show_default: bool,
    category: Option<i64>,
    /// The category tab whose menu is open, and where it was clicked.
    cat_menu: Option<(i64, Point<Pixels>)>,
    cat_edit: Option<CatEdit>,
    dial: Entity<crate::dial::Dial>,
    /// Options for the dial, handed over when the controls are drawn.
    dial_labels: Option<(Vec<String>, usize)>,
    search: Entity<crate::input::TextInput>,
    search_query: String,
    display_open: bool,
    display_closed: Option<std::time::Instant>,
    sort_open: bool,
    sort_closed: Option<std::time::Instant>,
    group_open: bool,
    group_closed: Option<std::time::Instant>,
    filters_open: bool,
    filters_closed: Option<std::time::Instant>,
    controls_sticky: bool,
    controls_h: Pixels,
    kept: usize,
    /// Library indexes after the filter and sort.
    shown: Vec<usize>,
    /// Series grouped under a non-default grouping, each group's members as positions in `shown`.
    groups: Vec<Group>,
    /// Whether the current view is grouped, so a header is drawn above each group.
    grouping: bool,
    /// Indexes into `series` for Continue reading.
    shelf: Vec<usize>,
    shelf_scroll: ScrollHandle,
    shelf_anim: Option<Task<()>>,
    shelf_shape: (bool, bool),
    undo_count: usize,
    /// Bumped whenever the store changes. Rebuilding the library clones every series and chapter, so that only
    /// happens when this or the filter, sort, category or page changes, not on every frame.
    data_gen: u64,
    stats: Vec<crate::store::Stats>,
    /// Number of downloaded chapters for each series, indexed like `series`.
    downloaded_counts: Vec<usize>,
    /// Uppercase source language tag for each series (`""` for local or multi/unknown), indexed like `series`.
    source_langs: Vec<String>,
    built_data: Option<(u64, bool)>,
    built_view: Option<(
        Option<i64>,
        LibrarySort,
        bool,
        i64,
        LibraryFilters,
        LibraryGroup,
        String,
        bool,
    )>,
    disk_seen: u64,
    fresh_total: usize,
    random_picks: usize,
    /// Multi-select mode over the visible library.
    selecting: bool,
    /// Selected series, as indexes into `series`.
    selected: BTreeSet<usize>,
    /// Where the "Move to category" menu was clicked, while selecting.
    move_menu: Option<Point<Pixels>>,
    /// Filter and multi-select state for the Updates page.
    updates_unread_only: bool,
    updates_selecting: bool,
    updates_selected: BTreeSet<(String, String, String)>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<OpenManga> for Library {}
impl EventEmitter<Resume> for Library {}
impl EventEmitter<GoBrowse> for Library {}
impl EventEmitter<crate::sources::OpenSource> for Library {}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ToolbarMetrics {
    bar_gap: f32,
    bar_py: f32,
    search_min_w: f32,
    search_max_w: f32,
    pill_h: f32,
    pill_px: f32,
    pill_gap: f32,
    pill_text: f32,
    chevron: f32,
    sort_fixed_w: Option<f32>,
    sort_max_w: Option<f32>,
}

impl ToolbarMetrics {
    #[cfg(test)]
    fn estimated_single_line_width(self, button_pad_x: f32) -> f32 {
        let sort_w = self.sort_fixed_w.or(self.sort_max_w).unwrap_or(145.);
        let menu_chrome = 2. * self.pill_px + self.pill_gap + self.chevron;
        let filters_w = 58. + menu_chrome;
        let group_w = 88. + menu_chrome;
        let display_w = 122. + menu_chrome;
        let random_w = 48. + 2. * button_pad_x;
        let select_w = 40. + 2. * button_pad_x;
        self.search_min_w
            + filters_w
            + sort_w
            + group_w
            + display_w
            + random_w
            + select_w
            + 6. * self.bar_gap
    }
}

fn toolbar_metrics(density: crate::store::Density) -> ToolbarMetrics {
    match density {
        crate::store::Density::Touch7 => ToolbarMetrics {
            bar_gap: 6.,
            bar_py: 8.,
            search_min_w: 110.,
            search_max_w: 220.,
            pill_h: 38.,
            pill_px: 10.,
            pill_gap: 5.,
            pill_text: 12.5,
            chevron: 12.,
            sort_fixed_w: None,
            sort_max_w: Some(145.),
        },
        crate::store::Density::Touch | crate::store::Density::Classic => ToolbarMetrics {
            bar_gap: 10.,
            bar_py: 12.,
            search_min_w: 140.,
            search_max_w: 220.,
            pill_h: 40.,
            pill_px: 16.,
            pill_gap: 8.,
            pill_text: 13.,
            chevron: 14.,
            sort_fixed_w: Some(200.),
            sort_max_w: None,
        },
    }
}

/// Slides a sideways row of cards by one card. Dropping the task stops the slide.
pub(crate) fn page_shelf<V: 'static>(
    handle: ScrollHandle,
    dir: i32,
    cx: &mut Context<V>,
) -> Option<Task<()>> {
    const EPS: f32 = 1.0;
    const ANIMATION_DURATION: u64 = 16;

    // Jump calculation starts here
    let from = handle.offset().x;
    let max_x = handle.max_offset().x;
    let viewport_left = handle.bounds().left();

    let scrolled = -f32::from(from);

    // Each card's left edge in content coordinates in ascending order (0 for the first card).
    // These don't change as you scroll, so they compare directly with `scrolled`.
    let lefts = (0..handle.children_count())
        .filter_map(|ix| handle.bounds_for_item(ix))
        .map(|b| f32::from(b.left() - viewport_left));

    let target = if dir > 0 {
        // Find the next card to the right
        lefts.clone().find(|l| *l > scrolled + EPS)
    } else {
        // Find the next card to the left
        lefts.filter(|l| *l < scrolled - EPS).max_by(f32::total_cmp)
    };

    let target = target?;
    let to = px(-target).clamp(-max_x, px(0.));

    // If distance to move is less than a pixel, skip animation
    if f32::from(to - from).abs() < 0.5 {
        return None;
    }

    // Animation handling starts here
    let y = handle.offset().y;
    let start = Instant::now();
    let duration = Duration::from_millis(280);

    Some(cx.spawn(async move |this, cx| {
        loop {
            let t = (start.elapsed().as_secs_f32() / duration.as_secs_f32()).min(1.);
            let eased = 1. - (1. - t).powi(3);
            let x = from + (to - from) * eased;

            let alive = this
                .update(cx, |_, cx| {
                    handle.set_offset(point(x, y));
                    cx.notify();
                })
                .is_ok();

            if !alive || t >= 1. {
                break;
            }
            cx.background_executor()
                .timer(Duration::from_millis(ANIMATION_DURATION))
                .await;
        }
    }))
}

/// The arrow at one end of a sideways row, shown while the pointer is over the row's group
pub(crate) fn shelf_arrow(
    id: impl Into<gpui::ElementId>,
    glyph: &'static str,
    left: bool,
    group: impl Into<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    div()
        .absolute()
        .when(left, |d| d.left(u(7.)))
        .when(!left, |d| d.right(u(7.)))
        .top_0()
        .bottom(u(6.))
        .flex()
        .flex_col()
        .justify_center()
        .child(
            div()
                .id(id)
                .size(u(if crate::density().is_touch() {
                    38.
                } else {
                    28.
                }))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .invisible()
                .group_hover(group, |s| s.visible())
                .hover(|s| s.bg(rgb(crate::theme().surface_container_high)))
                .child(
                    div()
                        .text_size(u(22.))
                        .text_color(rgb(crate::theme().on_surface))
                        .child(glyph),
                )
                .on_click(on_click),
        )
}

impl Library {
    pub fn new(
        store: Entity<Store>,
        registry: Entity<Registry>,
        cache: Entity<ImageCache>,
        cx: &mut Context<Self>,
    ) -> Self {
        let dial = gpui::AppContext::new(cx, crate::dial::Dial::new);
        let search = cx.new(|cx| crate::input::TextInput::new("Search library…", cx));
        let downloads = crate::downloads::get(cx);
        let subs = vec![
            cx.observe(&downloads, |this, _, cx| {
                // Progress notifies often, so only redraw when files on disk changed.
                if this.disk_seen != crate::downloads::disk_gen() {
                    cx.notify();
                }
            }),
            cx.subscribe(&dial, |this, _, p: &crate::dial::Picked, cx| {
                this.category = match this.tab_order.get(p.0).copied() {
                    Some(crate::store::ALL_CATEGORY) | None => None,
                    Some(order) => Some(order),
                };
                this.data_gen += 1;
                this.shelf_anim = None;
                this.shelf_scroll.set_offset(Default::default());
                this.relayout = true;
                cx.notify();
            }),
            cx.observe(&search, |this, search, cx| {
                let query = search.read(cx).text.trim().to_string();
                if query != this.search_query {
                    this.search_query = query;
                    this.relayout = true;
                    cx.notify();
                }
            }),
            cx.observe(&store, |this, _, cx| {
                this.data_gen += 1;
                cx.notify();
            }),
            cx.observe(&registry, |this, registry, cx| {
                if registry.read(cx).ready && !this.checked {
                    this.checked = true;
                    if !this.store.read(cx).prefs().launch_check_off {
                        this.check_for_updates(false, cx);
                    }
                }
                cx.notify();
            }),
        ];
        // NANO_LIBRARY=list starts in the list view (for testing).
        let list_override = std::env::var("NANO_LIBRARY").as_deref() == Ok("list");
        let display_mode_seen = if list_override {
            LibraryDisplayMode::List
        } else {
            store.read(cx).prefs().library_display_mode
        };
        let initial_category = store
            .read(cx)
            .prefs()
            .start_on
            .parse::<i64>()
            .ok()
            .filter(|&id| id != crate::store::ALL_CATEGORY);
        Library {
            shelves: vec![],
            tab_order: vec![],
            show_default: true,
            category: initial_category,
            cat_menu: None,
            cat_edit: None,
            dial,
            dial_labels: None,
            search,
            search_query: String::new(),
            display_open: false,
            display_closed: None,
            updates_page: false,
            page_seen: false,
            store,
            registry,
            cache,
            covers: Covers::default(),
            source_icons: Covers::default(),
            source_buttons_seen: (false, false, vec![]),
            zoom_seen: 0.,
            list: ListState::new(0, ListAlignment::Top, u(800.)),
            items: vec![],
            cols: 1,
            card_w: CARD_W,
            width: 0.,
            series: vec![],
            library_len: 0,
            updates: vec![],
            drops: vec![],
            drop_rows: vec![],
            drop_w: 0.,
            checking: None,
            checked: false,
            list_override,
            display_mode_seen,
            relayout: false,
            sort_open: false,
            sort_closed: None,
            group_open: false,
            group_closed: None,
            filters_open: false,
            filters_closed: None,
            controls_sticky: false,
            controls_h: u(64.),
            kept: 0,
            shown: vec![],
            groups: vec![],
            grouping: false,
            shelf: vec![],
            shelf_scroll: ScrollHandle::new(),
            shelf_anim: None,
            shelf_shape: (false, false),
            undo_count: 0,
            data_gen: 0,
            stats: vec![],
            downloaded_counts: vec![],
            source_langs: vec![],
            built_data: None,
            built_view: None,
            disk_seen: 0,
            fresh_total: 0,
            random_picks: 0,
            selecting: false,
            selected: BTreeSet::new(),
            move_menu: None,
            updates_unread_only: false,
            updates_selecting: false,
            updates_selected: BTreeSet::new(),
            _subs: subs,
        }
    }

    pub fn pick_first(&mut self, key: (String, String), cx: &mut Context<Self>) {
        if let Some(i) = self
            .series
            .iter()
            .position(|s| s.source == key.0 && s.url() == key.1)
        {
            self.selecting = true;
            self.selected.clear();
            self.selected.insert(i);
            self.move_menu = None;
            BAR.store(62, std::sync::atomic::Ordering::Relaxed);
            cx.notify();
        }
    }

    pub fn stop_picking(&mut self, cx: &mut Context<Self>) {
        self.selecting = false;
        self.selected.clear();
        self.move_menu = None;
        BAR.store(0, std::sync::atomic::Ordering::Relaxed);
        cx.notify();
    }

    pub fn close_menu(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.display_open = false;
        self.sort_open = false;
        self.group_open = false;
        self.filters_open = false;
        self.cat_menu = None;
        self.move_menu = None;
        cx.notify();
    }

    pub fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.display_open
            || self.sort_open
            || self.group_open
            || self.filters_open
            || self.cat_menu.is_some()
            || self.move_menu.is_some()
        {
            self.close_menu(window, cx);
            return true;
        }
        if self.cat_edit.take().is_some() {
            cx.notify();
            return true;
        }
        if self.selecting {
            self.stop_picking(cx);
            return true;
        }
        false
    }

    fn effective_display_mode(&self, cx: &Context<Self>) -> LibraryDisplayMode {
        if self.list_override {
            LibraryDisplayMode::List
        } else {
            self.store.read(cx).prefs().library_display_mode
        }
    }

    pub fn refresh_downloads(&mut self) {
        self.disk_seen = crate::downloads::disk_gen().wrapping_add(1);
    }

    /// Checks for new chapters, respecting the interval, paused sources/categories, and update rules unless forced.
    fn check_for_updates(&mut self, force: bool, cx: &mut Context<Self>) {
        let (hours, checked, include, exclude, skip_unread, skip_unstarted, skip_completed) = {
            let p = self.store.read(cx).prefs();
            (
                p.library_update_interval_hours,
                p.library_update_check,
                p.library_update_include.clone(),
                p.library_update_exclude.clone(),
                p.update_skip_unread,
                p.update_skip_unstarted,
                p.update_skip_completed,
            )
        };
        let now = now_ms();
        if !force && hours > 0 && now - checked < hours * 3_600_000 {
            return;
        }
        self.store.update(cx, |s, cx| {
            s.save_prefs(cx, |p| p.library_update_check = now)
        });
        let targets: Vec<(Source, Value, Arc<Vec<Value>>)> = {
            let registry = self.registry.read(cx);
            let store = self.store.read(cx);
            let prefs = store.prefs();
            store
                .library()
                .iter()
                .filter(|s| !prefs.pauses(s))
                .filter(|s| {
                    should_update_series(
                        s,
                        &include,
                        &exclude,
                        skip_unread,
                        skip_unstarted,
                        skip_completed,
                    )
                })
                .filter_map(|s| {
                    Some((
                        registry.source(&s.source)?,
                        s.manga.clone(),
                        s.chapters.clone(),
                    ))
                })
                .collect()
        };
        if targets.is_empty() {
            return;
        }
        let total = targets.len();
        cx.spawn(async move |this, cx| {
            let mut new_chapters_total = 0usize;
            let mut updated_titles: Vec<String> = Vec::new();
            for (done, (source, manga, existing_chapters)) in targets.into_iter().enumerate() {
                let url = manga["url"].as_str().unwrap_or_default();
                let wanted = this.update(cx, |this, cx| {
                    this.checking = Some((done, total));
                    cx.notify();
                    // It may have been paused since the check began
                    let store = this.store.read(cx);
                    store.get(&source.id, url).is_some_and(|s| !store.prefs().pauses(s))
                });
                if !wanted.unwrap_or(false) {
                    continue;
                }
                let result = source.call(cx, "update", json!({ "manga": manga, "chapters": existing_chapters.as_slice(), "needsDetails": false })).await;
                let Ok(v) = result else { continue };
                let chapters = v["chapters"].as_array().cloned().unwrap_or_default();
                let _ = this.update(cx, |this, cx| {
                    let (new, dl_title, added_unread, display_title) = this.store.update(cx, |store, cx| {
                        let url = manga["url"].as_str().unwrap_or_default();
                        if store.get(&source.id, url).is_none() {
                            return (vec![], String::new(), 0, String::new());
                        }
                        store.follow_rename(&source.id, url, v["siteUrl"].as_str().or(manga["siteUrl"].as_str()), &chapters, cx);
                        let series_override = store.get(&source.id, url).and_then(|s| s.auto_download);
                        let auto = series_override.unwrap_or(store.prefs().auto_download);
                        let unread_only = store.prefs().auto_download_unread_only;
                        let include = store.prefs().auto_download_include.clone();
                        let exclude = store.prefs().auto_download_exclude.clone();
                        store.update(&source.id, &source.name, &manga, cx, |s| {
                            let dl_title = s.download_title().to_string();
                            let display_title = s.title().to_string();
                            let added_unread = count_new_unread_chapters(s, &chapters);
                            let out = if series_override == Some(false) {
                                vec![]
                            } else {
                                new_chapters_for_download(s, &chapters, auto, unread_only, &include, &exclude)
                            };
                            s.chapters = Arc::new(chapters);
                            (out, dl_title, added_unread, display_title)
                        })
                    });
                    if added_unread > 0 {
                        new_chapters_total += added_unread;
                        if !display_title.is_empty() && !updated_titles.contains(&display_title) {
                            updated_titles.push(display_title);
                        }
                    }
                    if !new.is_empty() {
                        let jobs = new.into_iter().map(|chapter| crate::downloads::Job { source: source.clone(), title: dl_title.clone(), manga: manga.clone(), chapter }).collect();
                        crate::downloads::get(cx).update(cx, |d, cx| d.enqueue(jobs, cx));
                    }
                });
            }
            let _ = this.update(cx, |this, cx| {
                this.checking = None;
                if this.store.read(cx).prefs().update_notifications && new_chapters_total > 0 {
                    crate::notify::send_updates(new_chapters_total, updated_titles);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn resume(&mut self, ix: usize, chapter: Option<usize>, cx: &mut Context<Self>) {
        let s = &self.series[ix];
        let source = self
            .registry
            .read(cx)
            .source_or_saved(&s.source, &s.source_name);
        let target = match chapter {
            Some(c) => Some((c, 0)),
            // These chapters are filtered, so the saved series is needed to know what comes next
            None => self
                .store
                .read(cx)
                .get(&s.source, s.url())
                .and_then(|full| full.resume_at(&s.chapters)),
        };
        // With nothing to read next, or no extension to read it with, the series page is the place to go
        let Some((index, page)) = target.filter(|_| !s.chapters.is_empty() && source.installed)
        else {
            return cx.emit(OpenManga {
                source,
                manga: s.manga.clone(),
            });
        };
        cx.emit(Resume {
            source,
            manga: s.manga.clone(),
            chapters: s.chapters.clone(),
            index,
            page,
        });
    }

    fn open(&mut self, ix: usize, cx: &mut Context<Self>) {
        let s = &self.series[ix];
        let source = self
            .registry
            .read(cx)
            .source_or_saved(&s.source, &s.source_name);
        cx.emit(OpenManga {
            source,
            manga: s.manga.clone(),
        });
    }

    fn menu(&self, ix: usize, at: Point<Pixels>, cx: &mut Context<Self>) {
        let s = &self.series[ix];
        let source = self
            .registry
            .read(cx)
            .source_or_saved(&s.source, &s.source_name);
        crate::menu::show(source, s.manga.clone(), None, at, cx);
    }

    /// The menu for a card or line, which can start selecting
    fn card_menu(&self, ix: usize, at: Point<Pixels>, cx: &mut Context<Self>) {
        if self.selecting {
            return;
        }
        let s = &self.series[ix];
        let source = self
            .registry
            .read(cx)
            .source_or_saved(&s.source, &s.source_name);
        crate::menu::show_with_select(source, s.manga.clone(), at, cx);
    }

    /// Opens a series, or picks it while selecting
    fn click(&mut self, ix: usize, ev: &ClickEvent, cx: &mut Context<Self>) {
        let keys = ev.modifiers();
        if self.selecting || keys.shift || keys.secondary(cx) {
            if !self.selecting {
                self.selecting = true;
            }
            self.toggle_selected(ix, cx);
        } else {
            self.open(ix, cx);
        }
    }

    fn cover_of(&mut self, ix: usize, cx: &mut Context<Self>) -> Option<Arc<gpui::RenderImage>> {
        let s = &self.series[ix];
        let source = self.registry.read(cx).source(&s.source);
        let url = crate::covers::cover_url_for(&s.source, &s.manga);
        let custom = s.custom_cover.clone();
        self.covers.get_custom(
            &self.cache,
            custom.as_deref(),
            source.map(Fetch::Cover),
            url.as_deref(),
            None,
            |l: &mut Library| &mut l.covers,
            cx,
        )
    }

    /// The icon of the series' source, if the setting is on.
    fn source_icon(&mut self, ix: usize, cx: &mut Context<Self>) -> Option<Arc<gpui::RenderImage>> {
        if !self.store.read(cx).prefs().cover_source_icon {
            return None;
        }
        let url = {
            let id = &self.series[ix].source;
            let registry = self.registry.read(cx);
            let pkg = registry
                .sources
                .iter()
                .find(|s| &s.id == id)
                .map(|s| s.pkg.as_str());
            pkg.and_then(|p| registry.icons.get(p).cloned())
                .or_else(|| {
                    let ext = registry
                        .index
                        .as_ref()?
                        .iter()
                        .find(|e| pkg == Some(e.pkg.as_str()) || e.source_ids.contains(id))?;
                    Some(ext.icon_url.clone()).filter(|u| !u.is_empty())
                })
        };
        let dir = self.registry.read(cx).data_dir().to_path_buf();
        self.source_icons.get(
            &self.cache,
            Some(Fetch::Icon(dir)),
            url.as_deref(),
            |l: &mut Library| &mut l.source_icons,
            cx,
        )
    }

    fn item(&mut self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        match self.items.get(ix).copied() {
            Some(Item::Heading) => {
                let (series_count, unread) = category_header_counts(
                    &self.series[..self.library_len],
                    &self.stats[..self.library_len],
                    self.category,
                );
                let note = match self.checking {
                    Some((done, total)) => format!("{series_count} SERIES · CHECKING {done}/{total}"),
                    None => format!("{series_count} SERIES · {unread} UNREAD"),
                };
                if self.updates_page {
                    let fresh = self.fresh_total;
                    let note = match self.checking {
                        Some((done, total)) => format!("CHECKING {done}/{total}"),
                        None => format!("{fresh} NEW IN YOUR LIBRARY"),
                    };
                    return div().px(u(crate::page_pad())).pt(u(32.)).child(heading("Updates", note)).into_any_element();
                }
                let (show_sources, pinned_only, hide_komga) = {
                    let p = self.store.read(cx).prefs();
                    (p.library_source_buttons, p.library_source_buttons_pinned_only, p.hide_komga_source_name)
                };
                let source_buttons: Vec<AnyElement> = if show_sources {
                    let (sources, icon_map, icon_dir) = {
                        let registry = self.registry.read(cx);
                        let store = self.store.read(cx);
                        let filtered = filter_library_source_buttons(registry.browsable(store), &store.prefs().pinned, pinned_only);
                        (filtered, crate::sources::icon_urls(registry), registry.data_dir().to_path_buf())
                    };
                    let touch = crate::density().is_touch();
                    sources
                        .into_iter()
                        .map(|s| {
                            let url = icon_map.get(&s.pkg).filter(|u| !u.is_empty()).map(String::as_str);
                            let image = self.source_icons.get(&self.cache, Some(Fetch::Icon(icon_dir.clone())), url, |l: &mut Library| &mut l.source_icons, cx);
                            let id = s.id.clone();
                            let label = crate::sources::display_name(&s, hide_komga);
                            let initial = label.chars().next().unwrap_or('?').to_uppercase().to_string();
                            let icon = div()
                                .flex_none()
                                .size(u(16.))
                                .rounded(u(4.))
                                .overflow_hidden()
                                .bg(rgb(crate::theme().surface_container_high))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(u(9.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(crate::theme().on_surface_variant))
                                .map(|d| match image {
                                    Some(image) => d.child(gpui::img(image).size_full().object_fit(gpui::ObjectFit::Cover)),
                                    None => d.child(initial),
                                });
                            div()
                                .id(SharedString::from(format!("lib-src-{id}")))
                                .flex_none()
                                .h(u(if touch { 36. } else { 30. }))
                                .px(u(10.))
                                .rounded_full()
                                .border_1()
                                .border_color(rgb(crate::theme().outline))
                                .bg(rgb(crate::theme().surface_container))
                                .flex()
                                .items_center()
                                .gap(u(6.))
                                .cursor_pointer()
                                .hover(|st| st.bg(rgb(crate::theme().surface_container_high)).border_color(rgb(crate::theme().primary)))
                                .child(icon)
                                .child(div().text_size(u(12.5)).font_weight(FontWeight::MEDIUM).text_color(rgb(crate::theme().body)).child(label))
                                .on_click(cx.listener(move |_, _, _, cx| cx.emit(crate::sources::OpenSource { id: id.clone(), latest: false })))
                                .into_any_element()
                        })
                        .collect()
                } else {
                    vec![]
                };
                let header = if source_buttons.is_empty() {
                    heading("Library", note).into_any_element()
                } else {
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(u(12.))
                        .child(div().flex_none().child(heading("Library", note)))
                        .child(div().flex().flex_wrap().items_center().gap(u(6.)).children(source_buttons))
                        .into_any_element()
                };
                div()
                    .px(u(crate::page_pad()))
                    .pt(u(32.))
                    .child(header)
                    .into_any_element()
            }
            Some(Item::Shelf) => self.shelf(cx),
            Some(Item::UpdatesControls) => self.updates_controls(cx),
            Some(Item::Tabs) => self.tabs(cx),
            Some(Item::Controls) => if self.controls_sticky {
                div().w_full().h(self.controls_h).into_any_element()
            } else {
                self.toolbar_row(false, cx)
            },
            Some(Item::NoMatch) => {
                let text = if self.updates_page && !self.drops.is_empty() {
                    "No unread chapters match this filter."
                } else if self.updates_page {
                    "No new chapters yet. Series you add to your library show up here when they update."
                } else {
                    "Nothing here with this filter."
                };
                div().mx(u(crate::page_pad())).mt(u(24.)).p(u(40.)).rounded(u(12.)).border_1().border_color(rgb(crate::theme().outline)).flex().justify_center().text_color(rgb(crate::theme().on_surface_variant)).child(text).into_any_element()
            }
            Some(Item::Line(row)) => self.line(row, cx),
            Some(Item::Empty) => div()
                .px(u(crate::page_pad()))
                .pt(u(24.))
                .flex()
                .flex_col()
                .items_start()
                .gap_4()
                .child(div().text_color(rgb(crate::theme().on_surface_variant)).child("Nothing saved yet. Open a series in Browse and add it to your library."))
                .child(pill("go-browse", "Browse sources", true).on_click(cx.listener(|_, _, _, cx| cx.emit(GoBrowse))))
                .into_any_element(),
            Some(Item::Row(row)) => {
                let start = row * self.cols;
                let end = (start + self.cols).min(self.shown.len());
                let cards: Vec<AnyElement> = (start..end).map(|i| self.card(self.shown[i], cx)).collect();
                div().flex().gap(u(crate::library_gap())).px(u(crate::page_pad())).pt(u(24.)).children(cards).into_any_element()
            }
            Some(Item::Group(g)) => {
                let group = &self.groups[g];
                let count = group.items.len();
                let all_selected = self.selecting
                    && count > 0
                    && group.items.iter().all(|&pos| self.shown.get(pos).is_some_and(|ix| self.selected.contains(ix)));
                let action: AnyElement = if self.selecting {
                    crate::catalog::small_button(("group-sel", g), if all_selected { "Deselect" } else { "Select all" }, all_selected)
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle_group_selection(g, cx)))
                        .into_any_element()
                } else {
                    div()
                        .id(("group-sel", g))
                        .px(u(8.))
                        .py(u(3.))
                        .rounded(u(6.))
                        .cursor_pointer()
                        .text_size(u(12.))
                        .text_color(rgb(crate::theme().on_surface_faint))
                        .hover(|s| s.bg(rgb(crate::theme().surface_container_high)).text_color(rgb(crate::theme().on_surface)))
                        .child("Select all")
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle_group_selection(g, cx)))
                        .into_any_element()
                };
                div()
                    .px(u(crate::page_pad()))
                    .pt(u(24.))
                    .child(group_header(&group.name, count).child(action))
                    .into_any_element()
            }
            Some(Item::GroupRow(g, row)) => {
                let start = row * self.cols;
                let end = (start + self.cols).min(self.groups[g].items.len());
                let series: Vec<usize> = self.groups[g].items[start..end].iter().map(|&pos| self.shown[pos]).collect();
                let cards: Vec<AnyElement> = series.into_iter().map(|i| self.card(i, cx)).collect();
                div().flex().gap(u(crate::library_gap())).px(u(crate::page_pad())).pt(u(12.)).children(cards).into_any_element()
            }
            Some(Item::Day(i)) => {
                let day = &self.drops[i].day;
                let now = now_ms();
                let label = if *day == crate::manga::ymd(now) {
                    "TODAY".to_string()
                } else if *day == crate::manga::ymd(now - 86_400_000) {
                    "YESTERDAY".to_string()
                } else {
                    day_label(self.drops[i].at)
                };
                div().px(u(crate::page_pad())).pt(u(28.)).pb(u(10.)).font_family(crate::fonts::mono()).text_size(u(11.)).text_color(rgb(crate::theme().on_surface_faint)).child(label).into_any_element()
            }
            Some(Item::Drops(row)) => {
                let w = self.drop_w;
                let row = self.drop_rows.get(row).cloned().unwrap_or_default();
                let cards: Vec<AnyElement> = row.into_iter().map(|i| div().w(u(w)).flex_none().child(self.drop_card(i, cx)).into_any_element()).collect();
                div().w_full().px(u(crate::page_pad())).pb(u(12.)).flex().gap(u(12.)).children(cards).into_any_element()
            }
            Some(Item::Foot) => div().h(u(bar_room())).into_any_element(),
            None => div().into_any_element(),
        }
    }

    fn section_title(text: &'static str) -> impl IntoElement {
        div()
            .font_family(crate::fonts::mono())
            .text_size(u(13.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(crate::theme().on_surface_variant))
            .child(text)
    }

    fn page_continue_read(&mut self, dir: i32, cx: &mut Context<Self>) {
        // Assigning a new task drops (cancels) any animation still running
        if let Some(slide) = page_shelf(self.shelf_scroll.clone(), dir, cx) {
            self.shelf_anim = Some(slide);
        }
    }

    fn shelf(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let show_continue = !self.store.read(cx).prefs().hide_continue_reading;
        let hide_komga = self.store.read(cx).prefs().hide_komga_source_name;
        let avail = self.width / crate::zoom() - 2. * crate::page_pad();
        let n = ((avail + 14.) / 314.).floor().clamp(1., 3.) as usize;
        let w = (avail - 14. * (n - 1) as f32) / n as f32;
        let cards: Vec<AnyElement> =
            if show_continue {
                self.shelf
                    .clone()
                    .into_iter()
                    .take(CONTINUE_READING_SIZE)
                    .map(|ix| {
                        let image = self.cover_of(ix, cx);
                        let s = &self.series[ix];
                        let p = s.progress.clone().unwrap_or_else(|| unreachable!());
                        let page = if p.pages == 0 {
                            0.
                        } else {
                            ((p.page + 1) as f32 / p.pages as f32).min(1.)
                        };
                        div()
                            .id(("shelf", ix))
                            .relative()
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                    this.menu(ix, ev.position, cx)
                                }),
                            )
                            .child(crate::long_press_target(cx.listener(
                                move |this, ev: &gpui::LongPressEvent, _, cx| {
                                    this.menu(ix, ev.start_position, cx)
                                },
                            )))
                            .group("shelf-card")
                            .w(u(w))
                            .flex_none()
                            .flex()
                            .gap(u(14.))
                            .p(u(12.))
                            .rounded(u(12.))
                            .border_1()
                            .border_color(rgb(crate::theme().outline))
                            .bg(rgb(crate::theme().surface_container_high))
                            .cursor_pointer()
                            .hover(|d| d.bg(rgb(crate::theme().surface_container_highest)))
                            .child(
                                div()
                                    .id(("shelf-cover", ix))
                                    .flex_none()
                                    .child(cover(image, s.title(), 74., 106., 0))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open(ix, cx);
                                        cx.stop_propagation();
                                    })),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(u(5.))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(u(6.))
                                            .child(
                                                div().flex_1().min_w_0().child(
                                                    div()
                                                        .id(("shelf-title", ix))
                                                        .self_start()
                                                        .max_w_full()
                                                        .text_size(u(15.))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .truncate()
                                                        .child(s.title().to_string())
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.open(ix, cx);
                                                                cx.stop_propagation();
                                                            },
                                                        )),
                                                ),
                                            )
                                            .child(
                                                crate::remove_history_button(
                                                    ("shelf-rm", ix),
                                                    "shelf-card",
                                                    false,
                                                )
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    let (source, url) = {
                                                        let s = &this.series[ix];
                                                        (s.source.clone(), s.url().to_string())
                                                    };
                                                    this.store.update(cx, |store, cx| {
                                                        store
                                                            .remove_from_history(&source, &url, cx);
                                                    });
                                                })),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(u(13.))
                                            .text_color(rgb(crate::theme().on_surface_variant))
                                            .truncate()
                                            .child(if p.pages > 0 {
                                                format!(
                                                    "{} · page {} of {}",
                                                    p.chapter_name,
                                                    p.page + 1,
                                                    p.pages
                                                )
                                            } else {
                                                format!("{} · page {}", p.chapter_name, p.page + 1)
                                            }),
                                    )
                                    .child(div().flex_1())
                                    .child(
                                        div()
                                            .h(u(3.))
                                            .rounded(u(2.))
                                            .bg(rgb(crate::theme().outline))
                                            .child(
                                                div()
                                                    .h_full()
                                                    .rounded(u(2.))
                                                    .w(relative(page))
                                                    .bg(rgb(crate::theme().primary)),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .justify_between()
                                            .gap_2()
                                            .font_family(crate::fonts::mono())
                                            .text_size(u(11.))
                                            .text_color(rgb(crate::theme().on_surface_faint))
                                            .child(
                                                div().truncate().child(
                                                    crate::sources::visible_name(
                                                        &s.source_name,
                                                        hide_komga,
                                                    )
                                                    .to_string(),
                                                ),
                                            )
                                            .child(div().flex_none().child(ago(p.at, now_ms()))),
                                    ),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| this.resume(ix, None, cx)))
                            .into_any_element()
                    })
                    .collect()
            } else {
                vec![]
            };

        let (undo_count, picking) = (self.undo_count, self.selecting);

        div()
            .w_full()
            .px(u(crate::page_pad()))
            .pt(u(30.))
            .flex()
            .flex_col()
            .gap(u(14.))
            .when(!cards.is_empty(), |d| {
                d.child(
                    div()
                        .when(picking, |d| d.opacity(0.4))
                        .child(Self::section_title("CONTINUE READING")),
                )
                .child(
                    div()
                        .w_full()
                        .relative()
                        .when(picking, |d| d.opacity(0.4))
                        .flex()
                        .flex_row()
                        .group("continue-reading")
                        .child(
                            // Scrollable area of continue reading
                            div()
                                .id("continue-reading-scroll")
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .gap(u(14.))
                                .pb(u(6.))
                                .overflow_x_scroll()
                                .restrict_scroll_to_axis()
                                .track_scroll(&self.shelf_scroll)
                                .children(cards),
                        )
                        .child(
                            // Left arrow key
                            shelf_arrow(
                                "continue-reading-prev",
                                "‹",
                                true,
                                "continue-reading",
                                cx.listener(move |this, _, _, cx| {
                                    this.page_continue_read(-1, cx);
                                    cx.notify();
                                    cx.stop_propagation();
                                }),
                            ),
                        )
                        .child(
                            // Right arrow key
                            shelf_arrow(
                                "continue-reading-next",
                                "›",
                                false,
                                "continue-reading",
                                cx.listener(move |this, _, _, cx| {
                                    this.page_continue_read(1, cx);
                                    cx.notify();
                                    cx.stop_propagation();
                                }),
                            ),
                        )
                        // Not part of a selection, so it can't be clicked
                        .when(picking, |d| {
                            d.child(div().absolute().inset_0().block_mouse_except_scroll())
                        }),
                )
            })
            .when(undo_count > 0, |d| {
                d.child(crate::history_undo_banner(
                    "lib",
                    self.store.clone(),
                    undo_count,
                ))
            })
            .into_any_element()
    }

    fn drop_key(&self, i: usize) -> (String, String, String) {
        let d = &self.drops[i];
        let s = &self.series[d.series];
        (d.day.clone(), s.source.clone(), s.url().to_string())
    }

    fn drop_has_unread(&self, i: usize) -> bool {
        let d = &self.drops[i];
        let s = &self.series[d.series];
        let flags = s.read_flags(&s.chapters);
        d.chapters.iter().any(|&ci| !flags[ci])
    }

    fn visible_drop_indices(&self) -> Vec<usize> {
        (0..self.drops.len())
            .filter(|&i| !self.updates_unread_only || self.drop_has_unread(i))
            .collect()
    }

    fn toggle_update_selected(&mut self, key: (String, String, String), cx: &mut Context<Self>) {
        if !self.updates_selected.remove(&key) {
            self.updates_selected.insert(key);
        }
        cx.notify();
    }

    fn enter_updates_selection(&mut self, key: (String, String, String), cx: &mut Context<Self>) {
        self.updates_selecting = true;
        self.updates_selected.insert(key);
        self.relayout = true;
        cx.notify();
    }

    fn end_updates_selection(&mut self, cx: &mut Context<Self>) {
        self.updates_selecting = false;
        self.updates_selected.clear();
        self.relayout = true;
        cx.notify();
    }

    fn mark_selected_updates(&mut self, read: bool, cx: &mut Context<Self>) {
        let targets: Vec<(Source, Value, Vec<String>, Vec<Value>)> = (0..self.drops.len())
            .filter(|&i| self.updates_selected.contains(&self.drop_key(i)))
            .map(|i| {
                let d = &self.drops[i];
                let s = &self.series[d.series];
                let source = self
                    .registry
                    .read(cx)
                    .source_or_saved(&s.source, &s.source_name);
                let chapters: Vec<Value> = d
                    .chapters
                    .iter()
                    .map(|&ci| s.chapters[ci].clone())
                    .collect();
                let urls: Vec<String> = chapters
                    .iter()
                    .filter_map(|c| c["url"].as_str().map(String::from))
                    .collect();
                (source, s.manga.clone(), urls, chapters)
            })
            .collect();
        self.store.update(cx, |store, cx| {
            for (source, manga, urls, chapters) in &targets {
                store.update(&source.id, &source.name, manga, cx, |s| s.mark(urls, read));
                if read {
                    for chapter in chapters {
                        crate::downloads::remove_after_read(source, manga, chapter, store);
                    }
                    store.sync_tracks_on_mark_read(
                        &source.id,
                        manga["url"].as_str().unwrap_or_default(),
                        cx,
                    );
                }
            }
        });
        crate::sync::run(self.store.clone(), cx);
        self.end_updates_selection(cx);
    }

    fn bookmark_selected_updates(&mut self, add: bool, cx: &mut Context<Self>) {
        let targets: Vec<(String, String, Value, Vec<String>)> = (0..self.drops.len())
            .filter(|&i| self.updates_selected.contains(&self.drop_key(i)))
            .map(|i| {
                let d = &self.drops[i];
                let s = &self.series[d.series];
                let urls: Vec<String> = d
                    .chapters
                    .iter()
                    .filter_map(|&ci| s.chapters[ci]["url"].as_str().map(String::from))
                    .collect();
                (
                    s.source.clone(),
                    s.source_name.clone(),
                    s.manga.clone(),
                    urls,
                )
            })
            .collect();
        self.store.update(cx, |store, cx| {
            for (source, name, manga, urls) in &targets {
                store.update(source, name, manga, cx, |s| {
                    for url in urls {
                        if add {
                            s.bookmarks.insert(url.clone());
                        } else {
                            s.bookmarks.remove(url);
                        }
                    }
                });
            }
        });
        crate::sync::run(self.store.clone(), cx);
        self.end_updates_selection(cx);
    }

    fn download_selected_updates(&mut self, cx: &mut Context<Self>) {
        let mut jobs: Vec<crate::downloads::Job> = Vec::new();
        {
            let registry = self.registry.read(cx);
            for i in 0..self.drops.len() {
                if !self.updates_selected.contains(&self.drop_key(i)) {
                    continue;
                }
                let d = &self.drops[i];
                let s = &self.series[d.series];
                let Some(source) = registry.source(&s.source) else {
                    continue;
                };
                if source.id == crate::local::ID {
                    continue;
                }
                let done = crate::downloads::downloaded(&source, s.download_title());
                let title = s.download_title().to_string();
                for &ci in d.chapters.iter().rev() {
                    let c = &s.chapters[ci];
                    if !crate::downloads::has_chapter(&done, c) {
                        jobs.push(crate::downloads::Job {
                            source: source.clone(),
                            title: title.clone(),
                            manga: s.manga.clone(),
                            chapter: c.clone(),
                        });
                    }
                }
            }
        }
        if !jobs.is_empty() {
            crate::downloads::get(cx).update(cx, |d, cx| d.enqueue(jobs, cx));
        }
        self.end_updates_selection(cx);
    }

    fn delete_selected_update_downloads(&mut self, cx: &mut Context<Self>) {
        let targets: Vec<(Source, String, Vec<Value>)> = {
            let registry = self.registry.read(cx);
            (0..self.drops.len())
                .filter(|&i| self.updates_selected.contains(&self.drop_key(i)))
                .map(|i| {
                    let d = &self.drops[i];
                    let s = &self.series[d.series];
                    let source = registry.source_or_saved(&s.source, &s.source_name);
                    let chapters: Vec<Value> = d
                        .chapters
                        .iter()
                        .map(|&ci| s.chapters[ci].clone())
                        .collect();
                    (source, s.download_title().to_string(), chapters)
                })
                .collect()
        };
        for (source, title, chapters) in targets {
            if source.id == crate::local::ID {
                continue;
            }
            for chapter in &chapters {
                crate::downloads::delete(&source, &title, chapter);
            }
        }
        self.data_gen += 1;
        self.end_updates_selection(cx);
    }

    fn updates_controls(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let mut bar = div()
            .w_full()
            .px(u(crate::page_pad()))
            .pt(u(20.))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(u(10.));
        if self.updates_selecting {
            let visible = self.visible_drop_indices();
            let n = visible
                .iter()
                .filter(|&&i| self.updates_selected.contains(&self.drop_key(i)))
                .count();
            let (
                mut any_unread,
                mut any_read,
                mut any_unbookmarked,
                mut any_undownloaded,
                mut any_downloaded,
            ) = (false, false, false, false, false);
            {
                let registry = self.registry.read(cx);
                for &i in &visible {
                    if !self.updates_selected.contains(&self.drop_key(i)) {
                        continue;
                    }
                    let d = &self.drops[i];
                    let s = &self.series[d.series];
                    let flags = s.read_flags(&s.chapters);
                    let source = registry.source(&s.source);
                    let dl_set = source
                        .as_ref()
                        .filter(|src| src.id != crate::local::ID)
                        .map(|src| crate::downloads::downloaded(src, s.download_title()));
                    for &ci in &d.chapters {
                        if flags[ci] {
                            any_read = true;
                        } else {
                            any_unread = true;
                        }
                        let url = s.chapters[ci]["url"].as_str().unwrap_or_default();
                        if !s.bookmarks.contains(url) {
                            any_unbookmarked = true;
                        }
                        if let Some(done) = &dl_set {
                            if crate::downloads::has_chapter(done, &s.chapters[ci]) {
                                any_downloaded = true;
                            } else {
                                any_undownloaded = true;
                            }
                        }
                    }
                }
            }
            let all_keys: Vec<(String, String, String)> =
                visible.iter().map(|&i| self.drop_key(i)).collect();
            let invert_keys = all_keys.clone();
            bar = bar
                .child(
                    div()
                        .text_size(u(13.))
                        .text_color(rgb(crate::theme().on_surface_variant))
                        .child(format!("{n} selected")),
                )
                .child(
                    crate::catalog::small_button("upd-sel-all", "All", false).on_click(
                        cx.listener(move |this, _, _, cx| {
                            for k in &all_keys {
                                this.updates_selected.insert(k.clone());
                            }
                            cx.notify();
                        }),
                    ),
                )
                .child(
                    crate::catalog::small_button("upd-sel-invert", "Invert", false).on_click(
                        cx.listener(move |this, _, _, cx| {
                            for k in &invert_keys {
                                if !this.updates_selected.remove(k) {
                                    this.updates_selected.insert(k.clone());
                                }
                            }
                            cx.notify();
                        }),
                    ),
                )
                .child(
                    crate::catalog::small_button("upd-sel-none", "None", false).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.updates_selected.clear();
                            cx.notify();
                        }),
                    ),
                )
                .child(
                    div()
                        .ml_auto()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(u(10.))
                        .when(any_unread, |d| {
                            d.child(
                                crate::catalog::small_button("upd-sel-read", "Mark read", false)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.mark_selected_updates(true, cx)
                                    })),
                            )
                        })
                        .when(any_read, |d| {
                            d.child(
                                crate::catalog::small_button(
                                    "upd-sel-unread",
                                    "Mark unread",
                                    false,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| this.mark_selected_updates(false, cx),
                                )),
                            )
                        })
                        .when(n > 0, |d| {
                            d.child(
                                crate::catalog::small_button(
                                    "upd-sel-bm",
                                    if any_unbookmarked {
                                        "Bookmark"
                                    } else {
                                        "Unbookmark"
                                    },
                                    false,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.bookmark_selected_updates(any_unbookmarked, cx)
                                    },
                                )),
                            )
                        })
                        .when(any_undownloaded, |d| {
                            d.child(
                                crate::catalog::small_button("upd-sel-dl", "Download", false)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.download_selected_updates(cx)
                                    })),
                            )
                        })
                        .when(any_downloaded, |d| {
                            d.child(
                                crate::catalog::small_button("upd-sel-del", "Delete dl", false)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.delete_selected_update_downloads(cx)
                                    })),
                            )
                        })
                        .child(
                            crate::catalog::small_button("upd-sel-done", "Done", true).on_click(
                                cx.listener(|this, _, _, cx| this.end_updates_selection(cx)),
                            ),
                        ),
                );
        } else {
            let checking = self.checking.is_some();
            let notify_on = self.store.read(cx).prefs().update_notifications;
            bar = bar
                .child(
                    crate::catalog::small_button(
                        "upd-refresh",
                        if checking { "Checking…" } else { "Refresh" },
                        checking,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.checking.is_none() {
                            this.check_for_updates(true, cx);
                        }
                    })),
                )
                .child(
                    crate::catalog::small_button(
                        "upd-unread",
                        "Unread only",
                        self.updates_unread_only,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.updates_unread_only = !this.updates_unread_only;
                        this.relayout = true;
                        cx.notify();
                    })),
                )
                .child(
                    crate::catalog::small_button("upd-notify", "Notifications", notify_on)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.store.update(cx, |s, cx| {
                                s.edit_prefs(cx, |p| {
                                    p.update_notifications = !p.update_notifications
                                })
                            });
                            cx.notify();
                        })),
                )
                .when(!self.drops.is_empty(), |d| {
                    d.child(div().ml_auto().child(
                        crate::catalog::small_button("upd-select", "Select", false).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.updates_selecting = true;
                                this.relayout = true;
                                cx.notify();
                            }),
                        ),
                    ))
                });
        }
        bar.into_any_element()
    }

    fn search_box(&self, cx: &mut Context<Self>) -> AnyElement {
        let m = toolbar_metrics(crate::density());
        let searching = !self.search.read(cx).text.trim().is_empty();
        div()
            .flex_1()
            .min_w(u(m.search_min_w))
            .max_w(u(m.search_max_w))
            .flex()
            .items_center()
            .gap(u(6.))
            .child(div().flex_1().min_w_0().child(self.search.clone()))
            .when(searching, |d| {
                d.child(
                    crate::catalog::small_button("lib-search-clear", "Clear", false).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.search.update(cx, |i, cx| i.clear(cx));
                            this.relayout = true;
                            cx.notify();
                        }),
                    ),
                )
            })
            .into_any_element()
    }

    fn matches_filters(&self, i: usize, prefs: &crate::store::Prefs, query: &str) -> bool {
        let filters = prefs.library_filters;
        let s = &self.series[i];
        matches_library_query(s, query)
            && filters
                .downloaded
                .allows(self.downloaded_counts.get(i).copied().unwrap_or(0) > 0)
            && filters
                .unread
                .allows(self.stats.get(i).is_some_and(|st| st.unread > 0))
            && filters.started.allows(s.progress.is_some())
            && filters.bookmarked.allows(!s.bookmarks.is_empty())
            && filters
                .completed
                .allows(s.manga["status"].as_i64() == Some(2))
            && filters.tracked.allows(!s.tracks.is_empty())
            && filters.suggestive.allows(is_suggestive_or_nsfw(s, prefs))
    }

    fn tabs(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let len = self.library_len.min(self.series.len());
        let prefs = self.store.read(cx).prefs();
        let query = self.search.read(cx).text.trim().to_string();
        let matching: Vec<bool> = (0..len)
            .map(|i| self.matches_filters(i, prefs, &query))
            .collect();
        let (all_count, default_count, counts) =
            count_tab_entries(&self.series[..len], &matching, &self.shelves);
        let mut tabs: Vec<gpui::Stateful<Div>> = Vec::with_capacity(self.tab_order.len());
        for (slot, &tab_id) in self.tab_order.iter().enumerate() {
            let (label, count, active_order) = if tab_id == crate::store::ALL_CATEGORY {
                ("All".to_string(), all_count, None)
            } else if tab_id == crate::store::DEFAULT_CATEGORY {
                (
                    "Default".to_string(),
                    default_count,
                    Some(crate::store::DEFAULT_CATEGORY),
                )
            } else if let Some(idx) = self.shelves.iter().position(|c| c.order == tab_id) {
                (
                    self.shelves[idx].name.to_string(),
                    counts[idx],
                    Some(tab_id),
                )
            } else {
                continue;
            };
            tabs.push(self.category_tab(slot, label, count, tab_id, active_order, cx));
        }
        let touch = crate::density().is_touch();
        let add = div()
            .id("cat-tab-add")
            .flex_none()
            .when(touch, |d| {
                d.size(u(40.)).mb(u(2.)).rounded_full().text_size(u(20.))
            })
            .when(!touch, |d| d.h(u(44.)).px(u(14.)).text_size(u(18.)))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .text_color(rgb(crate::theme().on_surface_variant))
            .hover(|s| {
                s.bg(rgb(crate::theme().surface_container_highest))
                    .text_color(rgb(crate::theme().on_surface))
            })
            .on_click(cx.listener(|this, _, window, cx| this.open_cat_edit(None, window, cx)))
            .child("+");
        div()
            .w_full()
            .px(u(crate::page_pad()))
            .pt(u(36.))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_end()
                    .gap(u(4.))
                    .border_b_1()
                    .border_color(rgb(crate::theme().outline_variant))
                    .child(
                        div()
                            .id("cat-tabs")
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .overflow_x_scroll()
                            .restrict_scroll_to_axis()
                            .children(tabs),
                    )
                    .child(add),
            )
            .when_some(self.cat_menu, |d, (order, at)| {
                let item = |id: &'static str, label: &'static str| {
                    div()
                        .id(id)
                        .px(u(12.))
                        .py(u(8.))
                        .rounded(u(7.))
                        .text_size(u(13.))
                        .cursor_pointer()
                        .text_color(rgb(crate::theme().body))
                        .hover(|s| {
                            s.bg(rgb(crate::theme().surface_container_highest))
                                .text_color(rgb(crate::theme().on_surface))
                        })
                        .child(label)
                };
                let pos = self.tab_order.iter().position(|&t| t == order);
                let prev_order = pos.filter(|&p| p > 0).map(|p| self.tab_order[p - 1]);
                let next_order = pos.and_then(|p| self.tab_order.get(p + 1)).copied();
                let menu = div()
                    .id("cat-menu")
                    .occlude()
                    .w(u(170.))
                    .p(u(5.))
                    .rounded(u(10.))
                    .border_1()
                    .border_color(rgb(crate::theme().outline))
                    .bg(rgb(crate::theme().surface_container_high))
                    .shadow_lg()
                    .when_some(prev_order, |d, prev| {
                        d.child(item("cat-move-left", "Move left").on_click(
                            cx.listener(move |this, _, _, cx| this.reorder_shelf(order, prev, cx)),
                        ))
                    })
                    .when_some(next_order, |d, next| {
                        d.child(item("cat-move-right", "Move right").on_click(
                            cx.listener(move |this, _, _, cx| this.reorder_shelf(order, next, cx)),
                        ))
                    })
                    .when(order >= 0, |d| {
                        d.child(item("cat-rename", "Rename...").on_click(cx.listener(
                            move |this, _, window, cx| this.open_cat_edit(Some(order), window, cx),
                        )))
                        .child(item("cat-delete", "Delete").on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.cat_menu = None;
                                if this.category == Some(order) {
                                    this.category = None;
                                }
                                this.store.update(cx, |s, cx| s.remove_category(order, cx));
                                crate::sync::run(this.store.clone(), cx);
                                this.relayout = true;
                                cx.notify();
                            },
                        )))
                    })
                    .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                        this.cat_menu = None;
                        cx.notify();
                    }));
                d.child(
                    gpui::deferred(
                        gpui::anchored()
                            .position(at)
                            .snap_to_window_with_margin(u(8.))
                            .child(menu),
                    )
                    .with_priority(2),
                )
            })
            .into_any_element()
    }

    fn toolbar_row(&mut self, sticky: bool, cx: &mut Context<Self>) -> AnyElement {
        let use_dial = self.store.read(cx).prefs().category_dial;
        if use_dial && let Some((labels, at)) = self.dial_labels.take() {
            self.dial.update(cx, |d, _| d.set(labels, at));
        }
        let m = toolbar_metrics(crate::density());
        let row = div()
            .w_full()
            .px(u(crate::page_pad()))
            .py(u(m.bar_py))
            .when(sticky, |d| {
                d.bg(rgb(crate::theme().background))
                    .border_b_1()
                    .border_color(rgb(crate::theme().outline_variant))
                    .occlude()
            });
        if self.selecting || use_dial {
            return row
                .flex()
                .flex_wrap()
                .items_center()
                .gap(u(m.bar_gap))
                .when(use_dial, |d| {
                    d.child(if self.shelves.is_empty() && !self.show_default {
                        Self::section_title("EVERYTHING").into_any_element()
                    } else {
                        self.dial.clone().into_any_element()
                    })
                })
                .child(self.search_box(cx))
                .child(self.filters_menu(cx))
                .child(self.right_controls(cx))
                .into_any_element();
        }
        row.flex()
            .items_center()
            .gap(u(m.bar_gap))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(u(m.bar_gap))
                    .child(self.search_box(cx))
                    .child(self.filters_menu(cx)),
            )
            .child(self.right_controls(cx))
            .into_any_element()
    }

    fn reorder_shelf(&mut self, from_tab: i64, to_tab: i64, cx: &mut Context<Self>) {
        let (remap, sync_needed) = self
            .store
            .update(cx, |s, cx| s.reorder_category_tab(from_tab, to_tab, cx));
        if let Some(cur) = self.category
            && let Some(&next) = remap.get(&cur)
        {
            self.category = Some(next);
        }
        self.cat_menu = None;
        self.relayout = true;
        if sync_needed {
            crate::sync::run(self.store.clone(), cx);
        }
        cx.notify();
    }

    fn category_tab(
        &self,
        slot: usize,
        label: String,
        count: usize,
        tab_id: i64,
        order: Option<i64>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let on = self.category == order;
        let drag_label = label.clone();
        let line = self.tab_order.clone();
        let here = tab_id;
        div()
            .id(("cat-tab", slot))
            .flex_none()
            .h(u(44.))
            .px(u(16.))
            .flex()
            .items_center()
            .gap(u(8.))
            .cursor_pointer()
            .text_size(u(14.))
            .font_weight(if on {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::NORMAL
            })
            .text_color(rgb(if on {
                crate::theme().primary
            } else {
                crate::theme().on_surface_variant
            }))
            .border_b_2()
            .border_color(if on {
                rgb(crate::theme().primary)
            } else {
                crate::with_alpha(crate::theme().primary, 0x00)
            })
            .hover(|s| s.text_color(rgb(crate::theme().on_surface)))
            .child(label)
            .child(
                div()
                    .px(u(6.))
                    .py(u(1.))
                    .rounded_full()
                    .bg(rgb(if on {
                        crate::theme().secondary_container
                    } else {
                        crate::theme().surface_container_highest
                    }))
                    .text_size(u(10.))
                    .text_color(rgb(if on {
                        crate::theme().on_secondary_container
                    } else {
                        crate::theme().on_surface_faint
                    }))
                    .child(count.to_string()),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.category != order {
                    this.category = order;
                    this.data_gen += 1;
                    this.shelf_anim = None;
                    this.shelf_scroll.set_offset(Default::default());
                    this.relayout = true;
                    cx.notify();
                }
            }))
            .on_drag(DraggedTab(tab_id), move |_, _, _, cx| {
                cx.new(|_| crate::Tip(drag_label.clone().into()))
            })
            .drag_over::<DraggedTab>(move |d, from, _, _| {
                let at = |o: i64| line.iter().position(|&x| x == o);
                if from.0 == here {
                    d
                } else if at(from.0) < at(here) {
                    d.border_r_2().border_color(rgb(crate::theme().primary))
                } else {
                    d.border_l_2().border_color(rgb(crate::theme().primary))
                }
            })
            .on_drop(cx.listener(move |this, from: &DraggedTab, _, cx| {
                this.reorder_shelf(from.0, tab_id, cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.cat_menu = Some((tab_id, ev.position));
                    cx.notify();
                }),
            )
    }

    fn open_cat_edit(&mut self, order: Option<i64>, window: &mut Window, cx: &mut Context<Self>) {
        let name = match order {
            Some(o) => self
                .store
                .read(cx)
                .categories()
                .into_iter()
                .find(|c| c.order == o)
                .map(|c| c.name.to_string())
                .unwrap_or_default(),
            None => String::new(),
        };
        let input = cx.new(|cx| crate::input::TextInput::new("Category name", cx));
        input.update(cx, |i, _| i.text = name);
        cx.subscribe(&input, |this, _, _: &crate::input::InputEvent, cx| {
            this.save_cat_edit(cx)
        })
        .detach();
        input.update(cx, |i, cx| i.focus(window, cx));
        self.cat_menu = None;
        self.cat_edit = Some(CatEdit { order, input });
        cx.notify();
    }

    fn save_cat_edit(&mut self, cx: &mut Context<Self>) {
        let Some(edit) = self.cat_edit.take() else {
            return;
        };
        let name = edit.input.read(cx).text.trim().to_string();
        if !name.is_empty() {
            match edit.order {
                Some(order) => self
                    .store
                    .update(cx, |s, cx| s.rename_category(order, &name, cx)),
                None => self.store.update(cx, |s, cx| s.add_category(&name, cx)),
            }
            crate::sync::run(self.store.clone(), cx);
            self.relayout = true;
        }
        cx.notify();
    }

    fn sort_menu(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let (sort, asc) = {
            let p = self.store.read(cx).prefs();
            effective_sort(p, self.category)
        };
        let open = self.sort_open;
        let m = toolbar_metrics(crate::density());
        let button = div()
            .id("sort")
            .h(u(m.pill_h))
            .when_some(m.sort_fixed_w, |d, w| d.w(u(w)))
            .when_some(m.sort_max_w, |d, w| d.max_w(u(w)))
            .px(u(m.pill_px))
            .rounded(u(m.pill_h * 0.5))
            .border_1()
            .border_color(rgb(crate::theme().outline))
            .flex()
            .items_center()
            .gap(u(m.pill_gap))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(crate::theme().surface_container_high)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(u(m.pill_text))
                    .text_color(rgb(crate::theme().body))
                    .child(format!("{} {}", sort_label(sort), sort_arrow(sort, asc))),
            )
            .child(
                gpui::svg()
                    .path("icons/chevron.svg")
                    .flex_none()
                    .size(u(m.chevron))
                    .text_color(rgb(crate::theme().on_surface_variant))
                    .when(open, |d| {
                        d.with_transformation(gpui::Transformation::rotate(gpui::radians(
                            std::f32::consts::PI,
                        )))
                    }),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                // The click that closes the menu also lands on the button, so don't reopen it.
                let just_closed = this
                    .sort_closed
                    .is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(300));
                this.sort_open = !this.sort_open && !just_closed;
                cx.notify();
            }));
        let items = SORTS.map(|candidate| {
            let on = candidate == sort;
            let label = if on {
                format!("{} {}", sort_label(candidate), sort_arrow(candidate, asc))
            } else {
                sort_label(candidate).to_string()
            };
            div()
                .id(sort_label(candidate))
                .px(u(12.))
                .py(u(8.))
                .rounded(u(7.))
                .text_size(u(13.))
                .cursor_pointer()
                .text_color(rgb(if on {
                    crate::theme().primary_text
                } else {
                    crate::theme().body
                }))
                .when(on, |d| d.bg(rgb(crate::theme().surface_container_highest)))
                .hover(|d| {
                    d.bg(rgb(crate::theme().surface_container_highest))
                        .text_color(rgb(if on {
                            crate::theme().primary_text
                        } else {
                            crate::theme().on_surface
                        }))
                })
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.pick_sort(candidate, cx);
                    this.sort_open = false;
                }))
        });
        let panel = div()
            .id("sort-menu")
            .mt(u(6.))
            .w(u(200.))
            .p(u(5.))
            .rounded(u(10.))
            .border_1()
            .border_color(rgb(crate::theme().outline))
            .bg(rgb(crate::theme().surface_container_high))
            .shadow_lg()
            .occlude()
            .children(items)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.sort_open = false;
                this.sort_closed = Some(std::time::Instant::now());
                cx.notify();
            }));
        // Drawn after the cards so it sits on top of them.
        div()
            .flex_none()
            .relative()
            .child(button)
            .when(open, |d| {
                let panel = panel.absolute().left_0().with_animation(
                    "sort-in",
                    gpui::Animation::new(std::time::Duration::from_millis(140))
                        .with_easing(gpui::ease_out_quint()),
                    move |d, t| d.opacity(t).top(u(m.pill_h - 6. * (1. - t))),
                );
                d.child(gpui::deferred(panel).with_priority(1))
            })
            .into_any_element()
    }

    fn group_menu(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let active = self.store.read(cx).prefs().library_group;
        let open = self.group_open;
        let m = toolbar_metrics(crate::density());
        let button = div()
            .id("group")
            .h(u(m.pill_h))
            .px(u(m.pill_px))
            .rounded(u(m.pill_h * 0.5))
            .border_1()
            .border_color(rgb(crate::theme().outline))
            .flex()
            .items_center()
            .gap(u(m.pill_gap))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(crate::theme().surface_container_high)))
            .child(
                div()
                    .whitespace_nowrap()
                    .text_size(u(m.pill_text))
                    .text_color(rgb(crate::theme().body))
                    .child(format!("Group · {}", group_label(active))),
            )
            .child(
                gpui::svg()
                    .path("icons/chevron.svg")
                    .flex_none()
                    .size(u(m.chevron))
                    .text_color(rgb(crate::theme().on_surface_variant))
                    .when(open, |d| {
                        d.with_transformation(gpui::Transformation::rotate(gpui::radians(
                            std::f32::consts::PI,
                        )))
                    }),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                // The click that closes the menu also lands on the button, so don't reopen it.
                let just_closed = this
                    .group_closed
                    .is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(300));
                this.group_open = !this.group_open && !just_closed;
                cx.notify();
            }));
        let items = GROUPS.map(|candidate| {
            let on = candidate == active;
            div()
                .id(group_label(candidate))
                .px(u(12.))
                .py(u(8.))
                .rounded(u(7.))
                .flex()
                .items_center()
                .justify_between()
                .gap(u(10.))
                .text_size(u(13.))
                .cursor_pointer()
                .text_color(rgb(if on {
                    crate::theme().primary_text
                } else {
                    crate::theme().body
                }))
                .when(on, |d| d.bg(rgb(crate::theme().surface_container_highest)))
                .hover(|d| {
                    d.bg(rgb(crate::theme().surface_container_highest))
                        .text_color(rgb(if on {
                            crate::theme().primary_text
                        } else {
                            crate::theme().on_surface
                        }))
                })
                .child(group_label(candidate))
                .when(on, |d| {
                    d.child(crate::check(14., crate::theme().primary_text))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.pick_group(candidate, cx);
                    this.group_open = false;
                }))
        });
        let panel = div()
            .id("group-menu")
            .mt(u(6.))
            .w(u(200.))
            .p(u(5.))
            .rounded(u(10.))
            .border_1()
            .border_color(rgb(crate::theme().outline))
            .bg(rgb(crate::theme().surface_container_high))
            .shadow_lg()
            .occlude()
            .children(items)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.group_open = false;
                this.group_closed = Some(std::time::Instant::now());
                cx.notify();
            }));
        // Drawn after the cards so it sits on top of them.
        div()
            .flex_none()
            .relative()
            .child(button)
            .when(open, |d| {
                let panel = panel.absolute().left_0().with_animation(
                    "group-in",
                    gpui::Animation::new(std::time::Duration::from_millis(140))
                        .with_easing(gpui::ease_out_quint()),
                    move |d, t| d.opacity(t).top(u(m.pill_h - 6. * (1. - t))),
                );
                d.child(gpui::deferred(panel).with_priority(1))
            })
            .into_any_element()
    }

    /// Groups `shown` (positions into `series`) for a non-default grouping. Each group's `items` are positions in `shown`.
    fn group_series(&self, group: LibraryGroup, hide_komga: bool) -> Vec<Group> {
        let mut groups: Vec<Group> = vec![];
        match group {
            LibraryGroup::Source => {
                let mut by_name: Vec<(String, Vec<usize>)> = vec![];
                for (pos, &series) in self.shown.iter().enumerate() {
                    let name =
                        crate::sources::visible_name(&self.series[series].source_name, hide_komga)
                            .to_string();
                    add_to_group(
                        &mut by_name,
                        if name.is_empty() {
                            "Unknown".to_string()
                        } else {
                            name
                        },
                        pos,
                    );
                }
                by_name.sort_by(|a, b| a.0.cmp(&b.0));
                groups = by_name
                    .into_iter()
                    .map(|(name, items)| Group { name, items })
                    .collect();
            }
            LibraryGroup::Tag => {
                let mut by_name: Vec<(String, Vec<usize>)> = vec![];
                for (pos, &series) in self.shown.iter().enumerate() {
                    let genre = self.series[series].manga["genre"]
                        .as_str()
                        .unwrap_or_default();
                    let mut tags: Vec<&str> = genre
                        .split(',')
                        .map(str::trim)
                        .filter(|t| !t.is_empty())
                        .collect();
                    tags.dedup();
                    for tag in tags {
                        add_to_group(&mut by_name, tag.to_string(), pos);
                    }
                }
                // Animetail drops tags with too few members and leaves untagged series out entirely.
                by_name.retain(|(_, items)| items.len() > 3);
                by_name.sort_by(|a, b| a.0.cmp(&b.0));
                groups = by_name
                    .into_iter()
                    .map(|(name, items)| Group { name, items })
                    .collect();
            }
            LibraryGroup::Status => {
                let mut by_status: Vec<(i64, String, Vec<usize>)> = vec![];
                for (pos, &series) in self.shown.iter().enumerate() {
                    let status = self.series[series].manga["status"].as_i64().unwrap_or(0);
                    match by_status
                        .iter_mut()
                        .find(|(o, _, _)| *o == status_order(status))
                    {
                        Some((_, _, items)) => items.push(pos),
                        None => by_status.push((
                            status_order(status),
                            status_label(status).to_string(),
                            vec![pos],
                        )),
                    }
                }
                by_status.sort_by_key(|(o, _, _)| *o);
                groups = by_status
                    .into_iter()
                    .map(|(_, name, items)| Group { name, items })
                    .collect();
            }
            LibraryGroup::TrackStatus => {
                let mut by_status: Vec<(i64, String, Vec<usize>)> = vec![];
                for (pos, &series) in self.shown.iter().enumerate() {
                    let first = self.series[series]
                        .tracks
                        .iter()
                        .find_map(|t| track_status(t.tracker, t.status));
                    let (order, label) = first.unwrap_or((6, "Not tracked"));
                    match by_status.iter_mut().find(|(o, _, _)| *o == order) {
                        Some((_, _, items)) => items.push(pos),
                        None => by_status.push((order, label.to_string(), vec![pos])),
                    }
                }
                by_status.sort_by_key(|(o, _, _)| *o);
                groups = by_status
                    .into_iter()
                    .map(|(_, name, items)| Group { name, items })
                    .collect();
            }
            LibraryGroup::Ungrouped => {
                let mut by_cat: Vec<(String, Vec<usize>)> = vec![];
                let mut ungrouped: Vec<usize> = vec![];
                for (pos, &series) in self.shown.iter().enumerate() {
                    let cats = &self.series[series].categories;
                    if cats.is_empty() {
                        ungrouped.push(pos);
                    } else {
                        for &order in cats {
                            add_to_group(&mut by_cat, self.category_name(order), pos);
                        }
                    }
                }
                let order_key: std::collections::HashMap<String, usize> = self
                    .shelves
                    .iter()
                    .enumerate()
                    .map(|(i, c)| (c.name.clone(), i))
                    .collect();
                by_cat.sort_by_key(|(name, _)| order_key.get(name).copied().unwrap_or(usize::MAX));
                groups = by_cat
                    .into_iter()
                    .map(|(name, items)| Group { name, items })
                    .collect();
                if !ungrouped.is_empty() {
                    groups.push(Group {
                        name: "Default".to_string(),
                        items: ungrouped,
                    });
                }
            }
            LibraryGroup::Default => {}
        }
        groups
    }

    /// A category's display name, or its order number for one that isn't shown.
    fn category_name(&self, order: i64) -> String {
        self.shelves
            .iter()
            .find(|c| c.order == order)
            .map(|c| c.name.clone())
            .unwrap_or_else(|| order.to_string())
    }

    fn select_check(on: bool, i: usize) -> AnyElement {
        div()
            .id(("lib-check", i))
            .absolute()
            .top(u(8.))
            .right(u(8.))
            .size(u(24.))
            .rounded(u(6.))
            .border_1()
            .flex()
            .items_center()
            .justify_center()
            .when(on, |d| {
                d.bg(rgb(crate::theme().primary))
                    .border_color(rgb(crate::theme().primary))
                    .child(crate::check(14., crate::theme().background))
            })
            .when(!on, |d| {
                d.bg(crate::with_alpha(crate::theme().background, 0xCC))
                    .border_color(rgb(crate::theme().on_surface))
            })
            .into_any_element()
    }

    fn toggle_selected(&mut self, i: usize, cx: &mut Context<Self>) {
        if !self.selected.remove(&i) {
            self.selected.insert(i);
        }
        cx.notify();
    }

    fn enter_selection(&mut self, i: usize, cx: &mut Context<Self>) {
        self.selecting = true;
        self.selected.insert(i);
        self.relayout = true;
        cx.notify();
    }

    fn toggle_group_selection(&mut self, g: usize, cx: &mut Context<Self>) {
        let Some(group) = self.groups.get(g) else {
            return;
        };
        let members: Vec<usize> = group
            .items
            .iter()
            .filter_map(|&pos| self.shown.get(pos).copied())
            .collect();
        if members.is_empty() {
            return;
        }
        let selected_now = toggle_group_members(&mut self.selected, &members);
        if selected_now && !self.selecting {
            self.selecting = true;
            self.relayout = true;
        }
        cx.notify();
    }

    fn end_selection(&mut self, cx: &mut Context<Self>) {
        self.selecting = false;
        self.selected.clear();
        self.move_menu = None;
        self.relayout = true;
        cx.notify();
    }

    /// Marks every visible chapter of each selected series read or unread.
    fn mark_selected(&mut self, read: bool, cx: &mut Context<Self>) {
        let targets: Vec<(String, String, Value, Vec<String>)> = self
            .selected
            .iter()
            .map(|&i| {
                let s = &self.series[i];
                let urls = s
                    .chapters
                    .iter()
                    .filter_map(|c| c["url"].as_str().map(String::from))
                    .collect();
                (
                    s.source.clone(),
                    s.source_name.clone(),
                    s.manga.clone(),
                    urls,
                )
            })
            .collect();
        self.store.update(cx, |store, cx| {
            for (source, name, manga, urls) in &targets {
                store.update(source, name, manga, cx, |s| s.mark(urls, read));
                if read {
                    store.sync_tracks_on_mark_read(
                        source,
                        manga["url"].as_str().unwrap_or_default(),
                        cx,
                    );
                }
            }
        });
        crate::sync::run(self.store.clone(), cx);
        self.end_selection(cx);
    }

    /// Removes each selected series from the library, ready to be undone.
    fn remove_selected(&mut self, cx: &mut Context<Self>) {
        let targets: Vec<(String, String)> = self
            .selected
            .iter()
            .map(|&i| {
                let s = &self.series[i];
                (s.source.clone(), s.url().to_string())
            })
            .collect();
        self.store.update(cx, |store, cx| {
            store.remove_from_library(&targets, cx);
        });
        crate::sync::run(self.store.clone(), cx);
        self.end_selection(cx);
    }

    /// Moves every selected series into the built-in Default category (clears custom categories).
    fn set_default_category(&mut self, cx: &mut Context<Self>) {
        let targets: Vec<(String, String, Value)> = self
            .selected
            .iter()
            .map(|&i| {
                let s = &self.series[i];
                (s.source.clone(), s.source_name.clone(), s.manga.clone())
            })
            .collect();
        self.store.update(cx, |store, cx| {
            for (source, name, manga) in &targets {
                store.update(source, name, manga, cx, |s| s.categories.clear());
            }
        });
        crate::sync::run(self.store.clone(), cx);
    }

    /// Adds or removes `order` from every selected series, per its presence in each.
    fn toggle_category(&mut self, order: i64, cx: &mut Context<Self>) {
        let targets: Vec<(String, String, Value)> = self
            .selected
            .iter()
            .map(|&i| {
                let s = &self.series[i];
                (s.source.clone(), s.source_name.clone(), s.manga.clone())
            })
            .collect();
        self.store.update(cx, |store, cx| {
            for (source, name, manga) in &targets {
                store.update(source, name, manga, cx, |s| {
                    match s.categories.iter().position(|o| *o == order) {
                        Some(i) => _ = s.categories.remove(i),
                        None => s.categories.push(order),
                    }
                });
            }
        });
        crate::sync::run(self.store.clone(), cx);
    }

    fn move_category_menu(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) -> AnyElement {
        let first = self.selected.iter().next().copied();
        let current: Vec<i64> = first
            .map(|i| self.series[i].categories.clone())
            .unwrap_or_default();
        let default_on = current.is_empty();
        let default_row = div()
            .id("move-category-default")
            .px(u(12.))
            .py(u(7.))
            .flex()
            .items_center()
            .gap(u(10.))
            .rounded(u(6.))
            .text_size(u(13.))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(crate::theme().surface_container_highest)))
            .child(
                div()
                    .flex_none()
                    .size(u(16.))
                    .rounded(u(4.))
                    .border_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(default_on, |d| {
                        d.bg(rgb(crate::theme().primary))
                            .border_color(rgb(crate::theme().primary))
                            .child(crate::check(12., crate::theme().background))
                    })
                    .when(!default_on, |d| d.border_color(rgb(crate::theme().outline))),
            )
            .child(div().flex_1().min_w_0().truncate().child("Default"))
            .on_click(cx.listener(|this, _, _, cx| this.set_default_category(cx)))
            .into_any_element();
        let categories: Vec<AnyElement> = std::iter::once(default_row)
            .chain(self.store.read(cx).categories().into_iter().map(|c| {
                let (order, on) = (c.order, current.contains(&c.order));
                div()
                    .id(("move-category", order as usize))
                    .px(u(12.))
                    .py(u(7.))
                    .flex()
                    .items_center()
                    .gap(u(10.))
                    .rounded(u(6.))
                    .text_size(u(13.))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(crate::theme().surface_container_highest)))
                    .child(
                        div()
                            .flex_none()
                            .size(u(16.))
                            .rounded(u(4.))
                            .border_1()
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(on, |d| {
                                d.bg(rgb(crate::theme().primary))
                                    .border_color(rgb(crate::theme().primary))
                                    .child(crate::check(12., crate::theme().background))
                            })
                            .when(!on, |d| d.border_color(rgb(crate::theme().outline))),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(c.name))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_category(order, cx)))
                    .into_any_element()
            }))
            .collect();
        let menu = div()
            .id("move-menu")
            .occlude()
            .w(u(220.))
            .p(u(5.))
            .rounded(u(10.))
            .border_1()
            .border_color(rgb(crate::theme().outline))
            .bg(rgb(crate::theme().surface_container_high))
            .shadow_lg()
            .children(categories)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.move_menu = None;
                cx.notify();
            }));
        gpui::deferred(
            gpui::anchored()
                .position(at)
                .snap_to_window_with_margin(u(8.))
                .child(menu),
        )
        .with_priority(2)
        .into_any_element()
    }

    fn display_menu(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let mode = self.effective_display_mode(cx);
        let badges = self.store.read(cx).prefs().library_badges;
        let open = self.display_open;
        let m = toolbar_metrics(crate::density());
        let button = div()
            .id("display")
            .h(u(m.pill_h))
            .px(u(m.pill_px))
            .rounded(u(m.pill_h * 0.5))
            .border_1()
            .border_color(rgb(crate::theme().outline))
            .flex()
            .items_center()
            .gap(u(m.pill_gap))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(crate::theme().surface_container_high)))
            .child(
                div()
                    .whitespace_nowrap()
                    .text_size(u(m.pill_text))
                    .text_color(rgb(crate::theme().body))
                    .child(format!("Display · {}", display_mode_label(mode))),
            )
            .child(
                gpui::svg()
                    .path("icons/chevron.svg")
                    .flex_none()
                    .size(u(m.chevron))
                    .text_color(rgb(crate::theme().on_surface_variant))
                    .when(open, |d| {
                        d.with_transformation(gpui::Transformation::rotate(gpui::radians(
                            std::f32::consts::PI,
                        )))
                    }),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                let just_closed = this
                    .display_closed
                    .is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(300));
                this.display_open = !this.display_open && !just_closed;
                cx.notify();
            }));
        let mode_items = DISPLAY_MODES.map(|(candidate, label)| {
            let on = candidate == mode;
            div()
                .id(("disp-mode", candidate as usize))
                .px(u(12.))
                .py(u(7.))
                .rounded(u(7.))
                .flex()
                .items_center()
                .justify_between()
                .gap(u(10.))
                .text_size(u(13.))
                .cursor_pointer()
                .text_color(rgb(if on {
                    crate::theme().primary_text
                } else {
                    crate::theme().body
                }))
                .when(on, |d| d.bg(rgb(crate::theme().surface_container_highest)))
                .hover(|d| {
                    d.bg(rgb(crate::theme().surface_container_highest))
                        .text_color(rgb(if on {
                            crate::theme().primary_text
                        } else {
                            crate::theme().on_surface
                        }))
                })
                .child(label)
                .when(on, |d| {
                    d.child(crate::check(14., crate::theme().primary_text))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.list_override = false;
                    this.store.update(cx, |store, cx| {
                        store.save_prefs(cx, |p| p.library_display_mode = candidate)
                    });
                    this.display_open = false;
                    this.relayout = true;
                    cx.notify();
                }))
        });
        let badge_defs: [(&'static str, bool, fn(&mut LibraryBadges)); 4] = [
            ("Unread", badges.unread, |b| b.unread = !b.unread),
            ("Downloaded", badges.downloaded, |b| {
                b.downloaded = !b.downloaded
            }),
            ("Local", badges.local, |b| b.local = !b.local),
            ("Language", badges.language, |b| b.language = !b.language),
        ];
        let badge_items = badge_defs.map(|(label, on, flip)| {
            div()
                .id(SharedString::from(format!("disp-badge-{label}")))
                .px(u(12.))
                .py(u(7.))
                .rounded(u(7.))
                .flex()
                .items_center()
                .justify_between()
                .gap(u(10.))
                .text_size(u(13.))
                .cursor_pointer()
                .text_color(rgb(if on {
                    crate::theme().on_surface
                } else {
                    crate::theme().body
                }))
                .hover(|d| {
                    d.bg(rgb(crate::theme().surface_container_highest))
                        .text_color(rgb(crate::theme().on_surface))
                })
                .child(label)
                .child(
                    div()
                        .flex_none()
                        .size(u(16.))
                        .rounded(u(4.))
                        .border_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(on, |d| {
                            d.bg(rgb(crate::theme().primary))
                                .border_color(rgb(crate::theme().primary))
                                .child(crate::check(11., crate::theme().background))
                        })
                        .when(!on, |d| d.border_color(rgb(crate::theme().outline))),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.store.update(cx, |store, cx| {
                        store.save_prefs(cx, |p| flip(&mut p.library_badges))
                    });
                    cx.notify();
                }))
        });
        let section_hdr = |text: &'static str| {
            div()
                .px(u(12.))
                .pt(u(6.))
                .pb(u(4.))
                .text_size(u(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(crate::theme().on_surface_faint))
                .child(text)
        };
        let panel = div()
            .id("display-menu")
            .mt(u(6.))
            .w(u(220.))
            .p(u(5.))
            .rounded(u(10.))
            .border_1()
            .border_color(rgb(crate::theme().outline))
            .bg(rgb(crate::theme().surface_container_high))
            .shadow_lg()
            .occlude()
            .child(section_hdr("Display mode"))
            .children(mode_items)
            .child(
                div()
                    .my(u(4.))
                    .h(px(1.))
                    .bg(rgb(crate::theme().outline_variant)),
            )
            .child(section_hdr("Badges"))
            .children(badge_items)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.display_open = false;
                this.display_closed = Some(std::time::Instant::now());
                cx.notify();
            }));
        div()
            .flex_none()
            .relative()
            .child(button)
            .when(open, |d| {
                let panel = panel.absolute().right_0().with_animation(
                    "display-in",
                    gpui::Animation::new(std::time::Duration::from_millis(140))
                        .with_easing(gpui::ease_out_quint()),
                    move |d, t| d.opacity(t).top(u(m.pill_h - 6. * (1. - t))),
                );
                d.child(gpui::deferred(panel).with_priority(1))
            })
            .into_any_element()
    }

    /// The header's right-hand controls: sort/layout normally, batch actions while selecting.
    fn right_controls(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let m = toolbar_metrics(crate::density());
        let mut controls = if self.selecting {
            div().flex().flex_wrap().items_center().gap(u(m.bar_gap))
        } else {
            div().flex_none().flex().items_center().gap(u(m.bar_gap))
        };
        if self.selecting {
            let n = self.selected.len();
            controls = controls
                .child(
                    div()
                        .text_size(u(13.))
                        .text_color(rgb(crate::theme().on_surface_variant))
                        .child(format!("{n} selected")),
                )
                .child(
                    crate::catalog::small_button("sel-all", "All", false).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.selected = this.shown.iter().copied().collect();
                            cx.notify();
                        },
                    )),
                )
                .child(
                    crate::catalog::small_button("sel-invert", "Invert", false).on_click(
                        cx.listener(|this, _, _, cx| {
                            let shown = this.shown.clone();
                            for i in shown {
                                if !this.selected.remove(&i) {
                                    this.selected.insert(i);
                                }
                            }
                            cx.notify();
                        }),
                    ),
                )
                .child(
                    crate::catalog::small_button("sel-none", "None", false).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.selected.clear();
                            cx.notify();
                        },
                    )),
                )
                .child(
                    crate::catalog::small_button("sel-read", "Mark read", false)
                        .on_click(cx.listener(|this, _, _, cx| this.mark_selected(true, cx))),
                )
                .child(
                    crate::catalog::small_button("sel-unread", "Mark unread", false)
                        .on_click(cx.listener(|this, _, _, cx| this.mark_selected(false, cx))),
                )
                .child(
                    crate::catalog::small_button("sel-move", "Move to category", false).on_click(
                        cx.listener(|this, _, window, cx| {
                            if !this.selected.is_empty() {
                                this.move_menu = Some(window.mouse_position());
                            }
                            cx.notify();
                        }),
                    ),
                )
                .child(
                    crate::catalog::small_button("sel-remove", "Remove", false)
                        .on_click(cx.listener(|this, _, _, cx| this.remove_selected(cx))),
                )
                .child(
                    crate::catalog::small_button("sel-done", "Done", true)
                        .on_click(cx.listener(|this, _, _, cx| this.end_selection(cx))),
                );
            if let Some(at) = self.move_menu {
                controls = controls.child(self.move_category_menu(at, cx));
            }
        } else {
            controls = controls
                .child(self.sort_menu(cx))
                .child(self.group_menu(cx))
                .child(self.display_menu(cx))
                .when(!self.shown.is_empty(), |d| {
                    d.child(
                        crate::catalog::small_button("lib-random", "Random", false).on_click(
                            cx.listener(|this, _, _, cx| {
                                if this.shown.is_empty() {
                                    return;
                                }
                                this.random_picks = this.random_picks.wrapping_add(1);
                                let pick =
                                    (random_key(now_ms(), this.shown.len() ^ this.random_picks)
                                        as usize)
                                        % this.shown.len();
                                let ix = this.shown[pick];
                                this.open(ix, cx);
                            }),
                        ),
                    )
                })
                .child(
                    crate::catalog::small_button("select", "Select", false).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.selecting = true;
                            this.relayout = true;
                            cx.notify();
                        },
                    )),
                );
        }
        controls.into_any_element()
    }

    fn pick_sort(&mut self, sort: LibrarySort, cx: &mut Context<Self>) {
        let (current, asc) = {
            let p = self.store.read(cx).prefs();
            effective_sort(p, self.category)
        };
        // With categorized display on and a category tab chosen, the sort belongs to that category.
        let category = {
            let p = self.store.read(cx).prefs();
            if p.categorized_display {
                self.category
            } else {
                None
            }
        };
        self.store.update(cx, |store, cx| {
            store.save_prefs(cx, |p| {
                if let Some(order) = category {
                    if sort == LibrarySort::Random {
                        p.category_sorts.insert(order, (sort, false));
                        p.library_random_seed = now_ms();
                    } else if sort == current {
                        p.category_sorts.insert(order, (sort, !asc));
                    } else {
                        p.category_sorts.insert(order, (sort, asc));
                    }
                } else if sort == LibrarySort::Random {
                    p.library_sort = sort;
                    p.library_random_seed = now_ms();
                } else if sort == current {
                    p.library_sort_asc = !asc;
                } else {
                    p.library_sort = sort;
                }
            });
        });
        self.relayout = true;
        cx.notify();
    }

    fn pick_group(&mut self, group: LibraryGroup, cx: &mut Context<Self>) {
        self.store.update(cx, |store, cx| {
            store.save_prefs(cx, |p| p.library_group = group);
        });
        self.relayout = true;
        cx.notify();
    }

    fn set_filter(&mut self, i: usize, state: TriState, cx: &mut Context<Self>) {
        self.store.update(cx, |store, cx| {
            store.save_prefs(cx, |p| filter_set(&mut p.library_filters, i, state));
        });
        self.relayout = true;
        cx.notify();
    }

    fn filters_menu(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let filters = self.store.read(cx).prefs().library_filters;
        let active = filters.active();
        let open = self.filters_open;
        let m = toolbar_metrics(crate::density());
        let button = div()
            .id("filters")
            .h(u(m.pill_h))
            .px(u(m.pill_px))
            .rounded(u(m.pill_h * 0.5))
            .border_1()
            .border_color(rgb(crate::theme().outline))
            .flex()
            .items_center()
            .gap(u(m.pill_gap))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(crate::theme().surface_container_high)))
            .child(
                div()
                    .whitespace_nowrap()
                    .text_size(u(m.pill_text))
                    .text_color(rgb(crate::theme().body))
                    .child(format!("Filters · {active}")),
            )
            .child(
                gpui::svg()
                    .path("icons/chevron.svg")
                    .flex_none()
                    .size(u(m.chevron))
                    .text_color(rgb(crate::theme().on_surface_variant))
                    .when(open, |d| {
                        d.with_transformation(gpui::Transformation::rotate(gpui::radians(
                            std::f32::consts::PI,
                        )))
                    }),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                // The click that closes the menu also lands on the button, so don't reopen it.
                let just_closed = this
                    .filters_closed
                    .is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(300));
                this.filters_open = !this.filters_open && !just_closed;
                cx.notify();
            }));
        let rows = (0..FILTER_LABELS.len()).map(|i| {
            let state = filter_state(filters, i);
            let chips = TRI_CHOICES.map(|(choice, name)| {
                let on = choice == state;
                div()
                    .id(format!("filter-{i}-{name}"))
                    .px(u(10.))
                    .py(u(4.))
                    .rounded(u(14.))
                    .text_size(u(12.))
                    .cursor_pointer()
                    .text_color(rgb(if on {
                        crate::theme().background
                    } else {
                        crate::theme().body
                    }))
                    .when(on, |d| {
                        d.bg(rgb(crate::theme().primary))
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!on, |d| {
                        d.border_1()
                            .border_color(rgb(crate::theme().outline))
                            .hover(|s| {
                                s.bg(rgb(crate::theme().surface_container_highest))
                                    .text_color(rgb(crate::theme().on_surface))
                            })
                    })
                    .child(name)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_filter(i, choice, cx)))
            });
            div()
                .px(u(12.))
                .py(u(6.))
                .flex()
                .items_center()
                .justify_between()
                .gap(u(10.))
                .child(
                    div()
                        .flex_1()
                        .whitespace_nowrap()
                        .text_size(u(13.))
                        .text_color(rgb(crate::theme().body))
                        .child(FILTER_LABELS[i]),
                )
                .child(div().flex_none().flex().gap(u(6.)).children(chips))
        });
        let panel = div()
            .id("filters-menu")
            .mt(u(6.))
            .w(u(360.))
            .p(u(5.))
            .rounded(u(10.))
            .border_1()
            .border_color(rgb(crate::theme().outline))
            .bg(rgb(crate::theme().surface_container_high))
            .shadow_lg()
            .occlude()
            .children(rows)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.filters_open = false;
                this.filters_closed = Some(std::time::Instant::now());
                cx.notify();
            }));
        // Drawn after the cards so it sits on top of them.
        div()
            .flex_none()
            .relative()
            .child(button)
            .when(open, |d| {
                let panel = panel.absolute().left_0().with_animation(
                    "filters-in",
                    gpui::Animation::new(std::time::Duration::from_millis(140))
                        .with_easing(gpui::ease_out_quint()),
                    move |d, t| d.opacity(t).top(u(m.pill_h - 6. * (1. - t))),
                );
                d.child(gpui::deferred(panel).with_priority(1))
            })
            .into_any_element()
    }
    fn line(&mut self, row: usize, cx: &mut Context<Self>) -> AnyElement {
        let i = self.shown[row];
        // Keeps the first cover as far down as in the grid
        let above = if row == 0 { 16. } else { 0. };
        let image = self.cover_of(i, cx);
        let badges = self.store.read(cx).prefs().library_badges;
        let hide_komga = self.store.read(cx).prefs().hide_komga_source_name;
        let dl = self.downloaded_counts[i];
        let lang = self.source_langs[i].clone();
        let s = &self.series[i];
        let source_label = crate::sources::visible_name(&s.source_name, hide_komga).to_string();
        let is_local = s.source == crate::local::ID;
        let chapter = s.progress.as_ref().map_or_else(
            || format!("{} chapters", s.chapters.len()),
            |p| p.chapter_name.clone(),
        );
        let when = s
            .progress
            .as_ref()
            .map_or(String::new(), |p| ago(p.at, now_ms()));
        let unread = self.stats[i].unread_chapters;
        let caught_up = self.stats[i].caught_up;
        let (selecting, selected) = (self.selecting, self.selected.contains(&i));
        let row = div()
            .id(("line", i))
            .relative()
            .px(u(6.))
            .py(u(8.))
            .flex()
            .items_center()
            .gap(u(16.))
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .cursor_pointer()
            .hover(|d| d.bg(rgb(crate::theme().surface_container_high)))
            .when(selecting, |d| {
                d.child(
                    div()
                        .id(("line-check", i))
                        .flex_none()
                        .size(u(18.))
                        .rounded(u(5.))
                        .border_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(selected, |d| {
                            d.bg(rgb(crate::theme().primary))
                                .border_color(rgb(crate::theme().primary))
                                .child(crate::check(12., crate::theme().background))
                        })
                        .when(!selected, |d| d.border_color(rgb(crate::theme().outline))),
                )
            })
            .child(div().flex_none().child(cover(image, "", 40., 56., 0)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .truncate()
                            .child(s.title().to_string()),
                    )
                    .child(
                        div()
                            .text_size(u(13.))
                            .text_color(rgb(crate::theme().on_surface_variant))
                            .truncate()
                            .child(chapter),
                    ),
            )
            .when(badges.local && is_local, |d| {
                d.child(cover_pill(
                    "LOCAL",
                    crate::theme().surface_container_highest,
                    crate::theme().on_surface_variant,
                ))
            })
            .when(badges.language && !lang.is_empty(), |d| {
                d.child(cover_pill(
                    &lang,
                    crate::theme().surface_container_highest,
                    crate::theme().on_surface_variant,
                ))
            })
            .when(badges.downloaded && dl > 0, |d| {
                d.child(cover_pill(
                    &format!("↓{dl}"),
                    crate::theme().secondary_container,
                    crate::theme().on_secondary_container,
                ))
            })
            .child(
                div()
                    .w(u(160.))
                    .flex_none()
                    .truncate()
                    .text_size(u(13.))
                    .text_color(rgb(crate::theme().on_surface_variant))
                    .child(source_label),
            )
            .child(
                div()
                    .w(u(110.))
                    .flex_none()
                    .text_size(u(13.))
                    .text_color(rgb(crate::theme().on_surface_variant))
                    .child(when),
            )
            .child(
                div()
                    .w(u(70.))
                    .flex_none()
                    .flex()
                    .justify_end()
                    .font_family(crate::fonts::mono())
                    .text_size(u(12.))
                    .text_color(rgb(crate::theme().primary_text))
                    .map(|d| {
                        if badges.unread && unread > 0 {
                            d.child(format!("{unread} new"))
                        } else if caught_up || (!badges.unread && unread == 0) {
                            d.child(crate::check(16., crate::theme().primary_text))
                        } else {
                            d
                        }
                    }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| this.menu(i, ev.position, cx)),
            )
            .child(crate::long_press_target(cx.listener(
                move |this, _ev: &gpui::LongPressEvent, _, cx| {
                    if this.selecting {
                        this.toggle_selected(i, cx);
                    } else {
                        this.enter_selection(i, cx);
                    }
                },
            )))
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.selecting {
                    this.toggle_selected(i, cx);
                } else {
                    this.open(i, cx);
                }
            }));
        div()
            .w_full()
            .px(u(crate::page_pad()))
            .pt(u(above))
            .child(row)
            .into_any_element()
    }

    fn card(&mut self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let image = self.cover_of(i, cx);
        let icon = self.source_icon(i, cx).filter(|_| image.is_some());
        let mode = self.effective_display_mode(cx);
        let badges = self.store.read(cx).prefs().library_badges;
        let hide_komga = self.store.read(cx).prefs().hide_komga_source_name;
        let dl = self.downloaded_counts[i];
        let lang = self.source_langs[i].clone();
        let s = &self.series[i];
        let source_label = crate::sources::visible_name(&s.source_name, hide_komga).to_string();
        let is_local = s.source == crate::local::ID;
        let st = self.stats[i];
        let title = s.title().to_string();
        let sub = match st.unread {
            _ if st.caught_up => format!("Caught up · {source_label}"),
            0 => source_label,
            n => format!("{n} new · {source_label}"),
        };
        let (selecting, selected) = (self.selecting, self.selected.contains(&i));
        div()
            .id(("lib", i))
            .relative()
            .w(u(self.card_w))
            .flex()
            .flex_col()
            .gap_2()
            .cursor_pointer()
            .child(
                div()
                    .relative()
                    .child(card_cover(
                        cover(image, &title, self.card_w, self.card_w * CARD_H / CARD_W, 0),
                        &title,
                        if badges.unread { st.unread_chapters } else { 0 },
                        if badges.downloaded { dl } else { 0 },
                        badges.local && is_local,
                        if badges.language { &lang } else { "" },
                        st.read_fraction,
                        st.caught_up,
                        mode == LibraryDisplayMode::CompactGrid,
                        selecting,
                    ))
                    .children(icon.map(|icon| {
                        div()
                            .absolute()
                            .bottom(u(8.))
                            .right(u(8.))
                            .size(u(24.))
                            .rounded(u(6.))
                            .overflow_hidden()
                            .child(gpui::img(icon).size_full())
                    }))
                    .when(selecting, |d| d.child(Self::select_check(selected, i))),
            )
            .when(mode == LibraryDisplayMode::ComfortableGrid, |d| {
                d.child(
                    div()
                        .text_size(u(13.5))
                        .font_weight(FontWeight::MEDIUM)
                        .truncate()
                        .child(title),
                )
                .child(
                    div()
                        .mt(u(-5.))
                        .text_size(u(12.))
                        .text_color(rgb(crate::theme().on_surface_faint))
                        .truncate()
                        .child(sub),
                )
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| this.menu(i, ev.position, cx)),
            )
            .child(crate::long_press_target(cx.listener(
                move |this, _ev: &gpui::LongPressEvent, _, cx| {
                    if this.selecting {
                        this.toggle_selected(i, cx);
                    } else {
                        this.enter_selection(i, cx);
                    }
                },
            )))
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.selecting {
                    this.toggle_selected(i, cx);
                } else {
                    this.open(i, cx);
                }
            }))
            .into_any_element()
    }

    fn drop_card(&mut self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let key = self.drop_key(i);
        let (lp_key, click_key) = (key.clone(), key.clone());
        let (selecting, selected) = (self.updates_selecting, self.updates_selected.contains(&key));
        let si = self.drops[i].series;
        let chapters = self.drops[i].chapters.clone();
        let image = self.cover_of(si, cx);
        let s = &self.series[si];
        let read = s.read_flags(&s.chapters);
        let is_new = |ci: usize| !read[ci];
        let fresh: Vec<usize> = chapters.iter().copied().filter(|&ci| is_new(ci)).collect();
        // Start from the oldest new one, so nothing gets skipped.
        let open = fresh.iter().max().or(chapters.iter().max()).copied();
        let shown = 3;
        let lines: Vec<AnyElement> = chapters
            .iter()
            .take(shown)
            .map(|&ci| {
                let new = is_new(ci);
                div()
                    .flex()
                    .items_center()
                    .gap(u(8.))
                    .text_size(u(13.5))
                    .text_color(rgb(if new {
                        crate::theme().body
                    } else {
                        crate::theme().on_surface_faint
                    }))
                    .child(div().flex_none().size(u(5.)).rounded(u(3.)).bg(rgb(if new {
                        crate::theme().primary
                    } else {
                        crate::theme().outline
                    })))
                    .child(
                        div().min_w_0().truncate().child(
                            s.chapters[ci]["name"]
                                .as_str()
                                .unwrap_or("Chapter")
                                .to_string(),
                        ),
                    )
                    .into_any_element()
            })
            .collect();
        let more = chapters.len().saturating_sub(shown);
        let badge = if fresh.is_empty() {
            div()
        } else {
            div()
                .h(u(22.))
                .px(u(9.))
                .rounded(u(11.))
                .flex()
                .items_center()
                .bg(rgb(crate::theme().primary))
                .font_family(crate::fonts::mono())
                .text_size(u(11.))
                .text_color(rgb(crate::theme().background))
                .child(format!("{} new", fresh.len()))
        };
        let card = div()
            .id(("drop", i))
            .relative()
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| this.menu(si, ev.position, cx)),
            )
            .child(crate::long_press_target(cx.listener(
                move |this, _ev: &gpui::LongPressEvent, _, cx| {
                    if this.updates_selecting {
                        this.toggle_update_selected(lp_key.clone(), cx);
                    } else {
                        this.enter_updates_selection(lp_key.clone(), cx);
                    }
                },
            )))
            .flex()
            .gap(u(16.))
            .p(u(12.))
            .rounded(u(12.))
            .border_1()
            .border_color(rgb(if selected {
                crate::theme().primary
            } else {
                crate::theme().outline_variant
            }))
            .when(selected, |d| {
                d.bg(rgb(crate::theme().surface_container_high))
            })
            .cursor_pointer()
            .hover(|d| d.bg(rgb(crate::theme().surface_container_high)))
            .when(fresh.is_empty() && !selecting, |d| d.opacity(0.6))
            .child(
                div()
                    .id(("drop-cover", i))
                    .flex_none()
                    .when(!selecting, |d| {
                        d.on_click(cx.listener(move |this, _, _, cx| {
                            this.open(si, cx);
                            cx.stop_propagation();
                        }))
                    })
                    .child(cover(image, "", 52., 74., 0)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(u(5.))
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(u(10.))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(s.title().to_string()),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(u(12.))
                                    .text_color(rgb(crate::theme().on_surface_faint))
                                    .child(
                                        crate::sources::visible_name(
                                            &s.source_name,
                                            self.store.read(cx).prefs().hide_komga_source_name,
                                        )
                                        .to_string(),
                                    ),
                            ),
                    )
                    .children(lines)
                    .when(more > 0, |d| {
                        d.child(
                            div()
                                .pl(u(13.))
                                .text_size(u(12.5))
                                .text_color(rgb(crate::theme().on_surface_faint))
                                .child(format!("+{more} more")),
                        )
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(u(8.))
                    .child(badge)
                    .when(selecting, |d| {
                        d.child(
                            div()
                                .size(u(20.))
                                .rounded(u(5.))
                                .border_1()
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(selected, |d| {
                                    d.bg(rgb(crate::theme().primary))
                                        .border_color(rgb(crate::theme().primary))
                                        .child(crate::check(12., crate::theme().background))
                                })
                                .when(!selected, |d| d.border_color(rgb(crate::theme().outline))),
                        )
                    }),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.updates_selecting {
                    this.toggle_update_selected(click_key.clone(), cx);
                } else if let Some(ci) = open {
                    this.resume(si, Some(ci), cx);
                }
            }));
        card.h_full().into_any_element()
    }
}

/// "SUN 16 NOV" for a date in milliseconds.
fn day_label(ms: i64) -> String {
    const DAYS: [&str; 7] = ["THU", "FRI", "SAT", "SUN", "MON", "TUE", "WED"];
    const MONTHS: [&str; 12] = [
        "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
    ];
    let ymd = crate::manga::ymd(ms);
    let (month, day) = (
        ymd[5..7].parse::<usize>().unwrap_or(1),
        ymd[8..10].trim_start_matches('0').to_string(),
    );
    format!(
        "{} {day} {}",
        DAYS[ms.div_euclid(86_400_000).rem_euclid(7) as usize],
        MONTHS[month - 1]
    )
}

fn cover_pill(text: &str, bg: u32, fg: u32) -> Div {
    div()
        .flex_none()
        .h(u(22.))
        .min_w(u(22.))
        .px(u(7.))
        .rounded(u(11.))
        .flex()
        .items_center()
        .justify_center()
        .bg(rgb(bg))
        .font_family(crate::fonts::mono())
        .text_size(u(10.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(fg))
        .child(text.to_string())
}

/// A cover with configurable badges, reading progress bar, and optional compact title scrim.
#[allow(clippy::too_many_arguments)]
fn card_cover(
    cover: AnyElement,
    title: &str,
    unread: usize,
    downloaded: usize,
    is_local: bool,
    lang: &str,
    read: Option<f32>,
    caught_up: bool,
    compact_title: bool,
    hide_top_right: bool,
) -> impl IntoElement {
    let bar = read.or(caught_up.then_some(1.));
    let has_tl = downloaded > 0 || unread > 0 || caught_up;
    let has_tr = !hide_top_right && (is_local || !lang.is_empty());
    div()
        .relative()
        .rounded(u(4.))
        .overflow_hidden()
        .child(cover)
        .when(caught_up, |d| {
            d.child(
                div()
                    .absolute()
                    .inset_0()
                    .bg(crate::with_alpha(crate::theme().background, 0x99)),
            )
        })
        .when(has_tl, |d| {
            d.child(
                div()
                    .absolute()
                    .top(u(8.))
                    .left(u(8.))
                    .flex()
                    .items_center()
                    .gap(u(4.))
                    .when(downloaded > 0, |d| {
                        d.child(cover_pill(
                            &format!("↓{downloaded}"),
                            crate::theme().secondary_container,
                            crate::theme().on_secondary_container,
                        ))
                    })
                    .when(unread > 0, |d| {
                        d.child(cover_pill(
                            &unread.to_string(),
                            crate::theme().primary,
                            crate::theme().background,
                        ))
                    })
                    .when(caught_up && downloaded == 0 && unread == 0, |d| {
                        d.child(cover_pill("CAUGHT UP", 0x0D0C0B, crate::theme().on_surface))
                    }),
            )
        })
        .when(has_tr, |d| {
            d.child(
                div()
                    .absolute()
                    .top(u(8.))
                    .right(u(8.))
                    .flex()
                    .items_center()
                    .gap(u(4.))
                    .when(is_local, |d| {
                        d.child(
                            div()
                                .h(u(20.))
                                .px(u(6.))
                                .rounded(u(10.))
                                .flex()
                                .items_center()
                                .bg(crate::with_alpha(crate::theme().background, 0xCC))
                                .font_family(crate::fonts::mono())
                                .text_size(u(10.))
                                .text_color(rgb(crate::theme().on_surface))
                                .child("LOCAL"),
                        )
                    })
                    .when(!lang.is_empty(), |d| {
                        d.child(
                            div()
                                .h(u(20.))
                                .px(u(6.))
                                .rounded(u(10.))
                                .flex()
                                .items_center()
                                .bg(crate::with_alpha(crate::theme().background, 0xCC))
                                .font_family(crate::fonts::mono())
                                .text_size(u(10.))
                                .text_color(rgb(crate::theme().on_surface))
                                .child(lang.to_string()),
                        )
                    }),
            )
        })
        .when(compact_title, |d| {
            d.child(
                div()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .pt(u(22.))
                    .pb(u(if bar.is_some() { 10. } else { 8. }))
                    .px(u(8.))
                    .bg(crate::with_alpha(0x000000, 0xB8))
                    .child(
                        div()
                            .text_size(u(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .line_height(relative(1.2))
                            .line_clamp(2)
                            .text_color(rgb(0xFFFFFF))
                            .child(title.to_string()),
                    ),
            )
        })
        .when_some(bar, |d, f| {
            d.child(
                div()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .h(u(3.))
                    .bg(crate::with_alpha(crate::theme().background, 0x80))
                    .child(
                        div()
                            .h_full()
                            .w(relative(f))
                            .bg(rgb(crate::theme().primary)),
                    ),
            )
        })
}

impl Render for Library {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page_changed = self.page_seen != self.updates_page;
        if page_changed {
            self.selecting = false;
            self.selected.clear();
            self.move_menu = None;
            self.updates_selecting = false;
            self.updates_selected.clear();
        }
        let mode = self.effective_display_mode(cx);
        let as_list = mode == LibraryDisplayMode::List;
        if self.display_mode_seen != mode {
            self.display_mode_seen = mode;
            self.list.remeasure();
            self.relayout = true;
        }
        if self.zoom_seen != crate::zoom() {
            self.zoom_seen = crate::zoom();
            self.controls_h = u(64.);
            self.relayout = true;
        }
        let source_buttons_key = {
            let s = self.store.read(cx);
            let show = !self.updates_page && s.prefs().library_source_buttons;
            let pinned_only = s.prefs().library_source_buttons_pinned_only;
            let hide_komga = s.prefs().hide_komga_source_name;
            let ids = if show {
                filter_library_source_buttons(
                    self.registry.read(cx).browsable(s),
                    &s.prefs().pinned,
                    pinned_only,
                )
                .into_iter()
                .map(|src| src.id)
                .collect()
            } else {
                vec![]
            };
            (show, hide_komga, ids)
        };
        if self.source_buttons_seen != source_buttons_key {
            self.source_buttons_seen = source_buttons_key;
            self.list.remeasure();
            self.relayout = true;
        }
        let width = crate::content_width(window);
        let (was_width, was_cols) = (self.width, self.cols);
        self.width = width;
        (self.cols, self.card_w) = grid(width, crate::page_pad(), crate::library_gap(), CARD_W);
        let undo_count = self.store.read(cx).history_undo().len();
        self.undo_count = undo_count;
        let kept_selected: Option<std::collections::HashSet<(String, String)>> =
            if !self.selected.is_empty() {
                Some(
                    self.selected
                        .iter()
                        .filter_map(|&i| {
                            self.series
                                .get(i)
                                .map(|s| (s.source.clone(), s.url().to_string()))
                        })
                        .collect(),
                )
            } else {
                None
            };
        let disk = crate::downloads::disk_gen();
        if self.disk_seen != disk {
            self.disk_seen = disk;
            self.data_gen += 1;
        }
        let data_key = (self.data_gen, self.updates_page);
        if self.built_data != Some(data_key) {
            let store = self.store.read(cx);
            let area = if self.updates_page {
                crate::store::Area::Updates
            } else {
                crate::store::Area::Library
            };
            (self.series, self.stats) = store
                .library()
                .into_iter()
                .filter(|s| !store.hides_series(area, s))
                .cloned()
                .map(|mut s| {
                    // Counted before filtering, which drops chapters only a hidden scanlator has
                    let stats = store.stats(&s);
                    // Chapters after the scanlator filter. Not saved.
                    s.chapters = Arc::new(s.visible());
                    s.hidden_scanlators.clear();
                    s.scanlators_chosen = true;
                    (s, stats)
                })
                .unzip();
            self.library_len = self.series.len();
            let mut downloaded_counts = Vec::with_capacity(self.series.len());
            let mut source_langs = Vec::with_capacity(self.series.len());
            {
                let registry = self.registry.read(cx);
                for s in &self.series {
                    let source = registry.source_or_saved(&s.source, &s.source_name);
                    downloaded_counts
                        .push(crate::downloads::downloaded(&source, s.download_title()).len());
                    let lang = if source.id == crate::local::ID
                        || source.lang.is_empty()
                        || source.lang.eq_ignore_ascii_case("all")
                    {
                        String::new()
                    } else {
                        source.lang.to_uppercase()
                    };
                    source_langs.push(lang);
                }
            }
            self.downloaded_counts = downloaded_counts;
            self.source_langs = source_langs;
            self.show_default = !store.hides_category(crate::store::DEFAULT_CATEGORY);
            self.shelves = store
                .categories()
                .into_iter()
                .filter(|c| !store.hides_category(c.order))
                .collect();
            self.tab_order = store
                .category_display_order()
                .into_iter()
                .filter(|&o| match o {
                    crate::store::ALL_CATEGORY => true,
                    crate::store::DEFAULT_CATEGORY => self.show_default,
                    _ => self.shelves.iter().any(|c| c.order == o),
                })
                .collect();
            if self.category.is_some_and(|o| {
                if o == crate::store::DEFAULT_CATEGORY {
                    !self.show_default
                } else {
                    !self.shelves.iter().any(|c| c.order == o)
                }
            }) {
                self.category = None;
            }
            let reading: Vec<Series> = store
                .history()
                .into_iter()
                .filter(|s| !store.hides_series(crate::store::Area::History, s))
                .filter(|s| {
                    self.category
                        .is_none_or(|o| crate::store::in_category(&s.categories, o))
                })
                .take(CONTINUE_READING_SIZE)
                .cloned()
                .map(|mut s| {
                    s.chapters = Arc::new(s.visible());
                    s.hidden_scanlators.clear();
                    s.scanlators_chosen = true;
                    s
                })
                .collect();
            if self.updates_page {
                let mut updates: Vec<(usize, usize, i64)> =
                    self.series
                        .iter()
                        .enumerate()
                        .flat_map(|(si, s)| {
                            s.chapters.iter().take(UPDATES).enumerate().filter_map(
                                move |(ci, c)| {
                                    Some((si, ci, c["dateUpload"].as_i64().filter(|d| *d > 0)?))
                                },
                            )
                        })
                        .collect();
                updates.sort_by_key(|u| -u.2);
                let updates: Vec<(usize, usize, i64)> = updates.into_iter().take(UPDATES).collect();
                self.updates = updates.iter().map(|&(s, c, _)| (s, c)).collect();
                self.fresh_total = self
                    .updates
                    .iter()
                    .filter(|(si, ci)| {
                        !self.series[*si].read_flags(&self.series[*si].chapters)[*ci]
                    })
                    .count();
                // UTC days. Switch to local time if sources start giving hours.
                let mut drops: Vec<Drop> = vec![];
                for (si, ci, at) in updates {
                    let day = crate::manga::ymd(at);
                    match drops.iter_mut().find(|d| d.day == day && d.series == si) {
                        Some(d) => d.chapters.push(ci),
                        None => drops.push(Drop {
                            at,
                            day,
                            series: si,
                            chapters: vec![ci],
                        }),
                    }
                }
                // Chapter lists run newest first, so this puts each day's newest chapter on top.
                drops.iter_mut().for_each(|d| d.chapters.sort());
                self.drops = drops;
            } else {
                self.updates.clear();
                self.drops.clear();
                self.drop_rows.clear();
                self.fresh_total = 0;
            }
            // Something read from Browse without saving still belongs on the shelf.
            self.shelf = reading
                .into_iter()
                .map(|r| {
                    match self
                        .series
                        .iter()
                        .position(|x| x.source == r.source && x.url() == r.url())
                    {
                        Some(i) => i,
                        None => {
                            self.series.push(r);
                            self.series.len() - 1
                        }
                    }
                })
                .collect();

            self.built_data = Some(data_key);
            self.built_view = None;
        }
        let (sort, asc, seed, filters, group, hide_komga) = {
            let p = self.store.read(cx).prefs();
            let (sort, asc) = effective_sort(p, self.category);
            (
                sort,
                asc,
                p.library_random_seed,
                p.library_filters,
                p.library_group,
                p.hide_komga_source_name,
            )
        };
        let query = self.search.read(cx).text.trim().to_string();
        let view_key = (
            self.category,
            sort,
            asc,
            seed,
            filters,
            group,
            query.clone(),
            hide_komga,
        );
        if self.built_view.as_ref() != Some(&view_key) {
            self.move_menu = None;
            let tab_name = |tab_id: i64| -> String {
                if tab_id == crate::store::ALL_CATEGORY {
                    "All".to_string()
                } else if tab_id == crate::store::DEFAULT_CATEGORY {
                    "Default".to_string()
                } else {
                    self.shelves
                        .iter()
                        .find(|c| c.order == tab_id)
                        .map(|c| c.name.to_string())
                        .unwrap_or_default()
                }
            };
            let labels: Vec<String> = self.tab_order.iter().copied().map(tab_name).collect();
            let active_tab = self.category.unwrap_or(crate::store::ALL_CATEGORY);
            let at = self
                .tab_order
                .iter()
                .position(|&t| t == active_tab)
                .unwrap_or(0);
            self.dial_labels = Some((labels, at));
            let prefs = self.store.read(cx).prefs();
            let mut shown: Vec<usize> = (0..self.library_len)
                .filter(|&i| {
                    self.category
                        .is_none_or(|o| crate::store::in_category(&self.series[i].categories, o))
                })
                .filter(|&i| self.matches_filters(i, prefs, &query))
                .collect();
            match sort {
                LibrarySort::LastRead => {
                    // The store's order is most-recent-first; ascending reverses it.
                    if asc {
                        shown.reverse();
                    }
                }
                LibrarySort::LatestChapter => {
                    // Series from sources that give no dates go last in both directions.
                    let latest: Vec<i64> = self
                        .series
                        .iter()
                        .map(|s| {
                            s.chapters
                                .iter()
                                .filter_map(|c| c["dateUpload"].as_i64())
                                .max()
                                .unwrap_or(0)
                        })
                        .collect();
                    shown.sort_by(|&a, &b| compare_latest_chapter(latest[a], latest[b], asc));
                }
                LibrarySort::MostNew => {
                    shown.sort_by_key(|&i| self.stats[i].unread);
                    if !asc {
                        shown.reverse();
                    }
                }
                LibrarySort::UnreadChapters => {
                    shown.sort_by(|&a, &b| {
                        compare_unread_chapters(
                            self.stats[a].unread_chapters,
                            self.stats[b].unread_chapters,
                            asc,
                        )
                    });
                }
                LibrarySort::Title => {
                    shown.sort_by_cached_key(|&i| self.series[i].title().to_lowercase());
                    if !asc {
                        shown.reverse();
                    }
                }
                LibrarySort::TotalChapters => {
                    shown.sort_by_key(|&i| self.series[i].chapters.len());
                    if !asc {
                        shown.reverse();
                    }
                }
                LibrarySort::LastUpdate => {
                    shown
                        .sort_by_key(|&i| self.series[i].manga["lastUpdate"].as_i64().unwrap_or(0));
                    if !asc {
                        shown.reverse();
                    }
                }
                LibrarySort::DateAdded => {
                    shown.sort_by_key(|&i| self.series[i].added_at);
                    if !asc {
                        shown.reverse();
                    }
                }
                LibrarySort::TrackerScore => {
                    shown.sort_by(|&a, &b| {
                        self.series[a]
                            .tracker_score()
                            .total_cmp(&self.series[b].tracker_score())
                    });
                    if !asc {
                        shown.reverse();
                    }
                }
                LibrarySort::Random => {
                    shown.sort_by_key(|&i| random_key(seed, i));
                }
            }
            self.shown = shown;
            self.selected = match &kept_selected {
                Some(kept) => remap_selected_series(&self.series, &self.shown, kept),
                None => BTreeSet::new(),
            };
            self.grouping = group != LibraryGroup::Default;
            self.groups = if self.grouping {
                self.group_series(group, hide_komga)
            } else {
                Vec::new()
            };
            self.built_view = Some(view_key);
        }

        let mut items = vec![Item::Heading];
        if self.updates_page {
            items.push(Item::UpdatesControls);
            self.drop_rows.clear();
            let visible_drops = self.visible_drop_indices();
            if visible_drops.is_empty() {
                items.push(Item::NoMatch);
            }
            let avail = self.width / crate::zoom() - 2. * crate::page_pad();
            let cols = ((avail + 12.) / 472.).floor().max(1.) as usize;
            self.drop_w = (avail - 12. * (cols - 1) as f32) / cols as f32;
            let mut start = 0;
            while start < visible_drops.len() {
                let first = visible_drops[start];
                let day = &self.drops[first].day;
                let end = start
                    + visible_drops[start..]
                        .iter()
                        .take_while(|&&i| &self.drops[i].day == day)
                        .count();
                items.push(Item::Day(first));
                let mut row = start;
                while row < end {
                    let row_end = (row + cols).min(end);
                    let row_idx = self.drop_rows.len();
                    self.drop_rows.push(visible_drops[row..row_end].to_vec());
                    items.push(Item::Drops(row_idx));
                    row = row_end;
                }
                start = end;
            }
        } else {
            let show_continue = !self.store.read(cx).prefs().hide_continue_reading;
            let shape = (show_continue && !self.shelf.is_empty(), undo_count > 0);
            if self.shelf_shape != shape {
                self.shelf_shape = shape;
                self.list.remeasure();
            }
            if shape.0 || shape.1 {
                items.push(Item::Shelf);
            }
            if self.library_len == 0 {
                items.push(Item::Empty);
            } else {
                if !self.store.read(cx).prefs().category_dial {
                    items.push(Item::Tabs);
                }
                items.push(Item::Controls);
                if self.shown.is_empty() {
                    items.push(Item::NoMatch);
                } else if self.grouping {
                    for (g, group) in self.groups.iter().enumerate() {
                        if group.items.is_empty() {
                            continue;
                        }
                        items.push(Item::Group(g));
                        if as_list {
                            items.extend(group.items.iter().copied().map(Item::Line));
                        } else {
                            items.extend(
                                (0..group.items.len().div_ceil(self.cols))
                                    .map(|row| Item::GroupRow(g, row)),
                            );
                        }
                    }
                } else if as_list {
                    items.extend((0..self.shown.len()).map(Item::Line));
                } else {
                    items.extend((0..self.shown.len().div_ceil(self.cols)).map(Item::Row));
                }
                if self.selecting {
                    items.push(Item::Foot);
                }
            }
        }
        let est_row_h = estimated_row_height(self.updates_page, mode, self.card_w);
        let keep = items
            .iter()
            .position(|i| matches!(i, Item::Controls | Item::UpdatesControls))
            .map_or(0, |c| c + 1);
        let width_changed = was_width != width && was_width > 0.;
        let old = self.list.item_count();
        if page_changed {
            self.page_seen = self.updates_page;
            self.relayout = false;
            self.kept = keep;
            self.list.reset_with_uniform_height(items.len(), est_row_h);
        } else if self.relayout || items.len() != old || width_changed {
            self.relayout = false;
            let top = self.list.logical_scroll_top();
            let preserve_pos = keep == self.kept && keep <= old && !items.is_empty();
            self.kept = keep;
            self.list.reset_with_uniform_height(items.len(), est_row_h);
            if preserve_pos {
                let mut item_ix = top.item_ix;
                if width_changed
                    && !self.updates_page
                    && !as_list
                    && !self.grouping
                    && item_ix > keep
                {
                    item_ix = keep + (item_ix - keep) * was_cols / self.cols;
                }
                let clamped_ix = item_ix.min(items.len() - 1);
                let offset = if clamped_ix == top.item_ix {
                    top.offset_in_item
                } else {
                    px(0.)
                };
                self.list.scroll_to(gpui::ListOffset {
                    item_ix: clamped_ix,
                    offset_in_item: offset,
                });
            }
        }
        self.items = items;
        let controls_ix = self.items.iter().position(|i| matches!(i, Item::Controls));
        let sticky = !self.updates_page
            && controls_ix.is_some_and(|ix| is_controls_sticky(self.list.logical_scroll_top(), ix));
        if !sticky
            && let Some(ix) = controls_ix
            && let Some(b) = self.list.bounds_for_item(ix)
            && b.size.height > px(0.)
        {
            self.controls_h = b.size.height;
        }
        self.controls_sticky = sticky;

        BAR.store(
            if self.selecting && !self.updates_page {
                62
            } else {
                0
            },
            std::sync::atomic::Ordering::Relaxed,
        );
        let dialog = self.cat_edit.as_ref().map(|edit| {
            let adding = edit.order.is_none();
            div()
                .id("cat-edit-scrim")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .bg(crate::with_alpha(crate::theme().background, 0x88))
                .flex()
                .items_center()
                .justify_center()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.cat_edit = None;
                    cx.notify();
                }))
                .child(
                    div()
                        .id("cat-edit-card")
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .w(u(340.))
                        .max_w(relative(0.9))
                        .rounded(u(16.))
                        .bg(rgb(crate::theme().surface_container_high))
                        .border_1()
                        .border_color(rgb(crate::theme().outline))
                        .p(u(18.))
                        .flex()
                        .flex_col()
                        .gap(u(14.))
                        .child(
                            div()
                                .text_size(u(16.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(crate::theme().on_surface))
                                .child(if adding {
                                    "New category"
                                } else {
                                    "Rename category"
                                }),
                        )
                        .child(edit.input.clone())
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap(u(8.))
                                .child(pill("cat-cancel", "Cancel", false).on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.cat_edit = None;
                                        cx.notify();
                                    },
                                )))
                                .child(pill("cat-save", "Save", true).on_click(
                                    cx.listener(|this, _, _, cx| this.save_cat_edit(cx)),
                                )),
                        ),
                )
                .into_any_element()
        });
        let sticky_bar = self.controls_sticky.then(|| {
            div()
                .id("lib-sticky-controls")
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .child(self.toolbar_row(true, cx))
        });
        let jump_top = show_jump_to_top(self.list.logical_scroll_top()).then(|| {
            div()
                .id("lib-scroll-top")
                .occlude()
                .absolute()
                .bottom(u(24.))
                .right(u(28.))
                .size(u(44.))
                .rounded_full()
                .bg(rgb(crate::theme().surface_container_high))
                .border_1()
                .border_color(rgb(crate::theme().outline))
                .shadow_lg()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|s| {
                    s.bg(rgb(crate::theme().surface_container_highest))
                        .border_color(rgb(crate::theme().primary))
                })
                .tooltip(|_, cx| cx.new(|_| crate::Tip("Back to top".into())).into())
                .child(
                    gpui::svg()
                        .path("icons/arrow-up.svg")
                        .size(u(20.))
                        .text_color(rgb(crate::theme().on_surface)),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.list.scroll_to(gpui::ListOffset {
                        item_ix: 0,
                        offset_in_item: px(0.),
                    });
                    this.controls_sticky = false;
                    cx.notify();
                }))
        });
        let this = cx.entity();
        div()
            .size_full()
            .relative()
            .pb(u(24.))
            .child(
                list(self.list.clone(), move |ix, _window, cx| {
                    this.update(cx, |this, cx| this.item(ix, cx))
                })
                .size_full(),
            )
            .child(crate::scrollbar::vertical(
                "lib-sb",
                crate::scrollbar::ScrollTarget::List(self.list.clone()),
                if self.controls_sticky {
                    self.controls_h
                } else {
                    px(0.)
                },
            ))
            .children(sticky_bar)
            .children(jump_top)
            .children(dialog)
    }
}

fn is_controls_sticky(top: gpui::ListOffset, controls_ix: usize) -> bool {
    top.item_ix > controls_ix || (top.item_ix == controls_ix && top.offset_in_item > px(0.))
}

fn show_jump_to_top(top: gpui::ListOffset) -> bool {
    top.item_ix >= 2 || (top.item_ix == 1 && top.offset_in_item > px(80.))
}

fn estimated_row_height(updates_page: bool, mode: LibraryDisplayMode, card_w: f32) -> Pixels {
    if updates_page {
        u(116.)
    } else {
        match mode {
            LibraryDisplayMode::List => u(73.),
            LibraryDisplayMode::ComfortableGrid => u(card_w * CARD_H / CARD_W + 64.),
            LibraryDisplayMode::CompactGrid | LibraryDisplayMode::CoverOnlyGrid => {
                u(card_w * CARD_H / CARD_W + 24.)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn day_labels_name_the_weekday() {
        assert_eq!(super::day_label(0), "THU 1 JAN");
        assert_eq!(super::day_label(1_704_067_200_000), "MON 1 JAN"); // 2024-01-01
        assert_eq!(super::day_label(1_731_715_200_000), "SAT 16 NOV"); // 2024-11-16
    }

    #[test]
    fn random_sort_is_deterministic_and_changes_with_seed() {
        // The same seed and index always hash to the same key.
        assert_eq!(super::random_key(7, 3), super::random_key(7, 3));
        // A different seed reorders the indexes, while the same seed repeats.
        let a: Vec<u64> = (0..32).map(|i| super::random_key(1, i)).collect();
        let b: Vec<u64> = (0..32).map(|i| super::random_key(2, i)).collect();
        assert_ne!(a, b);
        assert_eq!(
            (0..32)
                .map(|i| super::random_key(1, i))
                .collect::<Vec<u64>>(),
            a
        );
    }

    #[test]
    fn effective_sort_falls_back_and_uses_category_sorts() {
        use crate::store::{DEFAULT_CATEGORY, LibrarySort, Prefs};
        let mut p = Prefs::default();
        p.library_sort = LibrarySort::Title;
        p.library_sort_asc = false;
        p.category_sorts
            .insert(2, (LibrarySort::LatestChapter, true));
        p.category_sorts
            .insert(DEFAULT_CATEGORY, (LibrarySort::DateAdded, true));

        // Categorized display off uses the global sort even with a category chosen.
        assert_eq!(
            super::effective_sort(&p, Some(2)),
            (LibrarySort::Title, false)
        );
        assert_eq!(
            super::effective_sort(&p, Some(DEFAULT_CATEGORY)),
            (LibrarySort::Title, false)
        );

        // On, a category (including Default) with its own sort wins over All (`None`).
        p.categorized_display = true;
        assert_eq!(
            super::effective_sort(&p, Some(2)),
            (LibrarySort::LatestChapter, true)
        );
        assert_eq!(
            super::effective_sort(&p, Some(DEFAULT_CATEGORY)),
            (LibrarySort::DateAdded, true)
        );

        // A category without an entry, or no category, falls back to the global sort.
        assert_eq!(
            super::effective_sort(&p, Some(3)),
            (LibrarySort::Title, false)
        );
        assert_eq!(super::effective_sort(&p, None), (LibrarySort::Title, false));
    }

    #[test]
    fn status_labels_map_manga_status_numbers() {
        assert_eq!(super::status_label(0), "Unknown");
        assert_eq!(super::status_label(1), "Ongoing");
        assert_eq!(super::status_label(2), "Completed");
        assert_eq!(super::status_label(3), "Licensed");
        assert_eq!(super::status_label(4), "Publishing finished");
        assert_eq!(super::status_label(5), "Cancelled");
        assert_eq!(super::status_label(6), "On hiatus");
        assert_eq!(super::status_label(99), "Unknown");
    }

    #[test]
    fn status_groups_follow_animetail_order() {
        let order = super::status_order;
        assert!(order(1) < order(3)); // Ongoing before Licensed
        assert!(order(3) < order(5)); // Licensed before Cancelled
        assert!(order(5) < order(6)); // Cancelled before On hiatus
        assert!(order(6) < order(4)); // On hiatus before Publishing finished
        assert!(order(4) < order(2)); // Publishing finished before Completed
        assert!(order(2) < order(0)); // Completed before Unknown
    }

    #[test]
    fn tracker_statuses_are_mapped_per_service() {
        // MyAnimeList: 1 reading, 2 completed, 4 dropped, 7 re-reading.
        assert_eq!(super::track_status(1, 1), Some((0, "Reading")));
        assert_eq!(super::track_status(1, 7), Some((1, "Repeating")));
        assert_eq!(super::track_status(1, 2), Some((4, "Completed")));
        assert_eq!(super::track_status(1, 4), Some((5, "Dropped")));
        assert_eq!(super::track_status(1, 99), None);
        // MangaUpdates counts from zero: 0 is Reading, 3 is Dropped.
        assert_eq!(super::track_status(7, 0), Some((0, "Reading")));
        assert_eq!(super::track_status(7, 3), Some((5, "Dropped")));
        // AniList uses 5 for Plan to read, not 6.
        assert_eq!(super::track_status(2, 5), Some((2, "Plan to read")));
        // An unknown tracker maps to nothing.
        assert_eq!(super::track_status(999, 1), None);
    }

    #[test]
    fn group_modes_serialize_to_snake_case() {
        let round = |g: super::LibraryGroup| {
            let s = serde_json::to_string(&g).unwrap();
            serde_json::from_str::<super::LibraryGroup>(&s).unwrap()
        };
        assert_eq!(
            round(super::LibraryGroup::Default),
            super::LibraryGroup::Default
        );
        assert_eq!(
            round(super::LibraryGroup::TrackStatus),
            super::LibraryGroup::TrackStatus
        );
        assert_eq!(
            serde_json::to_string(&super::LibraryGroup::TrackStatus).unwrap(),
            r#""track_status""#
        );
    }

    #[test]
    fn selection_survives_library_rebuilds_by_series_key() {
        use std::collections::{BTreeSet, HashSet};

        let s1 = crate::store::Series::new(
            "src".into(),
            "Src".into(),
            serde_json::json!({ "url": "/a", "title": "A" }),
        );
        let s2 = crate::store::Series::new(
            "src".into(),
            "Src".into(),
            serde_json::json!({ "url": "/b", "title": "B" }),
        );
        let s3 = crate::store::Series::new(
            "src".into(),
            "Src".into(),
            serde_json::json!({ "url": "/c", "title": "C" }),
        );
        let rebuilt = vec![s3, s2, s1];
        let kept = HashSet::from([
            ("src".to_string(), "/a".to_string()),
            ("src".to_string(), "/c".to_string()),
        ]);

        // Reordered rebuild preserves both if both are in shown, or drops whichever is filtered out.
        assert_eq!(
            super::remap_selected_series(&rebuilt, &[0, 1, 2], &kept),
            BTreeSet::from([0usize, 2usize])
        );
        assert_eq!(
            super::remap_selected_series(&rebuilt, &[1, 2], &kept),
            BTreeSet::from([2usize])
        );
    }

    #[test]
    fn smart_update_rules_respect_categories_completed_unread_and_unstarted() {
        use std::sync::Arc;
        let mut s = crate::store::Series::new(
            "src".into(),
            "Src".into(),
            serde_json::json!({ "url": "/a", "title": "A", "status": 1 }),
        );
        s.categories = vec![2];
        s.chapters = Arc::new(vec![
            serde_json::json!({ "url": "/c2", "name": "Ch 2" }),
            serde_json::json!({ "url": "/c1", "name": "Ch 1" }),
        ]);

        // Category include/exclude checks (including Default for uncategorized series).
        assert!(!super::should_update_series(
            &s,
            &[1],
            &[],
            false,
            false,
            false
        ));
        assert!(!super::should_update_series(
            &s,
            &[],
            &[2],
            false,
            false,
            false
        ));
        assert!(super::should_update_series(
            &s,
            &[2],
            &[1],
            false,
            false,
            false
        ));
        let mut uncat = crate::store::Series::new(
            "src".into(),
            "Src".into(),
            serde_json::json!({ "url": "/u", "title": "U", "status": 1 }),
        );
        uncat.categories = vec![];
        assert!(super::should_update_series(
            &uncat,
            &[crate::store::DEFAULT_CATEGORY],
            &[],
            false,
            false,
            false
        ));
        assert!(!super::should_update_series(
            &uncat,
            &[],
            &[crate::store::DEFAULT_CATEGORY],
            false,
            false,
            false
        ));
        assert!(!super::should_update_series(
            &uncat,
            &[0],
            &[],
            false,
            false,
            false
        ));

        // Unstarted series (no progress and no read chapters): skipped when skip_unstarted or skip_unread is set.
        assert!(!super::should_update_series(
            &s,
            &[],
            &[],
            false,
            true,
            false
        ));
        assert!(!super::should_update_series(
            &s,
            &[],
            &[],
            true,
            false,
            false
        ));

        // Started and caught up (all read): allowed under skip_unread & skip_unstarted.
        s.mark(&["/c1".into(), "/c2".into()], true);
        assert!(super::should_update_series(&s, &[], &[], true, true, false));

        // Completed series (status 2): skipped when skip_completed is set.
        s.manga["status"] = serde_json::json!(2);
        assert!(!super::should_update_series(&s, &[], &[], true, true, true));

        // Empty chapters list: allowed unless category/completed blocks it.
        s.manga["status"] = serde_json::json!(1);
        s.chapters = Arc::new(vec![]);
        assert!(super::should_update_series(&s, &[], &[], true, true, true));
    }

    #[test]
    fn library_search_matches_title_author_genre_and_source() {
        let s = crate::store::Series::new(
            "src".into(),
            "MangaDex".into(),
            serde_json::json!({
                "url": "/m",
                "title": "Dungeon Meshi",
                "author": "Ryoko Kui",
                "artist": "Ryoko Kui",
                "genre": "Comedy, Fantasy"
            }),
        );
        assert!(super::matches_library_query(&s, ""));
        assert!(super::matches_library_query(&s, "   "));
        assert!(super::matches_library_query(&s, "meshi"));
        assert!(super::matches_library_query(&s, "kui fantasy"));
        assert!(super::matches_library_query(&s, "mangadex dungeon"));
        assert!(!super::matches_library_query(&s, "dungeon horror"));
    }

    #[test]
    fn count_new_unread_chapters_skips_initial_known_read_and_hidden() {
        use std::sync::Arc;
        let ch = |url: &str, group: &str| serde_json::json!({ "url": url, "scanlator": group });
        let mut s = crate::store::Series::new(
            "src".into(),
            "Src".into(),
            serde_json::json!({ "url": "/s" }),
        );
        // Initial fetch does not count as new drops.
        assert_eq!(super::count_new_unread_chapters(&s, &[ch("/c1", "A")]), 0);

        s.chapters = Arc::new(vec![ch("/c1", "A")]);
        s.scanlators_chosen = true;
        s.hidden_scanlators = vec!["Hidden".into()];
        s.mark(&["/c2".into()], true);

        let incoming = vec![
            ch("/c1", "A"),      // already known
            ch("/c2", "A"),      // already marked read
            ch("/c3", "Hidden"), // hidden scanlator
            ch("/c4", "A"),      // new unread
            ch("/c5", "B"),      // new unread
            ch("", "A"),         // empty url ignored
        ];
        assert_eq!(super::count_new_unread_chapters(&s, &incoming), 2);
    }

    #[test]
    fn unread_updates_counts_only_unread_dated_chapters_up_to_cap() {
        use std::sync::Arc;
        let mut s1 = crate::store::Series::new(
            "src".into(),
            "Src".into(),
            serde_json::json!({ "url": "/a" }),
        );
        s1.chapters = Arc::new(vec![
            serde_json::json!({ "url": "/a1", "dateUpload": 1000 }),
            serde_json::json!({ "url": "/a2", "dateUpload": 2000 }),
            serde_json::json!({ "url": "/a0", "dateUpload": 0 }), // undated ignored
        ]);
        s1.mark(&["/a1".into()], true);

        let mut s2 = crate::store::Series::new(
            "src".into(),
            "Src".into(),
            serde_json::json!({ "url": "/b" }),
        );
        s2.chapters = Arc::new(
            (1..=110)
                .map(|i| serde_json::json!({ "url": format!("/b{i}"), "dateUpload": 10_000 + i }))
                .collect(),
        );
        // Capped at super::UPDATES (100) total dated updates across the library.
        assert_eq!(super::unread_updates_in([&s1].into_iter()), 1);
        assert_eq!(
            super::unread_updates_in([&s1, &s2].into_iter()),
            super::UPDATES
        );
    }

    #[test]
    fn toggle_group_members_selects_deselects_and_preserves_other_groups() {
        use std::collections::BTreeSet;
        let mut selected = BTreeSet::new();
        assert!(!super::toggle_group_members(&mut selected, &[]));
        assert!(selected.is_empty());

        // Select an entire unselected group.
        assert!(super::toggle_group_members(&mut selected, &[1, 3, 5]));
        assert_eq!(selected, BTreeSet::from([1, 3, 5]));

        // Selecting a partially selected group adds remaining members without disturbing other groups.
        assert!(super::toggle_group_members(&mut selected, &[3, 7, 9]));
        assert_eq!(selected, BTreeSet::from([1, 3, 5, 7, 9]));

        // Toggling a fully selected group deselects only its members.
        assert!(!super::toggle_group_members(&mut selected, &[1, 3, 5]));
        assert_eq!(selected, BTreeSet::from([7, 9]));
    }

    #[test]
    fn unread_chapters_sort_puts_zero_last_in_both_directions() {
        let mut desc = vec![0usize, 12, 3, 0, 50, 1];
        desc.sort_by(|&a, &b| super::compare_unread_chapters(a, b, false));
        assert_eq!(desc, vec![50, 12, 3, 1, 0, 0]);

        let mut asc = vec![0usize, 12, 3, 0, 50, 1];
        asc.sort_by(|&a, &b| super::compare_unread_chapters(a, b, true));
        assert_eq!(asc, vec![1, 3, 12, 50, 0, 0]);

        assert_eq!(
            super::sort_label(crate::store::LibrarySort::UnreadChapters),
            "Unread chapters"
        );
        let serialized = serde_json::to_string(&crate::store::LibrarySort::UnreadChapters).unwrap();
        assert_eq!(serialized, r#""unread_chapters""#);
        let parsed: crate::store::LibrarySort = serde_json::from_str(&serialized).unwrap();
        assert_eq!(parsed, crate::store::LibrarySort::UnreadChapters);
    }

    #[test]
    fn sticky_controls_activates_once_scrolled_past_controls_item() {
        use gpui::{ListOffset, px};
        let controls_ix = 3;
        assert!(!super::is_controls_sticky(
            ListOffset {
                item_ix: 2,
                offset_in_item: px(12.)
            },
            controls_ix
        ));
        assert!(!super::is_controls_sticky(
            ListOffset {
                item_ix: 3,
                offset_in_item: px(0.)
            },
            controls_ix
        ));
        assert!(super::is_controls_sticky(
            ListOffset {
                item_ix: 3,
                offset_in_item: px(1.)
            },
            controls_ix
        ));
        assert!(super::is_controls_sticky(
            ListOffset {
                item_ix: 4,
                offset_in_item: px(0.)
            },
            controls_ix
        ));
    }

    #[test]
    fn jump_to_top_appears_after_scrolling_down() {
        use gpui::{ListOffset, px};
        assert!(!super::show_jump_to_top(ListOffset {
            item_ix: 0,
            offset_in_item: px(0.)
        }));
        assert!(!super::show_jump_to_top(ListOffset {
            item_ix: 1,
            offset_in_item: px(40.)
        }));
        assert!(super::show_jump_to_top(ListOffset {
            item_ix: 1,
            offset_in_item: px(81.)
        }));
        assert!(super::show_jump_to_top(ListOffset {
            item_ix: 2,
            offset_in_item: px(0.)
        }));
    }

    #[test]
    fn estimated_row_height_covers_updates_and_all_display_modes() {
        use crate::store::LibraryDisplayMode;
        let card_w = 168.;
        let updates = f32::from(super::estimated_row_height(
            true,
            LibraryDisplayMode::ComfortableGrid,
            card_w,
        ));
        let list = f32::from(super::estimated_row_height(
            false,
            LibraryDisplayMode::List,
            card_w,
        ));
        let comf = f32::from(super::estimated_row_height(
            false,
            LibraryDisplayMode::ComfortableGrid,
            card_w,
        ));
        let compact = f32::from(super::estimated_row_height(
            false,
            LibraryDisplayMode::CompactGrid,
            card_w,
        ));
        let cover_only = f32::from(super::estimated_row_height(
            false,
            LibraryDisplayMode::CoverOnlyGrid,
            card_w,
        ));
        assert!(updates > 0.);
        assert!(list > 0.);
        assert!(comf > compact);
        assert_eq!(compact, cover_only);
    }

    #[test]
    fn suggestive_ecchi_filter_matches_expected_tags() {
        use crate::store::{Prefs, Series, SourceRating, TriState};
        use serde_json::Value;
        let prefs = Prefs::default();
        let with_genre = |genre: Value| {
            Series::new(
                "1".into(),
                "S".into(),
                serde_json::json!({ "url": "/a", "title": "A", "genre": genre }),
            )
        };

        for tag in [
            Value::String("Action, Ecchi".into()),
            Value::String("Content Rating: Suggestive, Romance".into()),
            Value::String("Suggestive".into()),
            Value::String("Erotica, Drama".into()),
            Value::String("Smut".into()),
            Value::String("Fan Service".into()),
            Value::String("NSFW".into()),
            Value::String("Hentai".into()),
            Value::String("Content Rating: Pornographic".into()),
            Value::String("Adult".into()),
            Value::String("18+".into()),
            Value::String("R-18".into()),
            serde_json::json!(["Comedy", "Ecchi"]),
            serde_json::json!(["Romance", "NSFW"]),
        ] {
            let s = with_genre(tag);
            assert!(super::is_suggestive_or_nsfw(&s, &prefs));
            assert!(TriState::Ignore.allows(super::is_suggestive_or_nsfw(&s, &prefs)));
            assert!(TriState::Include.allows(super::is_suggestive_or_nsfw(&s, &prefs)));
            assert!(!TriState::Exclude.allows(super::is_suggestive_or_nsfw(&s, &prefs)));
        }

        for safe in [
            Value::String("Seinen, Mature, Action".into()),
            Value::String("Comedy, Fantasy".into()),
            Value::String("".into()),
            Value::Null,
        ] {
            let s = with_genre(safe);
            assert!(!super::is_suggestive_or_nsfw(&s, &prefs));
            assert!(TriState::Ignore.allows(super::is_suggestive_or_nsfw(&s, &prefs)));
            assert!(!TriState::Include.allows(super::is_suggestive_or_nsfw(&s, &prefs)));
            assert!(TriState::Exclude.allows(super::is_suggestive_or_nsfw(&s, &prefs)));
        }

        let mut rated_prefs = Prefs::default();
        rated_prefs.set_source_rating("nsfw-src", SourceRating::Nsfw);
        rated_prefs.set_source_rating("mixed-src", SourceRating::Mixed);
        rated_prefs.nsfw_categories.push(2);

        let nsfw_source_series = Series::new(
            "nsfw-src".into(),
            "N".into(),
            serde_json::json!({ "url": "/n", "title": "N" }),
        );
        assert!(super::is_suggestive_or_nsfw(
            &nsfw_source_series,
            &rated_prefs
        ));

        let mixed_source_series = Series::new(
            "mixed-src".into(),
            "M".into(),
            serde_json::json!({ "url": "/m", "title": "M", "genre": "Comedy" }),
        );
        assert!(!super::is_suggestive_or_nsfw(
            &mixed_source_series,
            &rated_prefs
        ));

        let mut nsfw_cat_series = Series::new(
            "safe-src".into(),
            "C".into(),
            serde_json::json!({ "url": "/c", "title": "C" }),
        );
        nsfw_cat_series.categories = vec![2];
        assert!(super::is_suggestive_or_nsfw(&nsfw_cat_series, &rated_prefs));
    }

    #[test]
    fn count_tab_entries_reflects_active_filters() {
        use crate::store::{Category, Series};
        let make = |url: &str, cats: Vec<i64>| {
            let mut s = Series::new(
                "1".into(),
                "S".into(),
                serde_json::json!({ "url": url, "title": url }),
            );
            s.categories = cats;
            s
        };
        let cat = |order: i64, name: &str| Category {
            name: name.into(),
            order,
            flags: 0,
            uid: 0,
            version: 0,
            modified: 0,
        };
        let series = vec![
            make("/def", vec![]),
            make("/a", vec![0]),
            make("/ab", vec![0, 1]),
            make("/b", vec![1]),
        ];
        let shelves = vec![cat(0, "Action"), cat(1, "Drama")];

        // Unfiltered counts
        assert_eq!(
            super::count_tab_entries(&series, &[true, true, true, true], &shelves),
            (4, 1, vec![2, 2])
        );
        // Filtered counts: Drama drops to 0 when only /def and /a match
        assert_eq!(
            super::count_tab_entries(&series, &[true, true, false, false], &shelves),
            (2, 1, vec![1, 0])
        );
        // Multi-category series /ab increments both shelves
        assert_eq!(
            super::count_tab_entries(&series, &[false, false, true, false], &shelves),
            (1, 0, vec![1, 1])
        );
    }

    #[test]
    fn touch7_toolbar_fits_single_line_at_1280px() {
        let m = super::toolbar_metrics(crate::store::Density::Touch7);
        // 1280px / 1.2 density scale - 204 expanded sidebar - 2*12 page pad = ~838.6 design px.
        let est_w = m.estimated_single_line_width(12.);
        assert!(
            est_w <= 838.,
            "Touch7 library toolbar should fit in one line with expanded sidebar: {est_w}px"
        );
    }

    #[test]
    fn latest_chapter_sort_keeps_undated_last_in_both_directions() {
        let mut desc = vec![0i64, 100, 300, -1, 200];
        desc.sort_by(|&a, &b| super::compare_latest_chapter(a, b, false));
        assert_eq!(desc, vec![300, 200, 100, 0, -1]);

        let mut asc = vec![0i64, 100, 300, -1, 200];
        asc.sort_by(|&a, &b| super::compare_latest_chapter(a, b, true));
        assert_eq!(asc, vec![100, 200, 300, 0, -1]);
    }

    #[test]
    fn category_header_counts_scope_to_active_category() {
        use crate::store::{DEFAULT_CATEGORY, Series, Stats};
        let make = |url: &str, cats: Vec<i64>| {
            let mut s = Series::new("1".into(), "S".into(), serde_json::json!({ "url": url }));
            s.categories = cats;
            s
        };
        let series = vec![
            make("/def", vec![]),
            make("/a", vec![0]),
            make("/ab", vec![0, 1]),
        ];
        let stats = vec![
            Stats {
                unread: 2,
                unread_chapters: 2,
                caught_up: false,
                read_fraction: None,
            },
            Stats {
                unread: 5,
                unread_chapters: 5,
                caught_up: false,
                read_fraction: None,
            },
            Stats {
                unread: 3,
                unread_chapters: 3,
                caught_up: false,
                read_fraction: None,
            },
        ];
        assert_eq!(
            super::category_header_counts(&series, &stats, None),
            (3, 10)
        );
        assert_eq!(
            super::category_header_counts(&series, &stats, Some(DEFAULT_CATEGORY)),
            (1, 2)
        );
        assert_eq!(
            super::category_header_counts(&series, &stats, Some(0)),
            (2, 8)
        );
        assert_eq!(
            super::category_header_counts(&series, &stats, Some(1)),
            (1, 3)
        );
    }

    #[test]
    fn filter_library_source_buttons_respects_pinned_only_and_excludes_local() {
        let mk = |id: &str, pkg: &str| crate::registry::SourceInfo {
            id: id.into(),
            name: id.into(),
            lang: "en".into(),
            pkg: pkg.into(),
            supports_latest: false,
            base_url: String::new(),
        };
        let list = || {
            vec![
                mk(crate::local::ID, ""),
                mk("s1", "pkg.one"),
                mk("s2", "pkg.two"),
                mk("s3", "pkg.one"),
            ]
        };
        let ids =
            |v: Vec<crate::registry::SourceInfo>| v.into_iter().map(|s| s.id).collect::<Vec<_>>();

        assert_eq!(
            ids(super::filter_library_source_buttons(
                list(),
                &["pkg.one".into()],
                false
            )),
            vec![crate::local::ID, "s1", "s2", "s3"]
        );
        assert_eq!(
            ids(super::filter_library_source_buttons(
                list(),
                &["pkg.one".into()],
                true
            )),
            vec!["s1", "s3"]
        );
        assert!(super::filter_library_source_buttons(list(), &[], true).is_empty());
    }
}

/// Filters browsable sources for the Library header shortcut bar.
fn filter_library_source_buttons(
    sources: Vec<crate::registry::SourceInfo>,
    pinned_pkgs: &[String],
    pinned_only: bool,
) -> Vec<crate::registry::SourceInfo> {
    if !pinned_only {
        return sources;
    }
    sources
        .into_iter()
        .filter(|s| s.id != crate::local::ID && pinned_pkgs.contains(&s.pkg))
        .collect()
}

/// Maps a series selection across a `series`/`shown` rebuild by `(source, url)`, keeping only series still in `shown`.
fn remap_selected_series(
    series: &[Series],
    shown: &[usize],
    kept: &std::collections::HashSet<(String, String)>,
) -> BTreeSet<usize> {
    shown
        .iter()
        .copied()
        .filter(|&i| {
            series
                .get(i)
                .is_some_and(|s| kept.contains(&(s.source.clone(), s.url().to_string())))
        })
        .collect()
}
