//! Only pages near the reading position stay decoded, in both modes.
//! Pages come through the extension, so its own image handling (decryption, unscrambling) applies.

use crate::images::{self, ImageCache, Picture, picture_size};
use crate::page_cache;
use crate::store::{PageBookmark, Progress, Store, now_ms};
use crate::{Source, drop_images, pill};
use gpui::{
    Animation, AnimationExt, AnyElement, Bounds, ClickEvent, Context, DispatchPhase, Entity,
    EventEmitter, FocusHandle, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, LineCap,
    ListAlignment, ListOffset, ListState, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ObjectFit, ParentElement, PathBuilder, PathStyle, Pixels, Point, Render,
    ScrollEvent, ScrollSource, ScrollStrategy, SharedString, Size, StatefulInteractiveElement,
    StrokeOptions, Styled, StyledImage, TouchDragEvent, TouchPhase, UniformListScrollHandle,
    Window, canvas, div, img, list, point, prelude::FluentBuilder, px, relative, rgb, uniform_list,
};
use serde_json::{Value, json};
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

/// Webtoons read better as a column than stretched across a wide window.
const COLUMN_MAX: f32 = 900.;
const KEY_STEP: f32 = 120.;
/// Per line, and only Macs send one line a notch
const WHEEL_STEP: f32 = if cfg!(target_os = "macos") {
    80.
} else {
    100. / 3.
};
const WHEEL_ZOOM_STEP: f32 = 80.;
const ZOOM_MIN: f32 = 0.5;
const ZOOM_MAX: f32 = 3.;
const ZOOM_STEP: f32 = 0.25;
/// A page's height next to its width, until known
const PAGE_RATIO: f32 = 1.42;
/// The default zooms Settings offers, in percent
pub const ZOOMS: [u32; 6] = [50, 75, 100, 125, 150, 200];
pub const WHEEL_PERCENTS: [u32; 5] = [50, 100, 150, 200, 250];
/// How long one page may take before it's given up on.
const PAGE_TIMEOUT: Duration = Duration::from_secs(45);
/// How many pages download at once.
const PARALLEL: usize = 3;
const RETRY_AFTER: Duration = Duration::from_secs(3);
/// Held until the host reports progress.
const NO_PROGRESS: u8 = u8::MAX;
pub const PAGE_GAPS: [(u32, &str); 4] = [(0, "None"), (8, "Small"), (16, "Medium"), (24, "Large")];
/// How long a bookmark's jump may wait for the strip to measure.
const JUMP_FOR: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    Paged,
    Vertical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PageSlot {
    page: usize,
    split_second: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChapterTransitionEdge {
    Prev,
    Next,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PagedItem {
    PrevTransition,
    Page(PageSlot),
    NextTransition,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PagedStep {
    Stay,
    Item(PagedItem),
    OpenPrevChapter,
    OpenNextChapter,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SlideTransition {
    /// Companion item shown alongside the current item during `turn_slide`
    /// (outgoing item on a committed turn, or peeking neighbor on spring-back).
    companion: PagedItem,
    /// Which side of the current item the companion sits on: `1` = right, `-1` = left.
    side: i8,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    ReadingMode,
    Controls,
    Display,
    ColorFilter,
}

pub enum ReaderEvent {
    Close,
}

#[derive(Clone, Copy)]
struct Segment {
    chapter: usize,
    start: usize,
    len: usize,
}

/// How the vertical strip moves, in page widths
#[derive(Default)]
struct Track {
    top: usize,
    offset: f32,
    /// The page width in px, so resizing isn't a move
    col: f32,
    up: bool,
    /// How far it has gone against `up`
    back: f32,
    /// The top page was entered from its end
    from_below: bool,
    /// How far down the top page the slider landed, 0 to 1
    landed: Option<f32>,
    /// Reading up, with one page filling the screen
    above: bool,
    /// The ratio each page was last laid out with
    laid: HashMap<usize, f32>,
}

impl Track {
    /// Turns only after `slack`, so a nudge back is ignored
    fn follow(&mut self, top: usize, offset: f32, slack: f32) {
        let moved = match top.cmp(&self.top) {
            std::cmp::Ordering::Less => f32::NEG_INFINITY,
            std::cmp::Ordering::Equal => offset - self.offset,
            std::cmp::Ordering::Greater => f32::INFINITY,
        };
        if top != self.top {
            self.from_below = top < self.top;
            self.landed = None;
        } else if let (Some(part), Some(laid)) = (&mut self.landed, self.laid.get(&top)) {
            *part += moved / laid;
        }
        (self.top, self.offset) = (top, offset);
        if moved == 0. {
            return;
        }
        self.back = if (moved < 0.) == self.up {
            0.
        } else {
            self.back + moved.abs()
        };
        if self.back > slack {
            (self.up, self.back) = (!self.up, 0.);
        }
    }

    /// The slider moved to `part` of the way down a page
    fn land(&mut self, top: usize, offset: f32, slack: f32, part: f32, ratio: f32) {
        self.follow(top, offset, slack);
        self.from_below = false;
        self.landed = Some(part);
        self.laid.insert(top, ratio);
    }

    /// How far to move to keep a page's end in place
    fn hold(&self, ratio: f32) -> f32 {
        let laid = self.laid.get(&self.top).copied().unwrap_or(ratio);
        if self.from_below { ratio - laid } else { 0. }
    }
}
pub struct Reader {
    source: Source,
    cache: Entity<ImageCache>,
    store: Entity<Store>,
    manga: Value,
    chapters: Arc<Vec<Value>>,
    /// Lists are newest first, so the next chapter is `chapter - 1`.
    chapter: usize,
    pages: Vec<Value>,
    page: usize,
    series_mode: crate::store::SeriesReadingMode,
    mode: Mode,
    /// Paged mode turns right to left: the left arrow and left side go forward.
    rtl: bool,
    /// Paged mode shows two portrait pages side by side when available.
    double_page: bool,
    /// Space in px between side-by-side pages (double mode) and stacked pages (vertical mode).
    page_gap: u32,
    strip: ListState,
    track: Track,
    /// Page sizes, kept after their pictures are dropped
    sizes: HashMap<String, (u32, u32)>,
    inflight: HashSet<usize>,
    /// Pages that failed. They're retried when the reader moves.
    failed: HashSet<usize>,
    /// Pages already fetched since the reader last moved
    fetched: HashSet<usize>,
    /// Pages already retried once since the reader last moved.
    retried: HashSet<usize>,
    /// Percent of each requested page that has arrived.
    loading: HashMap<usize, Arc<AtomicU8>>,
    /// Bumped on chapter or mode change so late results get dropped.
    generation: u64,
    viewport: Size<Pixels>,
    scale: f32,
    status: SharedString,
    focus: FocusHandle,
    /// The overlay shows until `chrome_until`. `chrome_gen` cancels old hide timers.
    chrome: bool,
    chrome_until: Instant,
    chrome_gen: u64,
    chrome_anim: u64,
    scrubbing: bool,
    scrub_tick: u64,
    chapter_menu: bool,
    /// The page actions menu's anchor, while open.
    page_menu: Option<Point<Pixels>>,
    chapter_scroll: UniformListScrollHandle,
    settings_scroll: gpui::ScrollHandle,
    settings_open: bool,
    settings_tab: SettingsTab,
    glide: f32,
    glide_at: Instant,
    stay_fullscreen: bool,
    refit: bool,
    decoded_for: Size<Pixels>,
    /// Page zoom, apart from the app's own
    zoom: f32,
    /// This series' own zoom, or None for the default
    own_zoom: Option<f32>,
    /// How far the zoomed page's centre sits from the window's centre
    pan: Point<f32>,
    shown: (usize, usize),
    /// The zoom pages are decoded for, and the ones still waiting to be redone for it
    decoded_zoom: f32,
    stale: HashSet<usize>,
    zoom_gen: u64,
    /// Horizontal drag offset during a paged touch swipe
    swipe_x: f32,
    swiping: bool,
    /// Remaining horizontal slide-in / spring-back offset after turning or cancelling a swipe.
    turn_slide: f32,
    turn_slide_at: Instant,
    turn_transition: Option<SlideTransition>,
    /// Accumulated scroll delta and generation timer for smooth wheel/trackpad page turning.
    wheel_accum: f32,
    wheel_at: Instant,
    wheel_gen: u64,
    /// Last midpoint during a two-finger pinch gesture, for simultaneous panning
    pinch_pos: Option<Point<Pixels>>,
    /// Last cursor position while dragging with the middle mouse button to pan.
    middle_pan_pos: Option<Point<Pixels>>,
    tap_hint: bool,
    /// The custom tap zone rectangles being edited, while the editor is open.
    tap_editor: Option<TapEditor>,
    /// Bumped to cancel a running double-tap zoom animation.
    zoom_anim: u64,
    /// Keeps the screen from dimming or locking while the reader is open.
    _awake: Option<gpui::ActivityGuard>,
    /// Showing the second half of a split wide spread.
    split_second: bool,
    /// Active inline chapter transition card in paged mode (`Prev` or `Next`).
    chapter_transition: Option<ChapterTransitionEdge>,
    /// Last pixel-affecting filter applied to decoded pages.
    applied_filter: crate::store::ReaderFilter,
    /// Active slider id while dragging in reader settings.
    slider_drag: Rc<Cell<Option<&'static str>>>,
    /// Avoids flashing on the very first page shown when opening the reader.
    flash_armed: bool,
    flash_turns: u32,
    flash_overlay: Option<u32>,
    flash_gen: u64,
    toast: Option<SharedString>,
    toast_gen: u64,
    /// Per-page edge-sampled background colors (`0xRRGGBB`) for `ReaderBackground::Automatic`.
    page_bg: HashMap<usize, u32>,
    /// Automatic webtoon detection state for the active series (`Undecided` until resolved).
    webtoon_verdict: WebtoonVerdict,
    /// Unscaled cropped dimensions sampled for loaded pages while `webtoon_verdict` is `Undecided`.
    webtoon_samples: HashMap<usize, (u32, u32)>,
    auto_scroll: bool,
    auto_scroll_gen: u64,
    /// Shown under the chapter name when opening it in the browser failed. Cleared on the next chapter.
    notice: Option<SharedString>,
    /// Where the bottom toolbar's right edge was last drawn, so key hints can wrap beside it.
    bar_right: Rc<Cell<f32>>,
    /// A bookmark's page and spot, until the strip can scroll there
    jump: Option<(usize, f32, Option<Instant>)>,
    /// Set while only looking at a bookmark: how far it has scrolled from there
    peek: Option<f32>,
    /// A bookmark made before its page decoded, so its thumbnail can save once it does
    pending_thumb: Option<PendingThumb>,
}

/// A bookmark whose thumbnail waits for its page to decode.
struct PendingThumb {
    /// The page's key in the image cache
    key: String,
    path: PathBuf,
    chapter_url: String,
    page: usize,
    top: f32,
}

impl EventEmitter<ReaderEvent> for Reader {}

impl Drop for Reader {
    fn drop(&mut self) {
        page_cache::clear_incognito();
    }
}

impl Reader {
    pub fn new(
        source: Source,
        cache: Entity<ImageCache>,
        store: Entity<Store>,
        manga: Value,
        chapters: Arc<Vec<Value>>,
        index: usize,
        page: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let prefs = store.read(cx).prefs();
        let series_mode = store
            .read(cx)
            .get(&source.id, manga["url"].as_str().unwrap_or_default())
            .map_or(crate::store::SeriesReadingMode::Default, |s| s.reading_mode);
        let (resolved_mode, rtl) = resolve_reading_mode(series_mode, prefs);
        let genres = extract_manga_genres(&manga);
        let mut webtoon_verdict =
            if series_mode == crate::store::SeriesReadingMode::Default && prefs.detect_webtoons {
                webtoon_verdict_from_metadata(&genres, &source.name)
            } else {
                WebtoonVerdict::NotWebtoon
            };
        let detected_mode = if webtoon_verdict == WebtoonVerdict::Webtoon {
            Mode::Vertical
        } else {
            resolved_mode
        };
        let mode = if crate::demo_mode() == "vertical" {
            Mode::Vertical
        } else {
            detected_mode
        };
        if mode == Mode::Vertical && webtoon_verdict == WebtoonVerdict::Undecided {
            webtoon_verdict = WebtoonVerdict::Webtoon;
        }
        let viewport = crate::titlebar::viewport(window);
        let double_page = effective_double_page(
            prefs.page_layout,
            f32::from(viewport.width),
            f32::from(viewport.height),
        );
        let page_gap = prefs.page_gap;
        let own_zoom = store
            .read(cx)
            .get(&source.id, manga["url"].as_str().unwrap_or_default())
            .and_then(|s| s.reader_zoom);
        let zoom = start_zoom(own_zoom, prefs.reader_zoom);
        let hint_preset = match mode {
            Mode::Paged => prefs.tap_zones,
            Mode::Vertical => prefs.vertical_tap_zones(),
        };
        let tap_hint = hint_preset != crate::store::TapZonePreset::Disabled
            && (!prefs.tap_zones_seen || prefs.tap_zones_always_show);
        let mut this = Reader {
            source,
            cache,
            store,
            manga,
            chapters,
            chapter: index,
            pages: vec![],
            page: 0,
            series_mode,
            mode,
            rtl,
            double_page,
            page_gap,
            jump: None,
            peek: None,
            pending_thumb: None,
            strip: ListState::new(0, ListAlignment::Top, px(1500.)),
            track: Track::default(),
            sizes: HashMap::new(),
            inflight: HashSet::new(),
            failed: HashSet::new(),
            fetched: HashSet::new(),
            retried: HashSet::new(),
            loading: HashMap::new(),
            generation: 0,
            viewport: crate::titlebar::viewport(window),
            scale: window.scale_factor(),
            status: "".into(),
            focus,
            chrome: false,
            chrome_until: Instant::now(),
            chrome_gen: 0,
            chrome_anim: 0,
            scrubbing: false,
            scrub_tick: 0,
            chapter_menu: false,
            page_menu: None,
            chapter_scroll: UniformListScrollHandle::new(),
            settings_scroll: gpui::ScrollHandle::new(),
            settings_open: false,
            settings_tab: SettingsTab::ReadingMode,
            glide: 0.,
            glide_at: Instant::now(),
            // Mac windows can be full screen without the reader
            stay_fullscreen: cfg!(target_os = "macos") && window.is_fullscreen(),
            refit: false,
            decoded_for: crate::titlebar::viewport(window),
            zoom,
            own_zoom,
            pan: point(0., 0.),
            shown: (usize::MAX, 0),
            decoded_zoom: zoom.max(1.),
            stale: HashSet::new(),
            zoom_gen: 0,
            swipe_x: 0.,
            swiping: false,
            turn_slide: 0.,
            turn_slide_at: Instant::now(),
            turn_transition: None,
            wheel_accum: 0.,
            wheel_at: Instant::now(),
            wheel_gen: 0,
            pinch_pos: None,
            middle_pan_pos: None,
            tap_hint,
            tap_editor: None,
            zoom_anim: 0,
            _awake: None,
            split_second: false,
            chapter_transition: None,
            applied_filter: prefs.reader_filter,
            slider_drag: Rc::new(Cell::new(None)),
            flash_armed: false,
            flash_turns: 0,
            flash_overlay: None,
            flash_gen: 0,
            toast: None,
            toast_gen: 0,
            page_bg: HashMap::new(),
            webtoon_verdict,
            webtoon_samples: HashMap::new(),
            auto_scroll: false,
            auto_scroll_gen: 0,
            notice: None,
            bar_right: Rc::default(),
        };
        if this.store.read(cx).prefs().reader_fullscreen && !window.is_fullscreen() {
            window.toggle_fullscreen();
            this.refit = true;
        }
        this.show_chrome(Duration::from_secs(1), cx);
        if tap_hint {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(4)).await;
                let _ = this.update(cx, |this, cx| this.dismiss_tap_hint(cx));
            })
            .detach();
        }
        this.open_chapter(index, page, cx);
        if !this.store.read(cx).prefs().allow_screen_sleep {
            this.keep_awake(true, cx);
        }
        if this.store.read(cx).prefs().show_reading_mode {
            this.show_toast(reading_mode_toast_label(this.mode, this.rtl), cx);
        }
        if crate::demo().is_some() {
            this.run_demo(window, cx);
        }
        this
    }

    /// Holds or releases the idle inhibitor that keeps the screen on while reading.
    fn keep_awake(&mut self, on: bool, cx: &mut Context<Self>) {
        if !on {
            self._awake = None;
            return;
        }
        if self._awake.is_some() {
            return;
        }
        let request = cx.prevent_idle_sleep("Reading");
        cx.spawn(async move |this, cx| {
            if let Ok(guard) = request.await {
                let _ = this.update(cx, |this, cx| {
                    // The setting may have been turned off while the request was pending
                    if !this.store.read(cx).prefs().allow_screen_sleep {
                        this._awake = Some(guard);
                    }
                });
            }
        })
        .detach();
    }

    fn dismiss_tap_hint(&mut self, cx: &mut Context<Self>) {
        if self.tap_hint {
            self.tap_hint = false;
            self.store
                .update(cx, |s, cx| s.edit_prefs(cx, |p| p.tap_zones_seen = true));
            cx.notify();
        }
    }

    /// Tap zone preset and invert setting for the current reading mode.
    fn tap_config(
        &self,
        prefs: &crate::store::Prefs,
    ) -> (crate::store::TapZonePreset, crate::store::TapInvert) {
        match self.mode {
            Mode::Paged => (prefs.tap_zones, prefs.tap_invert),
            Mode::Vertical => (prefs.vertical_tap_zones(), prefs.vertical_tap_invert),
        }
    }

    fn show_chrome(&mut self, for_: Duration, cx: &mut Context<Self>) {
        if !self.chrome {
            self.chrome_anim += 1;
        }
        self.chrome = true;
        self.chrome_until = Instant::now() + for_;
        self.schedule_hide(cx);
    }

    pub fn leave_fullscreen(&self, window: &mut Window) {
        if !self.stay_fullscreen && window.is_fullscreen() {
            window.toggle_fullscreen();
        }
    }

    fn min_zoom(&self, cx: &Context<Self>) -> f32 {
        if self.mode == Mode::Vertical && self.store.read(cx).prefs().webtoon_disable_zoom_out {
            1.0
        } else {
            ZOOM_MIN
        }
    }

    fn set_zoom(&mut self, zoom: f32, cx: &mut Context<Self>) {
        self.zoom_anim += 1;
        let clamped = zoom.clamp(self.min_zoom(cx), ZOOM_MAX);
        if clamped != self.zoom {
            self.own_zoom = Some(clamped);
            let (source_id, url) = (
                self.source.id.clone(),
                self.manga["url"].as_str().unwrap_or_default().to_string(),
            );
            self.store.update(cx, |s, cx| {
                s.set_reader_zoom(&source_id, &url, Some(clamped), cx)
            });
        }
        self.apply_zoom(zoom, point(0., 0.), cx);
    }

    fn set_auto_scroll(&mut self, enabled: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.auto_scroll = enabled;
        self.auto_scroll_gen += 1;
        let scroll_gen = self.auto_scroll_gen;
        self.show_toast(
            if enabled {
                "Auto-scroll on"
            } else {
                "Auto-scroll off"
            },
            cx,
        );
        cx.notify();
        if !enabled {
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            let mut waited = Duration::ZERO;
            let mut next_tick = Duration::from_millis(16);
            loop {
                let tick_started = Instant::now();
                cx.background_executor().timer(next_tick).await;
                let elapsed = tick_started.elapsed();
                let next = this
                    .update_in(cx, |this, window, cx| -> Option<u64> {
                        if !this.auto_scroll || this.auto_scroll_gen != scroll_gen {
                            return None;
                        }
                        let paused = this.settings_open
                            || this.chapter_menu
                            || this.page_menu.is_some()
                            || this.tap_editor.is_some()
                            || this.scrubbing;
                        if paused {
                            waited = Duration::ZERO;
                            return Some(100);
                        }
                        let prefs = this.store.read(cx).prefs();
                        let interval_secs = prefs.autoscroll_interval_secs().max(0.1);
                        let smooth = prefs.smooth_auto_scroll;
                        if this.mode == Mode::Vertical && smooth {
                            waited = Duration::ZERO;
                            let vh = f32::from(this.viewport.height).max(100.);
                            let dt = elapsed.as_secs_f32().clamp(0.001, 0.1);
                            let dy = (vh / interval_secs) * dt;
                            this.strip.scroll_by(px(dy));
                            cx.notify();
                            Some(16)
                        } else {
                            waited += elapsed;
                            let target = Duration::from_secs_f32(interval_secs);
                            if waited >= target {
                                waited = Duration::ZERO;
                                match this.mode {
                                    Mode::Vertical => {
                                        let vh = f32::from(this.viewport.height) * 0.85;
                                        this.glide_by(vh, cx);
                                    }
                                    Mode::Paged => this.turn(1, window, cx),
                                }
                            }
                            let remaining =
                                target.saturating_sub(waited).as_millis().clamp(16, 100) as u64;
                            Some(remaining)
                        }
                    })
                    .ok()
                    .flatten();
                let Some(ms) = next else {
                    break;
                };
                next_tick = Duration::from_millis(ms);
            }
        })
        .detach();
    }

    fn zoom_focal(&self, focal: Point<Pixels>, window: &Window) -> Point<f32> {
        let origin = crate::titlebar::origin(window);
        let center_x = origin.0 + f32::from(self.viewport.width) * 0.5;
        let center_y = origin.1 + f32::from(self.viewport.height) * 0.5;
        point(f32::from(focal.x) - center_x, f32::from(focal.y) - center_y)
    }

    fn set_zoom_at(
        &mut self,
        zoom: f32,
        focal: Point<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.zoom_anim += 1;
        let focal = self.zoom_focal(focal, window);
        self.apply_zoom(zoom, focal, cx);
    }

    /// Eases the zoom to `target` around `focal` over the configured animation duration, as on double-tap.
    fn animate_zoom_at(
        &mut self,
        target: f32,
        focal: Point<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let focal = self.zoom_focal(focal, window);
        let start = self.zoom;
        let target = target.clamp(self.min_zoom(cx), ZOOM_MAX);
        self.zoom_anim += 1;
        let dur = self
            .store
            .read(cx)
            .prefs()
            .double_tap_anim_speed
            .duration_secs();
        if dur <= 0.0 {
            self.apply_zoom(target, focal, cx);
            cx.notify();
            return;
        }
        let anim = self.zoom_anim;
        cx.spawn(async move |this, cx| {
            let began = Instant::now();
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let t = began.elapsed().as_secs_f32() / dur;
                let done = this
                    .update(cx, |this, cx| {
                        if this.zoom_anim != anim {
                            return true;
                        }
                        this.apply_zoom(start + (target - start) * ease_out_cubic(t), focal, cx);
                        cx.notify();
                        t >= 1.
                    })
                    .unwrap_or(true);
                if done {
                    break;
                }
            }
        })
        .detach();
    }

    /// Goes back to the default zoom from Settings.
    fn reset_zoom(&mut self, cx: &mut Context<Self>) {
        self.own_zoom = None;
        let zoom = start_zoom(None, self.store.read(cx).prefs().reader_zoom);
        self.apply_zoom(zoom, point(0., 0.), cx);
    }

    fn apply_zoom(&mut self, zoom: f32, focal: Point<f32>, cx: &mut Context<Self>) {
        let zoom = zoom.clamp(self.min_zoom(cx), ZOOM_MAX);
        let ratio = zoom / self.zoom;
        if ratio == 1. {
            return;
        }
        self.zoom = zoom;
        self.pan = zoom_pan(self.pan, focal, ratio);
        self.swipe_x = 0.;
        self.swiping = false;
        self.turn_slide = 0.;
        self.turn_transition = None;
        self.wheel_accum = 0.;
        if self.mode == Mode::Vertical {
            self.strip.remeasure();
        }
        self.chrome = true;
        self.chrome_until = self
            .chrome_until
            .max(Instant::now() + Duration::from_secs(2));
        self.schedule_hide(cx);

        // Sharpen once the zoom settles, keeping the old pictures up until the new ones arrive
        self.zoom_gen += 1;
        let generation = self.zoom_gen;
        let (store, source, own) = (self.store.clone(), self.source.id.clone(), self.own_zoom);
        let url = self.manga["url"].as_str().unwrap_or_default().to_string();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            // Saves even if the reader closed meanwhile
            if this
                .read_with(cx, |this, _| this.zoom_gen == generation)
                .unwrap_or(true)
            {
                store.update(cx, |s, cx| s.set_reader_zoom(&source, &url, own, cx));
            }
            let _ = this.update(cx, |this, cx| {
                if this.zoom_gen == generation && this.zoom.max(1.) != this.decoded_zoom {
                    this.decoded_zoom = this.zoom.max(1.);
                    if !this.pages.is_empty() {
                        this.stale = (0..this.pages.len()).collect();
                        this.inflight.clear();
                        this.generation += 1;
                        this.sync(None, cx);
                    }
                }
            });
        })
        .detach();
    }

    /// Cmd or Ctrl with the wheel zooms, touch swipes turn unzoomed pages, and otherwise scrolls/pans
    fn on_wheel(&mut self, ev: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.scrubbing {
            return;
        }
        let delta = ev.delta.pixel_delta(px(WHEEL_STEP));
        self.jump = None;
        if ev.modifiers.secondary(cx) {
            cx.stop_propagation();
            let by = ev.delta.pixel_delta(px(WHEEL_ZOOM_STEP));
            self.set_zoom_at(
                self.zoom * (f32::from(by.y) / 600.).exp(),
                ev.position,
                window,
                cx,
            );
            return;
        }
        if self.mode == Mode::Paged && ev.source == ScrollSource::Touch {
            cx.stop_propagation();
            if drag_swipes_pages(self.mode, self.zoom) {
                match ev.touch_phase {
                    TouchPhase::Started => self.begin_swipe(f32::from(delta.x)),
                    TouchPhase::Moved => self.move_swipe(f32::from(delta.x), cx),
                    TouchPhase::Ended => self.end_swipe(window, cx),
                    TouchPhase::Cancelled => self.cancel_swipe(cx),
                }
            } else {
                self.swipe_x = 0.;
                self.swiping = false;
                self.pan.x += f32::from(delta.x);
                self.pan.y += f32::from(delta.y);
            }
            cx.notify();
            return;
        }
        let (wheel_on, wheel_sens, wheel_invert) = {
            let p = self.store.read(cx).prefs();
            (
                p.wheel_turn_pages,
                p.wheel_sensitivity(),
                p.wheel_turn_invert,
            )
        };
        if self.mode == Mode::Paged && self.zoom <= 1.01 && wheel_on {
            cx.stop_propagation();
            let (dx, dy) = (f32::from(delta.x), f32::from(delta.y));
            let forward = self.forward();
            if !ev.delta.precise() {
                if self.wheel_at.elapsed() > Duration::from_millis(400) {
                    self.wheel_accum = 0.;
                }
                self.wheel_at = Instant::now();
                self.swipe_x = 0.;
                self.wheel_gen += 1;
                if let Some(dir) = wheel_discrete_dir(dx, dy, forward, wheel_invert)
                    && let Some(turn) = wheel_discrete_step(&mut self.wheel_accum, dir, wheel_sens)
                {
                    self.turn(turn, window, cx);
                }
            } else {
                if ev.touch_phase == TouchPhase::Started
                    || self.wheel_at.elapsed() > Duration::from_millis(250)
                {
                    self.wheel_accum = 0.;
                }
                self.wheel_at = Instant::now();
                let step = wheel_precise_step(dx, dy, forward, wheel_invert);
                self.wheel_accum += step;
                let threshold = wheel_turn_threshold(f32::from(self.viewport.width), wheel_sens);
                if self.wheel_accum.abs() >= threshold {
                    let dir = if self.wheel_accum > 0. { 1 } else { -1 };
                    let drag_x = self.swipe_x;
                    self.wheel_accum = 0.;
                    self.swipe_x = 0.;
                    self.wheel_gen += 1;
                    self.go_with_slide_from(dir, drag_x, window, cx);
                } else if matches!(ev.touch_phase, TouchPhase::Ended | TouchPhase::Cancelled) {
                    self.start_spring_back(cx);
                    self.swipe_x = 0.;
                    self.wheel_accum = 0.;
                    self.wheel_gen += 1;
                } else {
                    let preview_max = (f32::from(self.viewport.width) * 0.35).clamp(120., 400.);
                    self.swipe_x = (-(self.wheel_accum / threshold) * preview_max * forward as f32)
                        .clamp(-preview_max, preview_max);
                    self.turn_slide = 0.;
                    self.turn_transition = None;
                    self.wheel_gen += 1;
                    let generation = self.wheel_gen;
                    cx.spawn(async move |this, cx| {
                        cx.background_executor()
                            .timer(Duration::from_millis(180))
                            .await;
                        let _ = this.update(cx, |this, cx| {
                            if this.wheel_gen == generation && !this.swiping {
                                this.start_spring_back(cx);
                                this.swipe_x = 0.;
                                this.wheel_accum = 0.;
                                cx.notify();
                            }
                        });
                    })
                    .detach();
                }
            }
            cx.notify();
            return;
        }
        let percent = self.store.read(cx).prefs().wheel_percent.unwrap_or(100);
        let delta = ev.delta.pixel_delta(px(WHEEL_STEP * percent as f32 / 100.));
        let mut dy = f32::from(delta.y);
        if !cfg!(target_os = "macos") && !ev.delta.precise() {
            dy = within_screen(dy, f32::from(self.viewport.height));
        }
        self.pan.x += f32::from(delta.x);
        match self.mode {
            Mode::Paged => self.pan.y += dy,
            // Notches glide and trackpads stay native
            Mode::Vertical if !ev.delta.precise() => {
                cx.stop_propagation();
                self.glide_by(-dy, cx);
            }
            Mode::Vertical => self.peek_scroll(-dy, cx),
        }
        cx.notify();
    }

    fn glide_by(&mut self, dy: f32, cx: &mut Context<Self>) {
        self.jump = None;
        self.peek_scroll(dy, cx);
        if self.glide == 0. {
            self.glide_at = Instant::now();
        }
        self.glide = if self.glide * dy < 0. {
            dy
        } else {
            self.glide + dy
        };
        cx.notify();
    }

    fn pan_by(&mut self, dx: f32, dy: f32, cx: &mut Context<Self>) {
        let (pan, strip_scroll) = pan_delta(self.mode, self.pan, dx, dy);
        self.pan = pan;
        if strip_scroll != 0. {
            self.strip.scroll_by(px(strip_scroll));
        }
        cx.notify();
    }

    fn begin_swipe(&mut self, initial_dx: f32) {
        self.swiping = true;
        self.turn_slide = 0.;
        self.turn_transition = None;
        self.swipe_x = initial_dx;
    }

    fn move_swipe(&mut self, dx: f32, cx: &Context<Self>) {
        if !self.swiping {
            return;
        }
        self.swipe_x += dx;
        let cur = self.current_item();
        let max_drag = swipe_companion(self.swipe_x, self.forward())
            .and_then(|(_, d)| self.adjacent_item(d, cx))
            .map(|comp| self.item_stride(cur, comp, cx))
            .unwrap_or_else(|| (f32::from(self.viewport.width) * 0.4).max(140.));
        self.swipe_x = self.swipe_x.clamp(-max_drag, max_drag);
    }

    fn end_swipe(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.swiping {
            return;
        }
        let drag_x = self.swipe_x;
        if let Some(dir) = swipe_delta(drag_x, f32::from(self.viewport.width), self.forward()) {
            self.swipe_x = 0.;
            self.swiping = false;
            self.go_with_slide_from(dir, drag_x, window, cx);
        } else {
            self.start_spring_back(cx);
            self.swipe_x = 0.;
            self.swiping = false;
        }
    }

    fn cancel_swipe(&mut self, cx: &Context<Self>) {
        if !self.swiping {
            return;
        }
        self.start_spring_back(cx);
        self.swipe_x = 0.;
        self.swiping = false;
    }

    fn extend_chrome(&mut self, cx: &mut Context<Self>) {
        if self.chrome {
            self.chrome_until = self.chrome_until.max(Instant::now()) + Duration::from_secs(5);
            self.schedule_hide(cx);
        }
    }

    fn toggle_chrome(&mut self, cx: &mut Context<Self>) {
        if self.chrome {
            self.chrome = false;
            self.chrome_gen += 1;
            cx.notify();
        } else {
            self.show_chrome(Duration::from_secs(5), cx);
        }
    }

    fn schedule_hide(&mut self, cx: &mut Context<Self>) {
        self.chrome_gen += 1;
        let (generation, until) = (self.chrome_gen, self.chrome_until);
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(until.saturating_duration_since(Instant::now()))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.chrome_gen == generation && !this.settings_open {
                    this.chrome = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn key(&self, i: usize) -> String {
        format!(
            "page:{:?}:{}#{i}",
            self.mode,
            self.chapters[self.chapter]["url"]
                .as_str()
                .unwrap_or_default()
        )
    }

    fn column_width(&self, cx: &Context<Self>) -> f32 {
        vertical_column_width(
            f32::from(self.viewport.width),
            self.store.read(cx).prefs().webtoon_side_padding,
        )
    }

    /// `usize::MAX` opens the chapter at its last page.
    fn open_chapter(&mut self, index: usize, start: usize, cx: &mut Context<Self>) {
        self.notice = None;
        self.release_all(None, cx);
        self.chapter = index;
        self.pages.clear();
        self.page = 0;
        self.split_second = false;
        self.chapter_transition = None;
        self.stale.clear();
        self.inflight.clear();
        self.loading.clear();
        self.page_bg.clear();
        self.webtoon_samples.clear();
        self.generation += 1;
        self.glide = 0.;
        self.swipe_x = 0.;
        self.swiping = false;
        self.turn_slide = 0.;
        self.turn_transition = None;
        self.wheel_accum = 0.;
        self.pinch_pos = None;
        self.strip.reset(0);
        self.track = Track::default();
        self.sizes.clear();
        self.jump = None;
        self.peek = None;
        self.pending_thumb = None;
        self.status = "Loading chapter…".into();
        cx.notify();
        let generation = self.generation;
        let source = self.source.clone();
        let chapter = self.chapters[index].clone();
        let title = self
            .store
            .read(cx)
            .get(
                &self.source.id,
                self.manga["url"].as_str().unwrap_or_default(),
            )
            .map(|s| s.download_title().to_string())
            .unwrap_or_else(|| self.manga["title"].as_str().unwrap_or_default().to_string());
        let url = chapter["url"].as_str().unwrap_or_default();
        let start = start_page(
            self.store.read(cx).get(
                &self.source.id,
                self.manga["url"].as_str().unwrap_or_default(),
            ),
            url,
            start,
        );
        cx.spawn(async move |this, cx| {
            // A downloaded chapter reads from disk, with no network at all.
            let local = {
                let (source, chapter) = (source.clone(), chapter.clone());
                cx.background_executor()
                    .spawn(async move { crate::downloads::local_pages(&source, &title, &chapter) })
                    .await
            };
            let was_local = local.is_some();
            let result = match local {
                Some(files) => Ok(Value::Array(
                    files.into_iter().map(|f| json!({ "local": f })).collect(),
                )),
                None => {
                    source
                        .call(cx, "pages", json!({ "chapter": chapter }))
                        .await
                }
            };
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                match result {
                    Ok(v) => {
                        this.pages = v.as_array().cloned().unwrap_or_default();
                        if this.pages.is_empty() {
                            this.status = "This chapter has no pages".into();
                        } else {
                            this.page = start.min(this.pages.len() - 1);
                            // A bookmark's page wins over the unread reset
                            if let Some(&(page, ..)) = this.jump.as_ref() {
                                this.page = page.min(this.pages.len() - 1);
                            }
                            this.strip.reset(this.pages.len() + 1);
                            if this.page > 0 {
                                this.strip.scroll_to(ListOffset {
                                    item_ix: this.page,
                                    offset_in_item: px(0.),
                                });
                            }
                            this.status = "Loading page…".into();
                            this.sync(None, cx);
                            if was_local
                                && this.source.id != crate::local::ID
                                && this.source.installed
                            {
                                let ahead = this.store.read(cx).prefs().download_ahead as usize;
                                if ahead > 0 {
                                    this.queue_ahead(ahead, cx);
                                }
                            }
                        }
                    }
                    Err(e) => this.status = e.into(),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn segment(&self, _page: usize) -> Segment {
        Segment {
            chapter: self.chapter,
            start: 0,
            len: self.pages.len(),
        }
    }

    pub fn jump_to(&mut self, page: usize, top: f32) {
        self.jump = Some((page, top, None));
        self.peek = Some(0.);
    }

    /// The person moved on from a bookmark, so progress follows them again
    fn start_reading(&mut self, cx: &mut Context<Self>) {
        if !self.pages.is_empty() && self.peek.take().is_some() {
            self.save_progress(cx);
        }
    }

    /// A screenful away from the bookmark counts as reading on
    fn peek_scroll(&mut self, dy: f32, cx: &mut Context<Self>) {
        let Some(moved) = &mut self.peek else { return };
        *moved += dy;
        if moved.abs() > f32::from(self.viewport.height) {
            self.start_reading(cx);
        }
    }

    /// Waits for the page's real height, or the list would cut the offset short
    fn apply_jump(&mut self, window: &mut Window, cx: &Context<Self>) {
        let Some((page, top, since)) = self.jump else {
            return;
        };
        if self.pages.is_empty() {
            return;
        }
        let since = since.unwrap_or_else(Instant::now);
        self.jump = Some((page, top, Some(since)));
        if since.elapsed() > JUMP_FOR || self.mode != Mode::Vertical || page >= self.pages.len() {
            self.jump = None;
            return;
        }
        if self.strip.logical_scroll_top().item_ix != page {
            self.strip.scroll_to(ListOffset {
                item_ix: page,
                offset_in_item: px(0.),
            });
        }
        if !self.sizes.contains_key(&self.key(page)) {
            return;
        }
        let col = self.column_width(cx) * self.zoom;
        let tall = self.ratio(page) * col;
        if self
            .strip
            .bounds_for_item(page)
            .is_some_and(|b| f32::from(b.size.height) >= tall * 0.98)
        {
            self.strip.scroll_to(ListOffset {
                item_ix: page,
                offset_in_item: px(top * col),
            });
            self.jump = None;
        }
        window.request_animation_frame();
    }

    /// A short message in the corner.
    fn flash(&mut self, msg: SharedString, cx: &mut Context<Self>) {
        self.notice = Some(msg.clone());
        self.show_chrome(Duration::from_secs(2), cx);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let _ = this.update(cx, |this, cx| {
                if this.notice.as_ref() == Some(&msg) {
                    this.notice = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// An explicit save, so it works in Incognito too. It never adds to History.
    fn toggle_page_bookmark(&mut self, cx: &mut Context<Self>) {
        if self.page >= self.pages.len() {
            return;
        }
        let seg = self.segment(self.page);
        let chapter = &self.chapters[seg.chapter];
        let at = self.strip.logical_scroll_top();
        let width = self.column_width(cx) * self.zoom;
        let divider = if seg.start > 0 && self.page == seg.start {
            f32::from(crate::u(96.) + crate::u(20.))
        } else {
            0.
        };
        let top = if self.mode == Mode::Vertical && at.item_ix == self.page && width > 0. {
            (f32::from(at.offset_in_item) - divider).max(0.) / width
        } else {
            0.
        };
        let mark = PageBookmark {
            chapter_url: chapter["url"].as_str().unwrap_or_default().to_string(),
            chapter_name: chapter["name"].as_str().unwrap_or("Chapter").to_string(),
            page: self.page.saturating_sub(seg.start),
            at: now_ms(),
            top,
        };
        if mark.chapter_url.is_empty() {
            self.flash("Can't bookmark this page".into(), cx);
            return;
        }
        let thumb = crate::thumbs::path(&self.source.id, &mark.chapter_url, mark.page);
        let number = mark.page + 1;
        let (chapter_url, page, top) = (mark.chapter_url.clone(), mark.page, mark.top);
        let (source, manga, chapters) = (
            self.source.clone(),
            self.manga.clone(),
            self.chapters.clone(),
        );
        let added = self.store.update(cx, |store, cx| {
            store.update(&source.id, &source.name, &manga, cx, |s| {
                if s.chapters.is_empty() {
                    s.chapters = chapters;
                }
                s.toggle_page_bookmark(mark)
            })
        });
        if let Some(path) = thumb {
            let key = format!("thumb:{}", path.display());
            if let Some(old) = self.cache.update(cx, |c, _| c.remove(&key)) {
                drop_images(cx, None, old.to_vec());
            }
            if added {
                self.save_or_wait_thumb(
                    PendingThumb {
                        key: self.key(self.page),
                        path,
                        chapter_url,
                        page,
                        top,
                    },
                    cx,
                );
            } else {
                crate::thumbs::remove(&path);
                // A save still waiting on this page is no longer wanted
                self.pending_thumb = self
                    .pending_thumb
                    .take()
                    .filter(|p| p.chapter_url != chapter_url || p.page != page);
            }
        }
        let text = if added {
            format!("付箋 Page {number} bookmarked")
        } else {
            format!("Removed bookmark from page {number}")
        };
        self.flash(text.into(), cx);
    }

    /// Saves the thumbnail at once, or waits for the page to decode first.
    fn save_or_wait_thumb(&mut self, pending: PendingThumb, cx: &mut Context<Self>) {
        if let Some(picture) = self.cache.update(cx, |c, _| c.get(&pending.key)) {
            self.save_thumb(pending, picture, cx);
        } else {
            self.pending_thumb = Some(pending);
        }
    }

    /// Saves a thumbnail that was waiting for its page to decode.
    fn flush_pending_thumb(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.pending_thumb.take() else {
            return;
        };
        let still = self
            .store
            .read(cx)
            .get(
                &self.source.id,
                self.manga["url"].as_str().unwrap_or_default(),
            )
            .is_some_and(|s| {
                s.page_bookmark(&pending.chapter_url, pending.page)
                    .is_some()
            });
        if still {
            self.save_or_wait_thumb(pending, cx);
        }
    }

    /// Saves the page's thumbnail off the main thread, dropping the file if the bookmark went away while it saved.
    fn save_thumb(&mut self, pending: PendingThumb, picture: Picture, cx: &mut Context<Self>) {
        let (source, manga) = (self.source.id.clone(), self.manga.clone());
        let PendingThumb {
            path,
            chapter_url,
            page,
            top,
            ..
        } = pending;
        let saving = path.clone();
        let store = self.store.clone();
        cx.spawn(async move |this, cx| {
            let saved = cx
                .background_executor()
                .spawn(async move { crate::thumbs::save(&saving, picture, top) })
                .await;
            if let Err(e) = &saved {
                eprintln!("bookmark thumbnail: {e}");
                let _ = this.update(cx, |this, cx| {
                    this.flash("Couldn't save the thumbnail".into(), cx)
                });
            }
            // The store outlives the reader, so this runs even after it closes
            store.update(cx, |store, cx| {
                let still = store
                    .get(&source, manga["url"].as_str().unwrap_or_default())
                    .is_some_and(|s| s.page_bookmark(&chapter_url, page).is_some());
                if !still {
                    crate::thumbs::remove(&path);
                } else if saved.is_ok() {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn prev_chapter(&mut self, cx: &mut Context<Self>) {
        if self.chapter + 1 < self.chapters.len() {
            self.open_chapter(self.chapter + 1, 0, cx);
        }
    }
    /// Opens this chapter's page on the source's site, for its comments. The extension builds the link.
    fn open_in_browser(&mut self, cx: &mut Context<Self>) {
        // A removed extension can't build the link, and a downloaded-only chapter may have no url to build it from.
        let chapter = self
            .chapters
            .get(self.chapter)
            .filter(|c| c["url"].as_str().is_some_and(|u| !u.is_empty()))
            .cloned();
        let Some(chapter) =
            chapter.filter(|_| self.source.installed && self.source.id != crate::local::ID)
        else {
            self.notice = Some("No link for this chapter".into());
            self.show_chrome(Duration::from_secs(5), cx);
            cx.notify();
            return;
        };
        let source = self.source.clone();
        cx.spawn(async move |this, cx| {
            let result = source
                .call(cx, "chapterUrl", json!({ "chapter": chapter }))
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(v) if v.as_str().is_some_and(|u| u.starts_with("http")) => {
                        this.notice = None;
                        return cx.open_url(v.as_str().unwrap_or_default());
                    }
                    Ok(_) => this.notice = Some("No link for this chapter".into()),
                    Err(e) => this.notice = Some(format!("Couldn't open in browser: {e}").into()),
                }
                this.show_chrome(Duration::from_secs(5), cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Queues up to `ahead` upcoming unread chapters that aren't already on disk.
    fn queue_ahead(&self, ahead: usize, cx: &mut Context<Self>) {
        let read_flags = self
            .store
            .read(cx)
            .get(
                &self.source.id,
                self.manga["url"].as_str().unwrap_or_default(),
            )
            .map(|s| s.read_flags(&self.chapters))
            .unwrap_or_default();
        let (source, manga, chapters, current) = (
            self.source.clone(),
            self.manga.clone(),
            self.chapters.clone(),
            self.chapter,
        );
        let title = self
            .store
            .read(cx)
            .get(&source.id, manga["url"].as_str().unwrap_or_default())
            .map(|s| s.download_title().to_string())
            .unwrap_or_else(|| manga["title"].as_str().unwrap_or_default().to_string());
        cx.spawn(async move |_, cx| {
            let (s, t) = (source.clone(), title.clone());
            let have = cx
                .background_executor()
                .spawn(async move { crate::downloads::downloaded(&s, &t) })
                .await;
            let jobs: Vec<crate::downloads::Job> =
                ahead_chapters(&chapters, current, ahead, &read_flags, &have)
                    .into_iter()
                    .map(|chapter| crate::downloads::Job {
                        source: source.clone(),
                        title: title.clone(),
                        manga: manga.clone(),
                        chapter,
                    })
                    .collect();
            if !jobs.is_empty() {
                cx.update(|cx| crate::downloads::get(cx).update(cx, |d, cx| d.enqueue(jobs, cx)));
            }
        })
        .detach();
    }

    fn next_chapter(&mut self, cx: &mut Context<Self>) {
        if let Some(next) = self.next_skippable(self.chapter, -1, cx) {
            self.open_chapter(next, 0, cx);
        } else {
            self.status = "You're on the latest chapter".into();
            cx.notify();
        }
    }

    /// The chapter number used for duplicate detection, or -1 when unknown.
    fn chapter_number(&self, i: usize) -> f64 {
        self.chapters[i]["chapterNumber"].as_f64().unwrap_or(-1.0)
    }

    /// Whether advancing should step over chapter `i`, per the skip settings.
    fn skip_this(&self, i: usize, cx: &Context<Self>) -> bool {
        let prefs = self.store.read(cx).prefs();
        if !prefs.skip_read && !prefs.skip_filtered && !prefs.skip_dupe {
            return false;
        }
        if prefs.skip_read || prefs.skip_filtered {
            let series = self.store.read(cx).get(
                &self.source.id,
                self.manga["url"].as_str().unwrap_or_default(),
            );
            if prefs.skip_read
                && series.is_some_and(|s| {
                    s.read_flags(&self.chapters)
                        .get(i)
                        .copied()
                        .unwrap_or(false)
                })
            {
                return true;
            }
            if prefs.skip_filtered
                && series.is_some_and(|s| {
                    if s.scanlators_chosen {
                        let group = crate::store::scanlator(&self.chapters[i]);
                        s.hidden_scanlators.iter().any(|h| h == group)
                    } else {
                        let url = self.chapters[i]["url"].as_str().unwrap_or_default();
                        !s.visible().iter().any(|c| c["url"].as_str() == Some(url))
                    }
                })
            {
                return true;
            }
        }
        if prefs.skip_dupe {
            let n = self.chapter_number(i);
            if n >= 0.0 && i + 1 < self.chapters.len() && self.chapter_number(i + 1) == n {
                return true;
            }
        }
        false
    }

    /// The chapter to open stepping `dir` (+1 older, -1 newer), past chapters the skip settings hide.
    fn next_skippable(&self, mut i: usize, dir: isize, cx: &Context<Self>) -> Option<usize> {
        loop {
            let n = i.checked_add_signed(dir)?;
            if n >= self.chapters.len() {
                return None;
            }
            i = n;
            if !self.skip_this(i, cx) {
                return Some(i);
            }
        }
    }

    /// Shows a brief floating toast banner in the reader, automatically hiding after 3 seconds.
    fn show_toast(&mut self, msg: impl Into<gpui::SharedString>, cx: &mut Context<Self>) {
        self.toast = Some(msg.into());
        self.toast_gen = self.toast_gen.wrapping_add(1);
        let stamp = self.toast_gen;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let _ = this.update(cx, |this, cx| {
                if this.toast_gen == stamp {
                    this.toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Reads the image bytes at page `index`, from a local file or the page cache.
    fn page_bytes_at(&self, index: usize) -> Result<Vec<u8>, String> {
        let Some(page) = self.pages.get(index) else {
            return Err("No page loaded".into());
        };
        if let Some(path) = page["local"].as_str() {
            return std::fs::read(path).map_err(|e| e.to_string());
        }
        crate::page_cache::get(&page.to_string())
            .ok_or_else(|| "The page isn't loaded yet".to_string())
    }

    fn action_payload(
        &self,
        target: PageActionTarget,
        cx: &Context<Self>,
    ) -> Result<(Vec<u8>, Option<Vec<u8>>, usize, Option<usize>), String> {
        match target {
            PageActionTarget::Spread if self.showing_pair(cx) => {
                let invert_double = self.store.read(cx).prefs().invert_double_pages;
                let (left_ix, right_ix) = spread_side_indices(self.page, self.rtl, invert_double);
                let left = self.page_bytes_at(left_ix)?;
                let right = self.page_bytes_at(right_ix)?;
                Ok((left, Some(right), self.page + 1, Some(self.page + 2)))
            }
            PageActionTarget::Page(ix) => Ok((self.page_bytes_at(ix)?, None, ix + 1, None)),
            PageActionTarget::Spread => {
                Ok((self.page_bytes_at(self.page)?, None, self.page + 1, None))
            }
        }
    }

    fn set_cover(&mut self, page_ix: usize, cx: &mut Context<Self>) {
        let url = crate::covers::cover_url_for(&self.source.id, &self.manga).unwrap_or_default();
        let msg = match self
            .page_bytes_at(page_ix)
            .and_then(|bytes| crate::covers::set_cover(&url, &bytes))
        {
            Ok(()) => "Cover set".to_string(),
            Err(e) => e,
        };
        self.page_menu = None;
        self.show_toast(msg, cx);
    }

    fn save_page(&mut self, target: PageActionTarget, cx: &mut Context<Self>) {
        self.page_menu = None;
        let series_title = self.manga["title"].as_str().unwrap_or("Series").to_string();
        let folder_per_manga = self.store.read(cx).prefs().folder_per_manga;
        let (left_bytes, right_bytes, _, _) = match self.action_payload(target, cx) {
            Ok(payload) => payload,
            Err(e) => {
                self.show_toast(e, cx);
                return;
            }
        };
        let dir = export_target_dir(
            &crate::data_dir().join("saved"),
            &series_title,
            folder_per_manga,
        );
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                    let (bytes, ext) = match right_bytes {
                        Some(right) => (combine_spread_bytes(&left_bytes, &right)?, "png"),
                        None => {
                            let ext = image_ext(&left_bytes);
                            (left_bytes, ext)
                        }
                    };
                    let path = dir.join(format!("{}.{}", crate::store::now_ms(), ext));
                    std::fs::write(&path, &bytes).map_err(|e| e.to_string())?;
                    Ok::<String, String>(path.display().to_string())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let msg = match result {
                    Ok(path) => format!("Saved {path}"),
                    Err(e) => e,
                };
                this.show_toast(msg, cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn export_page(&mut self, target: PageActionTarget, cx: &mut Context<Self>) {
        self.page_menu = None;
        let series_title = self.manga["title"].as_str().unwrap_or("Series").to_string();
        let chapter_name = self
            .chapters
            .get(self.chapter)
            .and_then(|c| c["name"].as_str())
            .unwrap_or("Chapter")
            .to_string();
        let (folder_per_manga, export_dir) = {
            let p = self.store.read(cx).prefs();
            (p.folder_per_manga, p.export_dir.clone())
        };
        let (left_bytes, right_bytes, first_page, second_page) =
            match self.action_payload(target, cx) {
                Ok(payload) => payload,
                Err(e) => {
                    self.show_toast(e, cx);
                    return;
                }
            };
        let base_dir = crate::store::resolve_export_dir(&export_dir);
        let dir = export_target_dir(&base_dir, &series_title, folder_per_manga);
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    std::fs::create_dir_all(&dir).map_err(|e| format!("Export failed: {e}"))?;
                    let (bytes, second_page, ext) = match right_bytes {
                        Some(right) => (
                            combine_spread_bytes(&left_bytes, &right)?,
                            second_page,
                            "png",
                        ),
                        None => {
                            let ext = image_ext(&left_bytes);
                            (left_bytes, None, ext)
                        }
                    };
                    let filename =
                        export_filename(&series_title, &chapter_name, first_page, second_page, ext);
                    let path = unique_export_path(&dir, &filename);
                    std::fs::write(&path, &bytes).map_err(|e| format!("Export failed: {e}"))?;
                    Ok::<String, String>(path.display().to_string())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let msg = match result {
                    Ok(path) => format!("Exported {path}"),
                    Err(e) => e,
                };
                this.show_toast(msg, cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn page_actions_menu(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) -> AnyElement {
        let has_spread = self.showing_pair(cx);
        let invert_double = self.store.read(cx).prefs().invert_double_pages;
        let cur_ix = self.page;
        let (left_ix, right_ix) = spread_side_indices(cur_ix, self.rtl, invert_double);
        let item = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .px(crate::u(12.))
                .py(crate::u(8.))
                .rounded(crate::u(7.))
                .text_size(crate::u(13.))
                .cursor_pointer()
                .text_color(rgb(crate::theme().body))
                .hover(|s| {
                    s.bg(rgb(crate::theme().surface_container_highest))
                        .text_color(rgb(crate::theme().on_surface))
                })
                .child(label)
        };
        let sep = || {
            div()
                .my(crate::u(4.))
                .h(gpui::px(1.))
                .bg(rgb(crate::theme().outline_variant))
        };
        let mut menu = div()
            .id("page-actions-menu")
            .occlude()
            .w(crate::u(if has_spread { 215. } else { 185. }))
            .p(crate::u(5.))
            .rounded(crate::u(10.))
            .border_1()
            .border_color(rgb(crate::theme().outline))
            .bg(rgb(crate::theme().surface_container_high))
            .shadow_lg();
        if has_spread {
            menu = menu
                .child(
                    item("set-cover-left", "Set left page as cover")
                        .on_click(cx.listener(move |this, _, _, cx| this.set_cover(left_ix, cx))),
                )
                .child(
                    item("set-cover-right", "Set right page as cover")
                        .on_click(cx.listener(move |this, _, _, cx| this.set_cover(right_ix, cx))),
                )
                .child(sep())
                .child(
                    item("save-page-left", "Save left page").on_click(cx.listener(
                        move |this, _, _, cx| this.save_page(PageActionTarget::Page(left_ix), cx),
                    )),
                )
                .child(
                    item("save-page-right", "Save right page").on_click(cx.listener(
                        move |this, _, _, cx| this.save_page(PageActionTarget::Page(right_ix), cx),
                    )),
                )
                .child(item("save-spread", "Save spread").on_click(
                    cx.listener(|this, _, _, cx| this.save_page(PageActionTarget::Spread, cx)),
                ))
                .child(sep())
                .child(
                    item("export-page-left", "Export left page").on_click(cx.listener(
                        move |this, _, _, cx| this.export_page(PageActionTarget::Page(left_ix), cx),
                    )),
                )
                .child(
                    item("export-page-right", "Export right page").on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.export_page(PageActionTarget::Page(right_ix), cx)
                        },
                    )),
                )
                .child(item("export-spread", "Export spread").on_click(
                    cx.listener(|this, _, _, cx| this.export_page(PageActionTarget::Spread, cx)),
                ));
        } else {
            menu = menu
                .child(
                    item("set-cover", "Set as cover")
                        .on_click(cx.listener(move |this, _, _, cx| this.set_cover(cur_ix, cx))),
                )
                .child(item("save-page", "Save page").on_click(cx.listener(
                    move |this, _, _, cx| this.save_page(PageActionTarget::Page(cur_ix), cx),
                )))
                .child(item("export-page", "Export page").on_click(cx.listener(
                    move |this, _, _, cx| this.export_page(PageActionTarget::Page(cur_ix), cx),
                )));
        }
        menu = menu
            .when(
                self.source.installed && self.source.id != crate::local::ID,
                |d| {
                    d.when(has_spread, |d| d.child(sep())).child(
                        item("open-browser", "Open in browser").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.page_menu = None;
                                this.open_in_browser(cx);
                            },
                        )),
                    )
                },
            )
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.page_menu = None;
                cx.notify();
            }));
        gpui::deferred(
            gpui::anchored()
                .position(at)
                .snap_to_window_with_margin(crate::u(8.))
                .child(menu),
        )
        .with_priority(2)
        .into_any_element()
    }

    fn long_press_layer(&self, cx: &mut Context<Self>) -> AnyElement {
        crate::long_press_target(cx.listener(|this, ev: &gpui::LongPressEvent, _, cx| {
            if !this.settings_open
                && !this.chapter_menu
                && this.tap_editor.is_none()
                && this.store.read(cx).prefs().long_tap_menu
            {
                this.page_menu = Some(ev.start_position);
                cx.notify();
            }
        }))
        .into_any_element()
    }

    fn maybe_trigger_flash(&mut self, cx: &mut Context<Self>) {
        let (enabled, duration_ms, interval, color) = {
            let p = self.store.read(cx).prefs();
            (
                p.flash_on_page_change,
                p.flash_duration_ms,
                p.flash_interval,
                p.flash_color,
            )
        };
        if !enabled {
            return;
        }
        self.flash_turns = self.flash_turns.wrapping_add(1);
        if !should_flash(self.flash_turns, interval) {
            return;
        }
        let steps = flash_steps(color, duration_ms);
        let Some(&(first_color, _)) = steps.first() else {
            return;
        };
        self.flash_gen = self.flash_gen.wrapping_add(1);
        let stamp = self.flash_gen;
        self.flash_overlay = Some(first_color);
        cx.spawn(async move |this, cx| {
            for (idx, &(_, ms)) in steps.iter().enumerate() {
                cx.background_executor()
                    .timer(Duration::from_millis(ms))
                    .await;
                let next_color = steps.get(idx + 1).map(|s| s.0);
                let keep_going = this
                    .update(cx, |this, cx| {
                        if this.flash_gen != stamp {
                            return false;
                        }
                        this.flash_overlay = next_color;
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }

    fn window(&self, cx: &Context<Self>) -> (usize, usize) {
        let ahead = self.store.read(cx).prefs().preload_size_clamped() as usize;
        let behind = if self.mode == Mode::Paged && !self.double_page {
            1
        } else {
            2
        };
        (behind, ahead)
    }

    fn page_size(&self, i: usize, cx: &Context<Self>) -> Option<(u32, u32)> {
        if i >= self.pages.len() {
            return None;
        }
        self.cache.read(cx).size_of(&self.key(i))
    }

    /// The first and last page worth holding.
    fn nearby(&self, cx: &Context<Self>) -> (usize, usize) {
        let (behind, ahead) = self.window(cx);
        (
            self.page.saturating_sub(behind),
            (self.page + ahead).min(self.pages.len().saturating_sub(1)),
        )
    }

    /// The page that comes on screen next.
    fn next_up(&self) -> usize {
        if self.mode == Mode::Vertical && self.track.above && self.page > 0 {
            self.page - 1
        } else {
            self.page + 1
        }
    }

    /// The most pixels a page is decoded to.
    fn decode_size(&self, cx: &Context<Self>) -> (f32, f32) {
        let scale = self.scale * self.decoded_zoom;
        match self.mode {
            Mode::Paged => (
                f32::from(self.viewport.width) * scale,
                f32::from(self.viewport.height) * scale,
            ),
            Mode::Vertical => (self.column_width(cx) * scale, f32::INFINITY),
        }
    }

    /// Bytes a page takes once decoded, if its size is known.
    fn decoded_bytes(&self, i: usize, cx: &Context<Self>) -> Option<usize> {
        let &(w, h) = self.sizes.get(&self.key(i))?;
        let (w, h, (most_w, most_h)) = (w as f32, h as f32, self.decode_size(cx));
        let scale = (most_w / w.max(1.)).min(most_h / h.max(1.)).min(1.);
        Some((w * h * scale * scale * 4.) as usize)
    }

    /// Whether a page fits beside the ones held or loading.
    fn fits(&self, i: usize, cx: &Context<Self>) -> bool {
        let cache = self.cache.read(cx);
        let (lo, hi) = self.nearby(cx);
        let mut sizes: Vec<Option<usize>> = (lo..=hi)
            .filter(|n| *n != i)
            .filter_map(|n| {
                let held = cache.bytes_of(&self.key(n));
                if self.inflight.contains(&n) {
                    Some(self.decoded_bytes(n, cx).max(held))
                } else {
                    held.map(Some)
                }
            })
            .collect();
        sizes.push(self.decoded_bytes(i, cx));
        all_fit(&sizes, cache.budget())
    }

    /// A page's height next to its width.
    fn ratio(&self, i: usize) -> f32 {
        self.sizes
            .get(&self.key(i))
            .map_or(PAGE_RATIO, |&(w, h)| h as f32 / w.max(1) as f32)
    }

    /// Where `part` of the way down a page is, in px
    fn landing(&self, i: usize, part: f32, cx: &Context<Self>) -> f32 {
        let seg = self.segment(i);
        let tall = self.ratio(i) * self.column_width(cx) * self.zoom;
        // The last page stops with its end in view
        let most = if i + 1 == seg.start + seg.len {
            (tall - f32::from(self.viewport.height)).max(0.)
        } else {
            tall
        };
        (part * tall).clamp(0., most)
    }

    /// Holds the view still when the top page grows.
    fn track_strip(&mut self, cx: &Context<Self>) {
        let col = self.column_width(cx) * self.zoom;
        if self.track.col != col {
            self.track.col = col;
            return;
        }
        let at = self.strip.logical_scroll_top();
        self.track.follow(
            at.item_ix,
            f32::from(at.offset_in_item) / col,
            f32::from(self.viewport.height) / 4. / col,
        );
        let ratio = self.ratio(at.item_ix);
        if self
            .track
            .laid
            .get(&at.item_ix)
            .is_none_or(|laid| *laid == ratio)
        {
            return;
        }
        let offset = match self.track.landed {
            Some(part) => self.landing(at.item_ix, part, cx) / col,
            None => (self.track.offset + self.track.hold(ratio)).max(0.),
        };
        if offset != self.track.offset {
            self.track.offset = offset;
            self.strip.scroll_to(ListOffset {
                item_ix: at.item_ix,
                offset_in_item: px(offset * col),
            });
        }
    }

    fn set_size(&mut self, i: usize, size: (u32, u32), cx: &mut Context<Self>) {
        if self.sizes.insert(self.key(i), size) != Some(size) && self.mode == Mode::Vertical {
            self.strip.remeasure_items(i..i + 1);
            cx.notify();
        }
    }

    /// Whether `page` is paired side by side with `page + 1`.
    fn showing_pair_at(&self, page: usize, cx: &Context<Self>) -> bool {
        self.mode == Mode::Paged
            && self.double_page
            && page + 1 < self.pages.len()
            && can_pair(self.page_size(page, cx), self.page_size(page + 1, cx))
    }

    /// Whether `self.page` is paired side by side with `self.page + 1`.
    fn showing_pair(&self, cx: &Context<Self>) -> bool {
        self.showing_pair_at(self.page, cx)
    }

    fn last_visible(&self, cx: &Context<Self>) -> usize {
        if self.showing_pair(cx) {
            self.page + 1
        } else {
            self.page
        }
    }

    /// Whether the page shown is one the series bookmarked.
    fn page_bookmarked(&self, cx: &Context<Self>) -> bool {
        let seg = self.segment(self.page);
        let Some(url) = self
            .chapters
            .get(seg.chapter)
            .and_then(|c| c["url"].as_str())
        else {
            return false;
        };
        self.store
            .read(cx)
            .get(
                &self.source.id,
                self.manga["url"].as_str().unwrap_or_default(),
            )
            .is_some_and(|s| {
                s.page_bookmark(url, self.page.saturating_sub(seg.start))
                    .is_some()
            })
    }

    fn step_single(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        self.start_reading(cx);
        if self.pages.is_empty() {
            return;
        }
        self.turn_slide = 0.;
        self.turn_transition = None;
        let next = self.page as isize + delta;
        if next < 0 {
            if let Some(n) = self.next_skippable(self.chapter, 1, cx) {
                self.open_chapter(n, usize::MAX, cx);
            }
        } else if next as usize >= self.pages.len() {
            self.next_chapter(cx);
        } else {
            self.page = next as usize;
            self.status = "Loading page…".into();
            self.sync(Some(window), cx);
            cx.notify();
        }
    }

    /// Whether page `i` would be shown as a split wide spread.
    fn splits_at(&self, i: usize, cx: &Context<Self>) -> bool {
        self.mode == Mode::Paged
            && self.store.read(cx).prefs().split_wide_pages
            && self.page_size(i, cx).is_some_and(is_wide)
            && !(self.double_page && self.showing_pair_at(i, cx))
    }

    /// Whether page `i` would be shown as a split wide spread.
    fn splits(&self, i: usize, cx: &Context<Self>) -> bool {
        self.splits_at(i, cx)
    }

    /// Returns the in-chapter slot reached by turning `delta` (`+1` next, `-1` previous).
    fn adjacent_slot(&self, delta: isize, cx: &Context<Self>) -> Option<PageSlot> {
        let (prev_size, prev2_size, splits_prev) = if delta < 0 && self.page > 0 {
            (
                self.page_size(self.page - 1, cx),
                self.page.checked_sub(2).and_then(|i| self.page_size(i, cx)),
                self.splits_at(self.page - 1, cx),
            )
        } else {
            (None, None, false)
        };
        step_slot(
            self.page,
            self.split_second,
            delta,
            self.pages.len(),
            self.double_page,
            self.splits_at(self.page, cx),
            self.showing_pair(cx),
            prev_size,
            prev2_size,
            splits_prev,
        )
    }

    fn swipe_gap(&self) -> f32 {
        self.page_gap as f32
    }

    fn current_item(&self) -> PagedItem {
        match self.chapter_transition {
            Some(ChapterTransitionEdge::Prev) => PagedItem::PrevTransition,
            Some(ChapterTransitionEdge::Next) => PagedItem::NextTransition,
            None => PagedItem::Page(PageSlot {
                page: self.page,
                split_second: self.split_second,
            }),
        }
    }

    fn transition_target_and_gap(
        &self,
        edge: ChapterTransitionEdge,
        cx: &Context<Self>,
    ) -> (Option<usize>, usize) {
        match edge {
            ChapterTransitionEdge::Prev => {
                let target = self.next_skippable(self.chapter, 1, cx);
                let gap = target.map_or(0, |t| {
                    calculate_chapter_gap(self.chapter_number(self.chapter), self.chapter_number(t))
                });
                (target, gap)
            }
            ChapterTransitionEdge::Next => {
                let target = self.next_skippable(self.chapter, -1, cx);
                let gap = target.map_or(0, |t| {
                    calculate_chapter_gap(self.chapter_number(t), self.chapter_number(self.chapter))
                });
                (target, gap)
            }
        }
    }

    fn has_transition_card(&self, edge: ChapterTransitionEdge, cx: &Context<Self>) -> bool {
        let always = self.store.read(cx).prefs().show_chapter_transition;
        let (target, gap) = self.transition_target_and_gap(edge, cx);
        should_show_transition_card(always, target.is_some(), gap)
    }

    fn adjacent_item(&self, delta: isize, cx: &Context<Self>) -> Option<PagedItem> {
        if self.mode != Mode::Paged || self.pages.is_empty() || delta == 0 {
            return None;
        }
        let next_in_chapter = if self.chapter_transition.is_none() {
            self.adjacent_slot(delta, cx)
        } else {
            None
        };
        match step_paged_item(
            self.current_item(),
            PageSlot {
                page: self.page,
                split_second: self.split_second,
            },
            delta,
            next_in_chapter,
            self.has_transition_card(ChapterTransitionEdge::Prev, cx),
            self.has_transition_card(ChapterTransitionEdge::Next, cx),
        ) {
            PagedStep::Item(item) => Some(item),
            _ => None,
        }
    }

    fn slot_width(&self, slot: PageSlot, zoom: f32, cx: &Context<Self>) -> Option<f32> {
        if slot.page >= self.pages.len() {
            return None;
        }
        if self.showing_pair_at(slot.page, cx) {
            let first = self.page_size(slot.page, cx)?;
            let second = self.page_size(slot.page + 1, cx)?;
            let ltr = spread_is_ltr(self.rtl, self.store.read(cx).prefs().invert_double_pages);
            let (left, right) = if ltr {
                (first, second)
            } else {
                (second, first)
            };
            let gap = self.page_gap as f32;
            let (lw, rw, _) = fit_pair(left, right, gap, self.viewport);
            return Some((lw + rw + gap) * zoom);
        }
        let (w, h) = self.page_size(slot.page, cx)?;
        let image_scale = self.store.read(cx).prefs().image_scale;
        if self.splits_at(slot.page, cx) {
            let half = (w / 2).max(1);
            Some(scaled_page_width((half, h), self.viewport, image_scale, self.scale) * zoom)
        } else {
            Some(scaled_page_width((w, h), self.viewport, image_scale, self.scale) * zoom)
        }
    }

    fn item_width(&self, item: PagedItem, zoom: f32, cx: &Context<Self>) -> Option<f32> {
        match item {
            PagedItem::Page(slot) => self.slot_width(slot, zoom, cx),
            PagedItem::PrevTransition | PagedItem::NextTransition => {
                Some(f32::from(self.viewport.width).min(460.))
            }
        }
    }

    fn item_stride(&self, a: PagedItem, b: PagedItem, cx: &Context<Self>) -> f32 {
        let vw = f32::from(self.viewport.width);
        let wa = self.item_width(a, self.zoom, cx);
        let wb = self.item_width(b, self.zoom, cx);
        let fallback = (vw * 0.6).max(1.);
        let wa = wa.or(wb).unwrap_or(fallback);
        let wb = wb.unwrap_or(wa);
        transition_stride(vw, wa, wb, self.swipe_gap())
    }

    fn start_spring_back(&mut self, cx: &Context<Self>) {
        if self.swipe_x.abs() < 0.5 {
            return;
        }
        self.turn_slide = self.swipe_x;
        self.turn_slide_at = Instant::now();
        self.turn_transition =
            swipe_companion(self.swipe_x, self.forward()).and_then(|(side, delta)| {
                self.adjacent_item(delta, cx)
                    .map(|companion| SlideTransition { companion, side })
            });
    }

    /// Turns page `delta` and slides horizontally when `page_transitions` is enabled.
    fn turn(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let (page_transitions, nav_to_pan) = {
            let p = self.store.read(cx).prefs();
            (p.page_transitions, p.navigate_to_pan)
        };
        if self.mode == Mode::Paged
            && self.zoom > 1.01
            && self.chapter_transition.is_none()
            && nav_to_pan
            && let Some(cur_w) = self.item_width(self.current_item(), self.zoom, cx)
            && let Some(next_pan) = navigate_pan_step(
                self.pan.x,
                cur_w,
                f32::from(self.viewport.width),
                delta * self.forward(),
            )
        {
            self.pan.x = next_pan;
            cx.notify();
            return;
        }
        if self.mode == Mode::Paged && page_transitions {
            self.go_with_slide_from(delta, 0., window, cx);
        } else {
            self.go(delta, window, cx);
        }
    }

    /// Turns page `delta` and smoothly slides from `drag_x` to center while keeping the outgoing item visible.
    fn go_with_slide_from(
        &mut self,
        delta: isize,
        drag_x: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = self.current_item();
        let before_chapter = self.chapter;
        let before_w = self.item_width(before, self.zoom, cx);
        self.go(delta, window, cx);
        let after = self.current_item();
        if self.chapter == before_chapter && after != before {
            let vw = f32::from(self.viewport.width);
            let after_w = self.item_width(after, self.zoom, cx);
            let fallback = (vw * 0.6).max(1.);
            let wa = after_w.or(before_w).unwrap_or(fallback);
            let wb = before_w.unwrap_or(wa);
            let stride = transition_stride(vw, wa, wb, self.swipe_gap());
            let rem = turn_slide_from_drag(drag_x, delta, self.forward(), stride);
            if rem.abs() >= 0.5 {
                self.turn_slide = rem;
                self.turn_slide_at = Instant::now();
                self.turn_transition = Some(SlideTransition {
                    companion: before,
                    side: turn_companion_side(delta, self.forward()),
                });
            } else {
                self.turn_slide = 0.;
                self.turn_transition = None;
            }
            cx.notify();
        }
    }

    fn go(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        self.start_reading(cx);
        self.turn_slide = 0.;
        self.turn_transition = None;
        if self.pages.is_empty() || delta == 0 {
            return;
        }
        if self.mode == Mode::Paged {
            let cur_slot = PageSlot {
                page: self.page,
                split_second: self.split_second,
            };
            let next_in_chapter = if self.chapter_transition.is_none() {
                self.adjacent_slot(delta, cx)
            } else {
                None
            };
            match step_paged_item(
                self.current_item(),
                cur_slot,
                delta,
                next_in_chapter,
                self.has_transition_card(ChapterTransitionEdge::Prev, cx),
                self.has_transition_card(ChapterTransitionEdge::Next, cx),
            ) {
                PagedStep::Item(PagedItem::PrevTransition) => {
                    self.chapter_transition = Some(ChapterTransitionEdge::Prev);
                    if self.next_skippable(self.chapter, 1, cx).is_none() {
                        self.show_chrome(Duration::from_secs(5), cx);
                    }
                    cx.notify();
                    return;
                }
                PagedStep::Item(PagedItem::NextTransition) => {
                    self.chapter_transition = Some(ChapterTransitionEdge::Next);
                    if self.next_skippable(self.chapter, -1, cx).is_none() {
                        self.show_chrome(Duration::from_secs(5), cx);
                    }
                    cx.notify();
                    return;
                }
                PagedStep::Item(PagedItem::Page(slot)) if self.chapter_transition.is_some() => {
                    self.chapter_transition = None;
                    self.page = slot.page;
                    self.split_second = slot.split_second;
                    self.sync(Some(window), cx);
                    cx.notify();
                    return;
                }
                PagedStep::OpenPrevChapter => {
                    if let Some(n) = self.next_skippable(self.chapter, 1, cx) {
                        self.chapter_transition = None;
                        self.open_chapter(n, usize::MAX, cx);
                    }
                    return;
                }
                PagedStep::OpenNextChapter => {
                    if let Some(n) = self.next_skippable(self.chapter, -1, cx) {
                        self.chapter_transition = None;
                        self.open_chapter(n, 0, cx);
                    }
                    return;
                }
                PagedStep::Stay => return,
                PagedStep::Item(PagedItem::Page(_)) => {}
            }
        }
        if self.splits(self.page, cx) {
            if delta > 0 && !self.split_second {
                self.split_second = true;
                cx.notify();
                return;
            }
            if delta < 0 && self.split_second {
                self.split_second = false;
                cx.notify();
                return;
            }
        }
        let (chapter, before) = (self.chapter, self.page);
        self.go_pages(delta, window, cx);
        self.split_second = delta < 0
            && self.chapter == chapter
            && self.page + 1 == before
            && self.splits(self.page, cx);
    }

    fn go_pages(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        if self.pages.is_empty() {
            return;
        }
        if self.mode != Mode::Paged || !self.double_page {
            self.step_single(delta, window, cx);
            return;
        }
        if delta > 0 {
            let step = if self.showing_pair(cx) { 2 } else { 1 };
            let next = self.page + step;
            if next >= self.pages.len() {
                self.next_chapter(cx);
            } else {
                self.page = next;
                self.status = "Loading page…".into();
                self.sync(Some(window), cx);
                cx.notify();
            }
        } else if delta < 0 {
            if self.page == 0 {
                if let Some(n) = self.next_skippable(self.chapter, 1, cx) {
                    self.open_chapter(n, usize::MAX, cx);
                }
            } else {
                let prev = self.page_size(self.page - 1, cx);
                let prev2 = self.page.checked_sub(2).and_then(|i| self.page_size(i, cx));
                self.page = double_step_back(self.page, prev, prev2);
                self.status = "Loading page…".into();
                self.sync(Some(window), cx);
                cx.notify();
            }
        }
    }

    /// Decodes the loaded pages again, e.g. after a setting that changes how they're processed.
    fn reload_pages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pages.is_empty() {
            return;
        }
        self.release_all(Some(window), cx);
        self.inflight.clear();
        self.loading.clear();
        self.generation += 1;
        self.split_second = false;
        self.chapter_transition = None;
        self.sync(Some(window), cx);
    }

    fn sync_pixel_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cur = self.store.read(cx).prefs().reader_filter;
        if pixel_filter_key(cur) != pixel_filter_key(self.applied_filter) {
            self.applied_filter = cur;
            self.reload_pages(window, cx);
        }
    }

    fn set_page_layout(
        &mut self,
        layout: crate::store::PageLayout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.store.update(cx, |s, cx| {
            s.edit_prefs(cx, |p| {
                p.page_layout = layout;
                p.double_page = matches!(layout, crate::store::PageLayout::Double);
            })
        });
        let double = effective_double_page(
            layout,
            f32::from(self.viewport.width),
            f32::from(self.viewport.height),
        );
        if self.double_page == double {
            cx.notify();
            return;
        }
        self.double_page = double;
        self.chapter_transition = None;
        self.swipe_x = 0.;
        self.swiping = false;
        self.turn_slide = 0.;
        self.turn_transition = None;
        self.sync(Some(window), cx);
        cx.notify();
    }

    fn set_double_page(&mut self, double: bool, window: &mut Window, cx: &mut Context<Self>) {
        let layout = if double {
            crate::store::PageLayout::Double
        } else {
            crate::store::PageLayout::Single
        };
        self.set_page_layout(layout, window, cx);
    }

    fn set_page_gap(&mut self, gap: u32, cx: &mut Context<Self>) {
        if self.page_gap == gap {
            return;
        }
        self.page_gap = gap;
        self.store
            .update(cx, |s, cx| s.edit_prefs(cx, |p| p.page_gap = gap));
        if self.mode == Mode::Vertical {
            self.strip.remeasure();
        }
        self.chrome = true;
        self.chrome_until = self
            .chrome_until
            .max(Instant::now() + Duration::from_secs(2));
        self.schedule_hide(cx);
    }

    fn cycle_page_gap(&mut self, cx: &mut Context<Self>) {
        self.set_page_gap(next_page_gap(self.page_gap), cx);
    }

    /// Which way the right arrow and the right side of the page turn.
    fn forward(&self) -> isize {
        if self.rtl { -1 } else { 1 }
    }

    /// Paged, left to right or right to left for this series.
    fn set_direction(&mut self, rtl: bool, window: &mut Window, cx: &mut Context<Self>) {
        let mode = if rtl {
            crate::store::SeriesReadingMode::Rtl
        } else {
            crate::store::SeriesReadingMode::Ltr
        };
        self.set_series_reading_mode(mode, window, cx);
    }

    fn toggle_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next = if self.mode == Mode::Paged {
            crate::store::SeriesReadingMode::Vertical
        } else if self.rtl {
            crate::store::SeriesReadingMode::Rtl
        } else {
            crate::store::SeriesReadingMode::Ltr
        };
        self.set_series_reading_mode(next, window, cx);
    }

    fn apply_mode_switch(
        &mut self,
        new_mode: Mode,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        self.release_all(window, cx);
        self.mode = new_mode;
        self.chapter_transition = None;
        self.stale.clear();
        self.inflight.clear();
        self.loading.clear();
        self.generation += 1;
        self.glide = 0.;
        self.swipe_x = 0.;
        self.swiping = false;
        self.turn_slide = 0.;
        self.turn_transition = None;
        self.wheel_accum = 0.;
        self.pinch_pos = None;
        self.track = Track::default();
        if self.zoom < self.min_zoom(cx) {
            self.zoom = self.min_zoom(cx);
            self.pan = point(0., 0.);
        }
        if !self.pages.is_empty() {
            self.strip.reset(self.pages.len() + 1);
            self.strip.scroll_to(ListOffset {
                item_ix: self.page,
                offset_in_item: px(0.),
            });
        }
        self.sync(None, cx);
        cx.notify();
    }

    fn set_series_reading_mode(
        &mut self,
        override_mode: crate::store::SeriesReadingMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.series_mode = override_mode;
        let (source, manga) = (self.source.clone(), self.manga.clone());
        self.store.update(cx, |store, cx| {
            store.update(&source.id, &source.name, &manga, cx, |s| {
                s.reading_mode = override_mode;
            })
        });
        let prefs = self.store.read(cx).prefs();
        let (resolved_mode, new_rtl) = resolve_reading_mode(override_mode, prefs);
        let genres = extract_manga_genres(&self.manga);
        self.webtoon_verdict =
            if override_mode == crate::store::SeriesReadingMode::Default && prefs.detect_webtoons {
                webtoon_verdict_from_metadata(&genres, &self.source.name)
            } else {
                WebtoonVerdict::NotWebtoon
            };
        let new_mode = if self.webtoon_verdict == WebtoonVerdict::Webtoon {
            Mode::Vertical
        } else {
            resolved_mode
        };
        if new_mode == Mode::Vertical && self.webtoon_verdict == WebtoonVerdict::Undecided {
            self.webtoon_verdict = WebtoonVerdict::Webtoon;
        }
        self.rtl = new_rtl;
        if self.mode != new_mode {
            self.apply_mode_switch(new_mode, Some(window), cx);
        } else {
            cx.notify();
        }
    }

    fn sync(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        let len = self.pages.len();
        if len == 0 {
            return;
        }
        self.save_progress(cx);
        let (lo, hi) = self.nearby(cx);
        let outside: Vec<String> = (0..len)
            .filter(|i| *i < lo || *i > hi)
            .map(|i| self.key(i))
            .collect();
        let released: Vec<_> = self.cache.update(cx, |c, _| {
            outside
                .iter()
                .filter_map(|k| c.remove(k))
                .flat_map(|p| p.to_vec())
                .collect()
        });
        drop_images(cx, window, released);

        self.failed.clear();
        self.fetched.clear();
        self.retried.clear();
        self.load_next(cx);
    }

    /// Fills the download slots, current page first.
    fn load_next(&mut self, cx: &mut Context<Self>) {
        if self.pages.is_empty() {
            return;
        }
        let (lo, hi) = self.nearby(cx);
        while self.inflight.len() < PARALLEL {
            // Only the page on screen is fetched twice, so pages pushing each other out can't loop forever
            let skip = |i: usize| {
                self.failed.contains(&i)
                    || self.inflight.contains(&i)
                    || (i != self.page && self.fetched.contains(&i))
            };
            let missing =
                |i: usize| self.stale.contains(&i) || !self.cache.read(cx).contains(&self.key(i));
            let Some(i) = next_fetch(
                self.page,
                self.next_up(),
                lo..=hi,
                |i| !skip(i) && missing(i),
                |i| self.fits(i, cx),
            ) else {
                break;
            };
            self.inflight.insert(i);
            self.fetched.insert(i);
            self.fetch_page(i, cx);
        }
    }

    /// Saving the position also puts the series in History.
    fn save_progress(&mut self, cx: &mut Context<Self>) {
        if self.peek.is_some()
            || self
                .store
                .read(cx)
                .prefs()
                .is_incognito(Some(&self.source.pkg))
        {
            return;
        }
        let ch = &self.chapters[self.chapter];
        let finished = !self.pages.is_empty() && self.last_visible(cx) + 1 >= self.pages.len();
        let progress = Progress {
            chapter_url: ch["url"].as_str().unwrap_or_default().to_string(),
            chapter_name: ch["name"].as_str().unwrap_or("Chapter").to_string(),
            page: self.page,
            pages: self.pages.len(),
            at: now_ms(),
        };
        let (source, manga, chapters) = (
            self.source.clone(),
            self.manga.clone(),
            self.chapters.clone(),
        );
        let own_zoom = self.own_zoom;
        self.store.update(cx, |store, cx| {
            store.update(&source.id, &source.name, &manga, cx, |s| {
                // A new series may have been zoomed before it was saved
                s.reader_zoom = own_zoom;
                if s.chapters.is_empty() {
                    s.chapters = chapters;
                }
                if finished && !progress.chapter_url.is_empty() {
                    s.marks.insert(progress.chapter_url.clone(), true);
                }
                s.progress = Some(progress);
            })
        });
        if finished && !ch["url"].as_str().unwrap_or_default().is_empty() {
            {
                let store = self.store.read(cx);
                crate::downloads::remove_after_read(&self.source, &self.manga, ch, &store);
            }
            let (source_id, url) = (
                self.source.id.clone(),
                self.manga["url"].as_str().unwrap_or_default().to_string(),
            );
            self.store
                .update(cx, move |s, cx| s.sync_tracks(&source_id, &url, cx));
        }
    }

    fn fetch_page(&mut self, i: usize, cx: &mut Context<Self>) {
        let source = self.source.clone();
        let page = self.pages[i].clone();
        let key = self.key(i);
        let mode = self.mode;
        let (w, h) = match mode {
            Mode::Paged => (
                f32::from(self.viewport.width) * self.scale * self.decoded_zoom,
                f32::from(self.viewport.height) * self.scale * self.decoded_zoom,
            ),
            Mode::Vertical => (self.column_width(cx) * self.scale * self.decoded_zoom, 0.),
        };
        let generation = self.generation;
        let slot = Arc::new(AtomicU8::new(NO_PROGRESS));
        self.loading.insert(i, slot.clone());
        let (crop, image_scale, filter, incognito) = {
            let p = self.store.read(cx).prefs();
            let crop = match mode {
                Mode::Paged => p.crop_borders_paged,
                Mode::Vertical => p.crop_borders_vertical,
            };
            (
                crop,
                p.image_scale,
                p.reader_filter,
                p.is_incognito(Some(&self.source.pkg)),
            )
        };
        let session = page_cache::incognito_session();
        cx.spawn(async move |this, cx| {
            let (result, sampled_bg, orig_dims): (Result<Option<Picture>, String>, u32, u64) =
                async {
                    let cache_key = page.to_string();
                    let k = cache_key.clone();
                    let local = page["local"].as_str().map(PathBuf::from);
                    let cached = cx
                        .background_executor()
                        .spawn(async move {
                            match local {
                                Some(file) => std::fs::read(file).ok(),
                                None => {
                                    if incognito {
                                        page_cache::get_incognito(&k)
                                    } else {
                                        page_cache::get(&k)
                                    }
                                }
                            }
                        })
                        .await;
                    let bytes = match cached {
                        Some(bytes) => bytes,
                        None => {
                            let timer = cx.background_executor().timer(PAGE_TIMEOUT);
                            let token = source.host.watch(slot);
                            let path = within(
                                timer,
                                source.call(
                                    cx,
                                    "download",
                                    json!({ "page": page, "progress": token }),
                                ),
                            )
                            .await;
                            source.host.unwatch(token);
                            match path {
                                Ok(path) => {
                                    let Some(path_str) = path.as_str() else {
                                        return (Err("no file from host".into()), u32::MAX, 0);
                                    };
                                    let path = PathBuf::from(path_str);
                                    let k = cache_key.clone();
                                    match cx
                                        .background_executor()
                                        .spawn(async move {
                                            let kept = if incognito {
                                                page_cache::put_incognito(&k, path.clone(), session)
                                            } else {
                                                page_cache::put(&k, path.clone())
                                            };
                                            let bytes = std::fs::read(&kept)
                                                .map_err(|e| format!("{}: {e}", kept.display()));
                                            if kept == path {
                                                let _ = std::fs::remove_file(&path); // not cached, so don't leave it behind
                                            }
                                            bytes
                                        })
                                        .await
                                    {
                                        Ok(bytes) => bytes,
                                        Err(e) => return (Err(e), u32::MAX, 0),
                                    }
                                }
                                Err(e) => return (Err(e), u32::MAX, 0),
                            }
                        }
                    };
                    let (bytes, size) = cx
                        .background_executor()
                        .spawn(async move {
                            let size = images::size(&bytes);
                            (bytes, size)
                        })
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        if let Some(size) = size.filter(|_| this.generation == generation) {
                            this.set_size(i, size, cx);
                        }
                    });
                    let _tall = images::tall_slot(size).await;
                    // Checked after the wait, so a page scrolled past is skipped
                    let wanted = this.update(cx, |this, cx| {
                        let (behind, ahead) = this.window(cx);
                        this.generation == generation
                            && i + behind >= this.page
                            && i <= this.page + ahead
                    });
                    if !wanted.unwrap_or(false) {
                        return (Ok(None), u32::MAX, 0); // stays on disk until there's room
                    }
                    cx.background_executor()
                        .spawn(async move {
                            let sampled_bg = Arc::new(std::sync::atomic::AtomicU32::new(u32::MAX));
                            let orig_dims = Arc::new(std::sync::atomic::AtomicU64::new(0));
                            let bg_out = sampled_bg.clone();
                            let dims_out = orig_dims.clone();
                            let crop_or_not = move |img| {
                                let cropped = if crop { images::crop_borders(img) } else { img };
                                dims_out.store(
                                    ((cropped.width() as u64) << 32) | (cropped.height() as u64),
                                    std::sync::atomic::Ordering::Relaxed,
                                );
                                bg_out.store(
                                    images::choose_background_color(&cropped),
                                    std::sync::atomic::Ordering::Relaxed,
                                );
                                cropped
                            };
                            let finish =
                                move |tiles: Vec<image::DynamicImage>| -> Vec<image::DynamicImage> {
                                    if !filter.needs_pixel_pass() {
                                        return tiles;
                                    }
                                    tiles
                                        .into_iter()
                                        .map(|t| images::apply_page_filter(t, filter))
                                        .collect()
                                };
                            let result = match mode {
                                Mode::Paged => match image_scale {
                                    crate::store::ImageScale::FitScreen => {
                                        images::decode_bytes(bytes, move |img| {
                                            finish(images::fit(w as u32, h as u32)(crop_or_not(
                                                img,
                                            )))
                                        })
                                        .await
                                    }
                                    crate::store::ImageScale::FitWidth => {
                                        images::decode_bytes(bytes, move |img| {
                                            finish(images::fit_width(w as u32)(crop_or_not(img)))
                                        })
                                        .await
                                    }
                                    crate::store::ImageScale::FitHeight => {
                                        images::decode_bytes(bytes, move |img| {
                                            finish(images::fit(u32::MAX, h as u32)(crop_or_not(
                                                img,
                                            )))
                                        })
                                        .await
                                    }
                                    crate::store::ImageScale::Original => {
                                        images::decode_bytes(bytes, move |img| {
                                            finish(images::fit_width(u32::MAX)(crop_or_not(img)))
                                        })
                                        .await
                                    }
                                },
                                Mode::Vertical => {
                                    images::decode_bytes(bytes, move |img| {
                                        finish(images::fit_width(w as u32)(crop_or_not(img)))
                                    })
                                    .await
                                }
                            };
                            if result.is_err() {
                                page_cache::remove(&cache_key); // an error page, not an image
                            }
                            (
                                result.map(Some),
                                sampled_bg.load(std::sync::atomic::Ordering::Relaxed),
                                orig_dims.load(std::sync::atomic::Ordering::Relaxed),
                            )
                        })
                        .await
                }
                .await;
            if std::env::var_os("NANO_DEMO").is_some() {
                eprintln!(
                    "loaded page {i}: {}",
                    if result.is_ok() { "ok" } else { "failed" }
                );
            }
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return; // the chapter or mode changed, so this page was never shown
                }
                this.inflight.remove(&i);
                let (behind, ahead) = this.window(cx);
                match result {
                    Ok(Some(picture)) if i + behind >= this.page && i <= this.page + ahead => {
                        this.stale.remove(&i);
                        if sampled_bg != u32::MAX {
                            this.page_bg.insert(i, sampled_bg);
                        }
                        if orig_dims != 0
                            && this.series_mode == crate::store::SeriesReadingMode::Default
                            && this.webtoon_verdict == WebtoonVerdict::Undecided
                            && this.store.read(cx).prefs().detect_webtoons
                        {
                            let ow = (orig_dims >> 32) as u32;
                            let oh = (orig_dims & 0xFFFF_FFFF) as u32;
                            this.webtoon_samples.insert(i, (ow, oh));
                            let samples: Vec<(u32, u32)> =
                                this.webtoon_samples.values().copied().collect();
                            let verdict = webtoon_verdict_from_pages(&samples, this.pages.len());
                            if verdict != WebtoonVerdict::Undecided {
                                this.webtoon_verdict = verdict;
                                if verdict == WebtoonVerdict::Webtoon && this.mode != Mode::Vertical
                                {
                                    this.apply_mode_switch(Mode::Vertical, None, cx);
                                    if this.store.read(cx).prefs().show_reading_mode {
                                        this.show_toast(
                                            reading_mode_toast_label(Mode::Vertical, this.rtl),
                                            cx,
                                        );
                                    }
                                    return;
                                }
                            }
                        }
                        if !this.sizes.contains_key(&key) {
                            this.set_size(i, picture_size(&picture), cx);
                        }
                        let evicted = this.cache.update(cx, |c, _| c.insert(key, picture));
                        drop_images(cx, None, evicted);
                        this.flush_pending_thumb(cx);
                        if this.mode == Mode::Vertical {
                            this.strip.remeasure_items(i..i + 1);
                        } else if this.double_page
                            && i == this.page + 1
                            && this.last_visible(cx) + 1 >= this.pages.len()
                        {
                            this.save_progress(cx);
                        }
                    }
                    Ok(_) => {}
                    Err(e) => {
                        this.failed.insert(i);
                        if i == this.page {
                            this.status = format!("Couldn't load this page: {e}").into();
                        } else {
                            eprintln!("page {i}: {e}");
                        }
                        if this.retried.insert(i) {
                            this.retry_later(i, cx);
                        }
                    }
                }
                this.load_next(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Tries a failed page once more shortly after.
    fn retry_later(&mut self, i: usize, cx: &mut Context<Self>) {
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RETRY_AFTER).await;
            let _ = this.update(cx, |this, cx| {
                if this.generation == generation && this.failed.remove(&i) {
                    this.fetched.remove(&i);
                    this.load_next(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Retry on the person's say-so. Gives up on requests in flight when every slot is taken.
    fn retry_page(&mut self, i: usize, cx: &mut Context<Self>) {
        self.failed.remove(&i);
        self.fetched.remove(&i);
        if self.inflight.len() >= PARALLEL {
            self.inflight.clear();
            self.loading.clear();
            self.fetched.clear();
            self.generation += 1;
        }
        self.status = "Loading page…".into();
        self.load_next(cx);
        cx.notify();
    }

    pub fn release_all(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        let keys: Vec<String> = (0..self.pages.len()).map(|i| self.key(i)).collect();
        let released: Vec<_> = self.cache.update(cx, |c, _| {
            keys.iter()
                .filter_map(|k| c.remove(k))
                .flat_map(|p| p.to_vec())
                .collect()
        });
        drop_images(cx, window, released);
    }

    fn scrub_to(
        &mut self,
        pos: Point<Pixels>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let n = self.pages.len();
        if n < 2 {
            return;
        }
        let (vertical, _) =
            scrubber_layout(self.store.read(cx).prefs().scrubber_position, self.mode);
        let t = if vertical {
            f32::from(pos.y - bounds.origin.y) / f32::from(bounds.size.height)
        } else if self.rtl && self.mode == Mode::Paged {
            f32::from(bounds.origin.x + bounds.size.width - pos.x) / f32::from(bounds.size.width)
        } else {
            f32::from(pos.x - bounds.origin.x) / f32::from(bounds.size.width)
        };
        let i = scrub_index(t, n);
        if i == self.page && self.chapter_transition.is_none() {
            return;
        }
        self.scrub_tick += 1;
        self.jump = None;
        self.start_reading(cx);
        match self.mode {
            Mode::Paged => {
                self.page = i;
                self.split_second = false;
                self.chapter_transition = None;
                self.swipe_x = 0.;
                self.swiping = false;
                self.turn_slide = 0.;
                self.turn_transition = None;
                self.wheel_accum = 0.;
                self.status = "Loading page…".into();
                self.sync(Some(window), cx);
            }
            Mode::Vertical => {
                self.glide = 0.;
                let col = self.column_width(cx) * self.zoom;
                let part = (t.clamp(0., 1.) * n as f32 - i as f32).clamp(0., 1.);
                let (into, ratio) = (self.landing(i, part, cx), self.ratio(i));
                self.track.land(
                    i,
                    into / col,
                    f32::from(self.viewport.height) / 4. / col,
                    part,
                    ratio,
                );
                self.strip.scroll_to(ListOffset {
                    item_ix: i,
                    offset_in_item: px(into),
                });
            }
        }
        cx.notify();
    }

    fn scrubber(&self, cx: &mut Context<Self>) -> AnyElement {
        let n = self.pages.len();
        let prefs = self.store.read(cx).prefs();
        let (vertical, on_left) = scrubber_layout(prefs.scrubber_position, self.mode);
        let height_pct = prefs.scrubber_height();
        let (vw, vh) = (
            f32::from(self.viewport.width),
            f32::from(self.viewport.height),
        );
        let avail = (vh - f32::from(crate::u(72. + 112.))).max(f32::from(crate::u(120.)));
        let length = if vertical {
            (avail * (height_pct as f32 / 100.)).max(f32::from(crate::u(120.)))
        } else {
            (vw * 0.6).min(f32::from(crate::u(640.)))
        };
        let step = dot_step(length, n);
        let flip = self.rtl && !vertical && self.mode == Mode::Paged;
        let at = |i: usize| {
            relative(if flip {
                1. - i as f32 / (n - 1) as f32
            } else {
                i as f32 / (n - 1) as f32
            })
        };
        let dot = |i: usize, size: f32, color: u32| {
            let d = div()
                .absolute()
                .size(crate::u(size))
                .rounded_full()
                .bg(rgb(color));
            let half = crate::u(-size / 2.);
            if vertical {
                d.top(at(i)).mt(half).left(relative(0.5)).ml(half)
            } else {
                d.left(at(i)).ml(half).top(relative(0.5)).mt(half)
            }
        };
        let rail = div().absolute().bg(rgb(crate::theme().outline));
        let rail = if vertical {
            rail.top_0()
                .bottom_0()
                .left(relative(0.5))
                .w(px(2.))
                .ml(px(-1.))
        } else {
            rail.left_0()
                .right_0()
                .top(relative(0.5))
                .h(px(2.))
                .mt(px(-1.))
        };
        let last_shown = self.last_visible(cx);
        let dots = (0..n).filter(|i| i % step == 0 || *i == n - 1).map(|i| {
            dot(
                i,
                5.,
                if i <= last_shown {
                    crate::theme().on_surface_variant
                } else {
                    crate::theme().outline
                },
            )
        });
        let label = self.scrubbing.then(|| {
            let w = n.to_string().len();
            let text = if last_shown > self.page {
                format!("{:>w$}–{:>w$}", self.page + 1, last_shown + 1)
            } else {
                format!("{:>w$}", self.page + 1)
            };
            let l = div()
                .absolute()
                .font_family(crate::fonts::mono())
                .text_size(crate::u(12.))
                .text_color(rgb(crate::theme().on_surface))
                .bg(rgb(crate::theme().surface_container_high))
                .px_1()
                .rounded(crate::u(4.))
                .whitespace_nowrap()
                .child(text);
            if vertical {
                if on_left {
                    l.left(crate::u(30.))
                } else {
                    l.right(crate::u(30.))
                }
                .top(at(self.page))
                .mt(crate::u(-9.))
            } else {
                l.bottom(crate::u(22.))
                    .left(at(self.page))
                    .ml(crate::u(-12.))
            }
        });

        // Listening on the whole window keeps a drag going when the pointer leaves the bar.
        let entity = cx.entity().downgrade();
        let hit = canvas(
            |bounds, window, _| window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal),
            move |bounds, hitbox, window, _| {
                let e = entity.clone();
                let hb_down = hitbox.clone();
                window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture
                        && ev.button == MouseButton::Left
                        && hb_down.is_hovered_at(ev.position, window)
                        && e.read_with(cx, |r, _| {
                            !r.settings_open
                                && !r.chapter_menu
                                && r.tap_editor.is_none()
                                && r.page_menu.is_none()
                        })
                        .unwrap_or(false)
                    {
                        cx.stop_propagation(); // not a tap on the page underneath
                        let _ = e.update(cx, |r, cx| {
                            r.scrubbing = true;
                            r.scrub_to(ev.position, bounds, window, cx);
                        });
                    }
                });
                let e = entity.clone();
                window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        let _ = e.update(cx, |r, cx| {
                            if r.scrubbing && ev.pressed_button == Some(MouseButton::Left) {
                                r.scrub_to(ev.position, bounds, window, cx);
                            }
                        });
                    }
                });
                let e = entity.clone();
                window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && ev.button == MouseButton::Left {
                        let _ = e.update(cx, |r, cx| {
                            if r.scrubbing {
                                r.scrubbing = false;
                                cx.stop_propagation();
                                r.show_chrome(Duration::from_secs(3), cx);
                            }
                        });
                    }
                });
                let e = entity.clone();
                let hb_touch = hitbox;
                window.on_mouse_event(move |ev: &TouchDragEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        match ev.phase {
                            TouchPhase::Started
                                if hb_touch.is_hovered_at(ev.start_position, window)
                                    && e.read_with(cx, |r, _| {
                                        !r.settings_open
                                            && !r.chapter_menu
                                            && r.tap_editor.is_none()
                                            && r.page_menu.is_none()
                                    })
                                    .unwrap_or(false) =>
                            {
                                window.prevent_default();
                                cx.stop_propagation();
                                let _ = e.update(cx, |r, cx| {
                                    r.scrubbing = true;
                                    r.scrub_to(ev.position, bounds, window, cx);
                                });
                            }
                            TouchPhase::Moved => {
                                let _ = e.update(cx, |r, cx| {
                                    if r.scrubbing {
                                        cx.stop_propagation();
                                        r.scrub_to(ev.position, bounds, window, cx);
                                    }
                                });
                            }
                            TouchPhase::Ended | TouchPhase::Cancelled => {
                                let _ = e.update(cx, |r, cx| {
                                    if r.scrubbing {
                                        r.scrubbing = false;
                                        cx.stop_propagation();
                                        r.show_chrome(Duration::from_secs(3), cx);
                                    }
                                });
                            }
                            _ => {}
                        }
                    }
                });
            },
        )
        .absolute()
        .size_full();

        let thumb_color = if self.scrubbing {
            crate::theme().primary
        } else {
            crate::theme().on_surface
        };
        let thumb_base = dot(self.page, 13., thumb_color);
        let thumb = if self.scrubbing {
            thumb_base
                .with_animation(
                    ("scrub-thumb", self.scrub_tick),
                    Animation::new(Duration::from_millis(120)).with_easing(gpui::ease_out_quint()),
                    move |d, t| {
                        let size = 17. - 4. * t;
                        let half = crate::u(-size / 2.);
                        d.size(crate::u(size)).ml(half).mt(half)
                    },
                )
                .into_any_element()
        } else {
            thumb_base.into_any_element()
        };
        let track = div()
            .relative()
            .child(rail)
            .children(dots)
            .child(thumb)
            .children(label)
            .child(hit);
        let track = if vertical {
            track.w(crate::u(20.)).h(px(length))
        } else {
            track.h(crate::u(20.)).w(px(length))
        };
        let pad = crate::u(10.);
        let hover = cx.listener(|this, hovered: &bool, _, cx| {
            if *hovered {
                this.extend_chrome(cx)
            }
        });
        let bar = div()
            .id("scrubber")
            .on_hover(hover)
            .flex()
            .p(pad)
            .rounded(crate::u(20.))
            .bg(crate::with_alpha(
                crate::theme().surface_container_high,
                0xD0,
            ))
            .child(track);
        let outer = {
            let (bar_w_opt, bar_h_opt) = prefs.reader_bar_size_for_position();
            let (horiz_bottom, vert_side, _, _, _) = reader_bar_offsets(
                prefs.reader_bar_position,
                vertical,
                on_left,
                bar_w_opt,
                bar_h_opt,
            );
            if vertical {
                let wrap = div()
                    .id("scrubber-wrap")
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .py(crate::u(16.))
                    .flex()
                    .items_center()
                    .child(bar);
                if on_left {
                    wrap.left(crate::u(vert_side))
                } else {
                    wrap.right(crate::u(vert_side))
                }
            } else {
                div()
                    .id("scrubber-wrap")
                    .absolute()
                    .bottom(crate::u(horiz_bottom))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(bar)
            }
        };
        outer
            .with_animation(
                ("reader-scrubber-in", self.chrome_anim),
                Animation::new(Duration::from_millis(180)).with_easing(gpui::ease_out_quint()),
                |d, t| d.opacity(t),
            )
            .into_any_element()
    }

    fn tap_zone_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let (preset, invert) = self.tap_config(self.store.read(cx).prefs());
        let rtl = self.rtl && self.mode == Mode::Paged;
        let flip_x = matches!(
            invert,
            crate::store::TapInvert::Horizontal | crate::store::TapInvert::Both
        );
        let flip_y = matches!(
            invert,
            crate::store::TapInvert::Vertical | crate::store::TapInvert::Both
        );
        let rects = tap_zone_rects(preset, &self.store.read(cx).prefs().custom_tap_zones)
            .into_iter()
            .enumerate()
            .map(|(i, r)| {
                let (left, right) = if flip_x {
                    (1. - r.right, 1. - r.left)
                } else {
                    (r.left, r.right)
                };
                let (top, bottom) = if flip_y {
                    (1. - r.bottom, 1. - r.top)
                } else {
                    (r.top, r.bottom)
                };
                let is_next = match r.action {
                    TapAction::Next => !rtl,
                    TapAction::Prev => rtl,
                    TapAction::Menu => false,
                };
                let tint = if is_next {
                    crate::theme().primary
                } else {
                    crate::theme().secondary
                };
                let label = if is_next { "NEXT" } else { "PREV" };
                div()
                    .id(("tap-zone-rect", i))
                    .absolute()
                    .left(relative(left))
                    .top(relative(top))
                    .w(relative(right - left))
                    .h(relative(bottom - top))
                    .bg(crate::with_alpha(tint, 0x38))
                    .border_1()
                    .border_color(crate::with_alpha(tint, 0x90))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .px(crate::u(14.))
                            .py(crate::u(6.))
                            .rounded(crate::u(10.))
                            .bg(crate::with_alpha(crate::theme().background, 0xCC))
                            .text_size(crate::u(20.))
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(rgb(crate::theme().on_surface))
                            .child(label),
                    )
            });
        div()
            .id("tap-zone-overlay")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.dismiss_tap_hint(cx);
            }))
            .children(rects)
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .px(crate::u(18.))
                            .py(crate::u(10.))
                            .rounded(crate::u(12.))
                            .bg(crate::with_alpha(crate::theme().background, 0xD8))
                            .border_1()
                            .border_color(rgb(crate::theme().outline))
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(crate::u(20.))
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(rgb(crate::theme().on_surface))
                                    .child("MENU"),
                            )
                            .child(
                                div()
                                    .text_size(crate::u(13.))
                                    .text_color(rgb(crate::theme().on_surface_variant))
                                    .child("Tap anywhere to dismiss"),
                            ),
                    ),
            )
            .into_any_element()
    }

    /// Full-page custom tap zone editor: drag empty space to draw, drag zones or edges to move/resize.
    fn tap_zone_editor(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(ed) = self.tap_editor.as_ref() else {
            return div().into_any_element();
        };
        let rtl = self.rtl && self.mode == Mode::Paged;
        let zone_box = |id_ix: usize, r: TapRect, selected: bool| {
            let next = is_screen_next(r.action, rtl);
            let tint = if next {
                crate::theme().primary
            } else {
                crate::theme().secondary
            };
            let label = if next { "NEXT" } else { "PREV" };
            let badge = div()
                .px(crate::u(14.))
                .py(crate::u(6.))
                .rounded(crate::u(10.))
                .bg(crate::with_alpha(crate::theme().background, 0xCC))
                .text_size(crate::u(18.))
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(rgb(crate::theme().on_surface))
                .child(label);
            let mut d = div()
                .id(("tap-edit-rect", id_ix))
                .absolute()
                .left(relative(r.left))
                .top(relative(r.top))
                .w(relative(r.right - r.left))
                .h(relative(r.bottom - r.top))
                .bg(crate::with_alpha(tint, if selected { 0x60 } else { 0x42 }))
                .border_color(if selected {
                    rgb(tint)
                } else {
                    crate::with_alpha(tint, 0xA0)
                })
                .when(selected, |d| d.border_2())
                .when(!selected, |d| d.border_1())
                .flex()
                .items_center()
                .justify_center()
                .child(badge);
            if selected {
                for &(hx, hy) in &[
                    (0., 0.),
                    (0.5, 0.),
                    (1., 0.),
                    (0., 0.5),
                    (1., 0.5),
                    (0., 1.),
                    (0.5, 1.),
                    (1., 1.),
                ] {
                    d = d.child(
                        div()
                            .absolute()
                            .left(relative(hx))
                            .top(relative(hy))
                            .ml(crate::u(-6.))
                            .mt(crate::u(-6.))
                            .size(crate::u(12.))
                            .rounded_full()
                            .bg(rgb(tint))
                            .border_1()
                            .border_color(rgb(crate::theme().background)),
                    );
                }
            }
            d
        };
        let preview = match ed.drag {
            Some(TapDrag::Create {
                ax,
                ay,
                cx: cur_x,
                cy: cur_y,
                action,
            }) => {
                let (l, r) = (ax.min(cur_x), ax.max(cur_x));
                let (t, b) = (ay.min(cur_y), ay.max(cur_y));
                let (w, h) = (r - l, b - t);
                (w > 0.002 && h > 0.002).then(|| {
                    let next = is_screen_next(action, rtl);
                    let tint = if next {
                        crate::theme().primary
                    } else {
                        crate::theme().secondary
                    };
                    let label = if next { "NEXT" } else { "PREV" };
                    div()
                        .absolute()
                        .left(relative(l))
                        .top(relative(t))
                        .w(relative(w))
                        .h(relative(h))
                        .bg(crate::with_alpha(tint, 0x48))
                        .border_2()
                        .border_color(rgb(tint))
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(w >= 0.06 && h >= 0.05, |d| {
                            d.child(
                                div()
                                    .px(crate::u(14.))
                                    .py(crate::u(6.))
                                    .rounded(crate::u(10.))
                                    .bg(crate::with_alpha(crate::theme().background, 0xCC))
                                    .text_size(crate::u(18.))
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(rgb(crate::theme().on_surface))
                                    .child(label),
                            )
                        })
                })
            }
            _ => None,
        };
        let entity = cx.entity().downgrade();
        let bar_bounds_hit = ed.bar_bounds.clone();
        let hit = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let e = entity.clone();
                let bb = bar_bounds_hit.clone();
                window.on_mouse_event(move |ev: &MouseDownEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && bounds.contains(&ev.position) {
                        if bb.get().contains(&ev.position) {
                            return;
                        }
                        cx.stop_propagation();
                        match ev.button {
                            MouseButton::Left => {
                                let _ = e
                                    .update(cx, |r, cx| r.tap_editor_down(ev.position, bounds, cx));
                            }
                            MouseButton::Right => {
                                let _ = e.update(cx, |r, cx| {
                                    r.tap_editor_right_click(ev.position, bounds, cx)
                                });
                            }
                            _ => {}
                        }
                    }
                });
                let e = entity.clone();
                window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture
                        && ev.pressed_button == Some(MouseButton::Left)
                        && e.read_with(cx, |r, _| {
                            r.tap_editor.as_ref().is_some_and(|ed| ed.drag.is_some())
                        })
                        .unwrap_or(false)
                    {
                        let _ = e.update(cx, |r, cx| r.tap_editor_move(ev.position, bounds, cx));
                    }
                });
                let e = entity.clone();
                window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture
                        && ev.button == MouseButton::Left
                        && e.read_with(cx, |r, _| {
                            r.tap_editor.as_ref().is_some_and(|ed| ed.drag.is_some())
                        })
                        .unwrap_or(false)
                    {
                        cx.stop_propagation();
                        let _ = e.update(cx, |r, cx| r.tap_editor_up(cx));
                    }
                });
                let e = entity.clone();
                let bb = bar_bounds_hit;
                window.on_mouse_event(move |ev: &TouchDragEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        match ev.phase {
                            TouchPhase::Started
                                if bounds.contains(&ev.start_position)
                                    && !bb.get().contains(&ev.start_position) =>
                            {
                                window.prevent_default();
                                cx.stop_propagation();
                                let _ = e
                                    .update(cx, |r, cx| r.tap_editor_down(ev.position, bounds, cx));
                            }
                            TouchPhase::Moved
                                if e.read_with(cx, |r, _| {
                                    r.tap_editor.as_ref().is_some_and(|ed| ed.drag.is_some())
                                })
                                .unwrap_or(false) =>
                            {
                                cx.stop_propagation();
                                let _ = e
                                    .update(cx, |r, cx| r.tap_editor_move(ev.position, bounds, cx));
                            }
                            TouchPhase::Ended | TouchPhase::Cancelled
                                if e.read_with(cx, |r, _| {
                                    r.tap_editor.as_ref().is_some_and(|ed| ed.drag.is_some())
                                })
                                .unwrap_or(false) =>
                            {
                                cx.stop_propagation();
                                let _ = e.update(cx, |r, cx| r.tap_editor_up(cx));
                            }
                            _ => {}
                        }
                    }
                });
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        let button = |id: &'static str, label: &'static str, primary: bool| {
            div()
                .id(id)
                .h(crate::u(crate::touch_target()))
                .px(crate::u(18.))
                .rounded(crate::u(24.))
                .flex()
                .items_center()
                .cursor_pointer()
                .text_size(crate::u(15.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .when(primary, |d| {
                    d.bg(rgb(crate::theme().secondary_container))
                        .text_color(rgb(crate::theme().on_secondary_container))
                })
                .when(!primary, |d| {
                    d.text_color(rgb(crate::theme().on_surface))
                        .hover(|s| s.bg(rgb(crate::theme().surface_container_highest)))
                })
                .child(label)
        };
        let next_act = screen_next_action(rtl);
        let prev_act = screen_prev_action(rtl);
        let active_action = ed
            .selected
            .and_then(|i| ed.rects.get(i))
            .map(|r| r.action)
            .unwrap_or(ed.brush);
        let brush_buttons = [
            ("tap-brush-next", "Next", next_act),
            ("tap-brush-prev", "Prev", prev_act),
        ]
        .into_iter()
        .map(|(id, label, act)| {
            button(id, label, active_action == act).on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                if let Some(ed) = this.tap_editor.as_mut() {
                    ed.brush = act;
                    if let Some(sel) = ed.selected
                        && let Some(r) = ed.rects.get_mut(sel)
                    {
                        r.action = act;
                    }
                }
                cx.notify();
            }))
        });
        let bar_bounds_track = ed.bar_bounds.clone();
        let bar_tracker = canvas(
            |_, _, _| (),
            move |bounds, _, _, _| {
                bar_bounds_track.set(bounds);
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        let hair_color = crate::with_alpha(crate::theme().outline, 0x35);
        div()
            .id("tap-zone-editor")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .bg(crate::with_alpha(crate::theme().background, 0x66))
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(div().absolute().top_0().left(relative(1. / 3.)).w(px(1.)).h_full().bg(hair_color))
            .child(div().absolute().top_0().left(relative(2. / 3.)).w(px(1.)).h_full().bg(hair_color))
            .child(div().absolute().left_0().top(relative(1. / 3.)).h(px(1.)).w_full().bg(hair_color))
            .child(div().absolute().left_0().top(relative(2. / 3.)).h(px(1.)).w_full().bg(hair_color))
            .children(ed.rects.iter().enumerate().map(|(i, r)| zone_box(i, *r, ed.selected == Some(i))))
            .when_some(preview, |d, p| d.child(p))
            .child(
                div()
                    .absolute()
                    .top(crate::u(20.))
                    .left_0()
                    .w_full()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .px(crate::u(14.))
                            .py(crate::u(6.))
                            .rounded(crate::u(16.))
                            .bg(crate::with_alpha(crate::theme().surface_container_high, 0xE6))
                            .border_1()
                            .border_color(rgb(crate::theme().outline))
                            .text_size(crate::u(13.))
                            .text_color(rgb(crate::theme().on_surface_variant))
                            .child("Drag to draw · Drag zones or edges to move & resize · Unmarked area opens menu"),
                    ),
            )
            .child(hit)
            .child(
                div()
                    .absolute()
                    .bottom(crate::u(24.))
                    .left_0()
                    .w_full()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .id("tap-edit-bar")
                            .relative()
                            .on_click(|_, _, cx| cx.stop_propagation())
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .p(crate::u(8.))
                            .rounded(crate::u(32.))
                            .bg(rgb(crate::theme().surface_container_high))
                            .border_1()
                            .border_color(rgb(crate::theme().outline))
                            .flex()
                            .items_center()
                            .gap(crate::u(8.))
                            .child(bar_tracker)
                            .children(brush_buttons)
                            .child(div().w(px(1.)).h(crate::u(24.)).bg(rgb(crate::theme().outline)))
                            .when(ed.selected.is_some(), |d| {
                                d.child(button("tap-edit-delete", "Delete", false).on_click(cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    if let Some(ed) = this.tap_editor.as_mut()
                                        && let Some(i) = ed.selected.take()
                                        && i < ed.rects.len()
                                    {
                                        ed.rects.remove(i);
                                    }
                                    cx.notify();
                                })))
                            })
                            .child(button("tap-edit-reset", "Reset", false).on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                if let Some(ed) = this.tap_editor.as_mut() {
                                    ed.rects = default_custom_rects();
                                    ed.selected = None;
                                    ed.drag = None;
                                }
                                cx.notify();
                            })))
                            .child(button("tap-edit-cancel", "Cancel", false).on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.tap_editor = None;
                                cx.notify();
                            })))
                            .child(button("tap-edit-save", "Save", true).on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                if let Some(ed) = this.tap_editor.take() {
                                    let serialized = serialize_custom_tap_rects(&ed.rects);
                                    let paged = this.mode == Mode::Paged;
                                    this.store.update(cx, |s, cx| {
                                        s.edit_prefs(cx, |p| {
                                            p.custom_tap_zones = serialized;
                                            if paged {
                                                p.tap_zones = crate::store::TapZonePreset::Custom;
                                            } else {
                                                p.vertical_tap_zones = Some(crate::store::TapZonePreset::Custom);
                                            }
                                        })
                                    });
                                }
                                cx.notify();
                            }))),
                    ),
            )
            .into_any_element()
    }

    fn tap_editor_down(
        &mut self,
        pos: Point<Pixels>,
        bounds: Bounds<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(ed) = self.tap_editor.as_mut() else {
            return;
        };
        let (nx, ny) = tap_norm(pos, bounds);
        let tol_x = 18. / f32::from(bounds.size.width).max(1.);
        let tol_y = 18. / f32::from(bounds.size.height).max(1.);
        if let Some((idx, edge)) = pick_tap_rect(&ed.rects, ed.selected, nx, ny, tol_x, tol_y) {
            let rect = ed.rects.remove(idx);
            ed.rects.push(rect);
            let last = ed.rects.len() - 1;
            ed.selected = Some(last);
            ed.drag = Some(TapDrag::Adjust {
                index: last,
                edge,
                ax: nx,
                ay: ny,
                orig: rect,
                moved: false,
            });
        } else {
            ed.selected = None;
            ed.drag = Some(TapDrag::Create {
                ax: nx,
                ay: ny,
                cx: nx,
                cy: ny,
                action: ed.brush,
            });
        }
        cx.notify();
    }

    fn tap_editor_move(
        &mut self,
        pos: Point<Pixels>,
        bounds: Bounds<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(ed) = self.tap_editor.as_mut() else {
            return;
        };
        let (nx, ny) = tap_norm(pos, bounds);
        match ed.drag.as_mut() {
            Some(TapDrag::Create {
                cx: cur_x,
                cy: cur_y,
                ..
            }) => {
                *cur_x = nx;
                *cur_y = ny;
                cx.notify();
            }
            Some(TapDrag::Adjust {
                index,
                edge,
                ax,
                ay,
                orig,
                moved,
            }) => {
                let (dx, dy) = (nx - *ax, ny - *ay);
                if !*moved && dx.abs() <= 0.004 && dy.abs() <= 0.004 {
                    return;
                }
                *moved = true;
                if let Some(slot) = ed.rects.get_mut(*index) {
                    *slot = apply_tap_adjust(*orig, *edge, dx, dy);
                }
                cx.notify();
            }
            None => {}
        }
    }

    fn tap_editor_up(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = self.tap_editor.as_mut() else {
            return;
        };
        if let Some(TapDrag::Create {
            ax,
            ay,
            cx: cur_x,
            cy: cur_y,
            action,
        }) = ed.drag.take()
            && let Some(rect) = rect_from_drag(ax, ay, cur_x, cur_y, action)
        {
            ed.rects.push(rect);
            ed.selected = Some(ed.rects.len() - 1);
        }
        cx.notify();
    }

    fn tap_editor_right_click(
        &mut self,
        pos: Point<Pixels>,
        bounds: Bounds<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(ed) = self.tap_editor.as_mut() else {
            return;
        };
        let (nx, ny) = tap_norm(pos, bounds);
        let tol_x = 18. / f32::from(bounds.size.width).max(1.);
        let tol_y = 18. / f32::from(bounds.size.height).max(1.);
        if let Some((idx, _)) = pick_tap_rect(&ed.rects, ed.selected, nx, ny, tol_x, tol_y) {
            ed.rects.remove(idx);
            ed.selected = match ed.selected {
                Some(s) if s == idx => None,
                Some(s) if s > idx => Some(s - 1),
                other => other,
            };
            ed.drag = None;
            cx.notify();
        }
    }

    fn open_tap_editor(&mut self, cx: &mut Context<Self>) {
        self.tap_editor = Some(TapEditor {
            rects: parse_custom_tap_rects(&self.store.read(cx).prefs().custom_tap_zones),
            selected: None,
            brush: screen_next_action(self.rtl && self.mode == Mode::Paged),
            drag: None,
            bar_bounds: Rc::new(Cell::new(Bounds::default())),
        });
        self.settings_open = false;
        self.tap_hint = false;
        self.chrome = false;
        cx.notify();
    }

    fn toggle_chapter_menu(&mut self, cx: &mut Context<Self>) {
        self.chapter_menu = !self.chapter_menu;
        if self.chapter_menu {
            self.settings_open = false;
            self.chapter_scroll
                .scroll_to_item(self.chapter, ScrollStrategy::Center);
        } else {
            self.show_chrome(Duration::from_secs(3), cx);
        }
        cx.notify();
    }

    fn toggle_settings(&mut self, cx: &mut Context<Self>) {
        self.settings_open = !self.settings_open;
        self.slider_drag.set(None);
        if self.settings_open {
            self.chapter_menu = false;
            self.chrome_gen += 1;
        } else {
            self.show_chrome(Duration::from_secs(3), cx);
        }
        cx.notify();
    }

    fn settings_dialog(&self, cx: &mut Context<Self>) -> AnyElement {
        let paged = self.mode == Mode::Paged;
        let show_gap = !paged || self.double_page;
        let prefs = self.store.read(cx).prefs();
        let (cur_tap, cur_invert) = self.tap_config(prefs);
        let tap_always = prefs.tap_zones_always_show;
        let (wheel_turn, wheel_invert) = (prefs.wheel_turn_pages, prefs.wheel_turn_invert);
        let (skip_read, skip_filtered, skip_dupe) =
            (prefs.skip_read, prefs.skip_filtered, prefs.skip_dupe);
        let reader_fullscreen = prefs.reader_fullscreen;
        let (reader_background, show_page_number, page_number_pos) = (
            prefs.reader_background,
            prefs.show_page_number,
            prefs.page_number_position,
        );
        let (image_scale, zoom_start, side_padding) = (
            prefs.image_scale,
            prefs.zoom_start,
            prefs.webtoon_side_padding,
        );
        let long_tap_menu = prefs.long_tap_menu;
        let (flash_on, flash_duration, flash_interval, flash_color) = (
            prefs.flash_on_page_change,
            prefs.flash_duration_ms,
            prefs.flash_interval,
            prefs.flash_color,
        );
        let (split_wide, split_invert) = (prefs.split_wide_pages, prefs.split_wide_invert);
        let (page_transitions, show_chapter_transition) =
            (prefs.page_transitions, prefs.show_chapter_transition);
        let (
            page_layout_pref,
            invert_double,
            nav_to_pan,
            zoom_anim_speed,
            preload_size,
            folder_per_manga,
            show_reading_mode,
        ) = (
            prefs.page_layout,
            prefs.invert_double_pages,
            prefs.navigate_to_pan,
            prefs.double_tap_anim_speed,
            prefs.preload_size_clamped(),
            prefs.folder_per_manga,
            prefs.show_reading_mode,
        );
        let (
            webtoon_double_tap_zoom,
            webtoon_disable_zoom_out,
            split_wide_vertical,
            split_wide_vertical_invert,
            detect_webtoons,
            autoscroll_tenths,
            smooth_auto_scroll,
        ) = (
            prefs.webtoon_double_tap_zoom,
            prefs.webtoon_disable_zoom_out,
            prefs.split_wide_vertical,
            prefs.split_wide_vertical_invert,
            prefs.detect_webtoons,
            if prefs.autoscroll_interval_tenths == 0 {
                30
            } else {
                prefs.autoscroll_interval_tenths.clamp(5, 150)
            },
            prefs.smooth_auto_scroll,
        );
        let crop_on = if paged {
            prefs.crop_borders_paged
        } else {
            prefs.crop_borders_vertical
        };
        let keep_on = !prefs.allow_screen_sleep;
        let scrubber_pos = prefs.scrubber_position;
        let scrubber_height = prefs.scrubber_height();
        let bar_pos = prefs.reader_bar_position;
        let (bar_w, bar_h) = prefs.reader_bar_size();
        let filter = prefs.reader_filter;
        let bar_buttons = [
            (
                crate::store::ReaderBarButton::Chapters,
                "Chapters",
                prefs.reader_bar_shows(crate::store::ReaderBarButton::Chapters),
            ),
            (
                crate::store::ReaderBarButton::ReadingMode,
                "Reading mode",
                prefs.reader_bar_shows(crate::store::ReaderBarButton::ReadingMode),
            ),
            (
                crate::store::ReaderBarButton::PageLayout,
                "Page layout",
                prefs.reader_bar_shows(crate::store::ReaderBarButton::PageLayout),
            ),
            (
                crate::store::ReaderBarButton::PageGap,
                "Page spacing",
                prefs.reader_bar_shows(crate::store::ReaderBarButton::PageGap),
            ),
            (
                crate::store::ReaderBarButton::Zoom,
                "Zoom",
                prefs.reader_bar_shows(crate::store::ReaderBarButton::Zoom),
            ),
        ];
        let tab_btn = |id: &'static str, label: &'static str, tab: SettingsTab| {
            let active = self.settings_tab == tab;
            div()
                .id(id)
                .px(crate::u(10.))
                .py(crate::u(8.))
                .cursor_pointer()
                .text_size(crate::u(14.))
                .font_weight(if active {
                    gpui::FontWeight::SEMIBOLD
                } else {
                    gpui::FontWeight::MEDIUM
                })
                .text_color(rgb(if active {
                    crate::theme().primary
                } else {
                    crate::theme().on_surface_variant
                }))
                .border_b_2()
                .border_color(if active {
                    rgb(crate::theme().primary)
                } else {
                    crate::with_alpha(crate::theme().primary, 0x00)
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.settings_tab = tab;
                    cx.notify();
                }))
                .child(label)
        };
        let chip = |id: gpui::ElementId, label: &'static str, selected: bool| {
            div()
                .id(id)
                .h(crate::u(crate::chip_height()))
                .px(crate::u(14.))
                .rounded(crate::u(8.))
                .flex()
                .items_center()
                .text_size(crate::u(13.))
                .cursor_pointer()
                .when(selected, |d| {
                    d.bg(rgb(crate::theme().secondary_container))
                        .text_color(rgb(crate::theme().on_secondary_container))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                })
                .when(!selected, |d| {
                    d.border_1()
                        .border_color(rgb(crate::theme().outline))
                        .text_color(rgb(crate::theme().on_surface_variant))
                        .hover(|s| s.bg(rgb(crate::theme().surface_container_highest)))
                })
                .child(label)
        };
        let group = |title: &'static str, chips: Vec<gpui::Stateful<gpui::Div>>| {
            div()
                .flex()
                .flex_col()
                .gap(crate::u(8.))
                .child(
                    div()
                        .text_size(crate::u(14.))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(rgb(crate::theme().on_surface_variant))
                        .child(title),
                )
                .child(div().flex().flex_wrap().gap(crate::u(8.)).children(chips))
        };
        let (compact_cols, card_w) = settings_dialog_layout(
            f32::from(self.viewport.width),
            f32::from(self.viewport.height),
            f32::from(crate::u(1.)),
        );
        let compact_grid = |items: Vec<gpui::Div>| -> gpui::Div {
            if compact_cols <= 1 || items.len() <= 1 {
                return div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(crate::u(16.))
                    .children(items);
            }
            let cols = compact_cols.min(items.len());
            let mut rows: Vec<gpui::Div> = Vec::new();
            let mut iter = items.into_iter();
            loop {
                let mut row_items: Vec<gpui::Div> = Vec::with_capacity(cols);
                for _ in 0..cols {
                    if let Some(item) = iter.next() {
                        row_items.push(item);
                    } else {
                        break;
                    }
                }
                if row_items.is_empty() {
                    break;
                }
                let missing = cols - row_items.len();
                let mut row = div()
                    .w_full()
                    .flex()
                    .items_start()
                    .gap(crate::u(16.))
                    .children(
                        row_items
                            .into_iter()
                            .map(|item| div().flex_1().min_w_0().child(item)),
                    );
                for _ in 0..missing {
                    row = row.child(div().flex_1().min_w_0());
                }
                rows.push(row);
            }
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(crate::u(16.))
                .children(rows)
        };
        let body = match self.settings_tab {
            SettingsTab::ReadingMode => {
                let mut col = div().flex().flex_col().gap(crate::u(16.)).child(group(
                    "Reading mode",
                    [
                        (crate::store::SeriesReadingMode::Default, "Default"),
                        (crate::store::SeriesReadingMode::Ltr, "Left to right"),
                        (crate::store::SeriesReadingMode::Rtl, "Right to left"),
                        (crate::store::SeriesReadingMode::Vertical, "Vertical"),
                    ]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (mode, label))| {
                        chip(("dlg-mode", i).into(), label, self.series_mode == mode).on_click(
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.set_series_reading_mode(mode, window, cx);
                            }),
                        )
                    })
                    .collect(),
                ));
                let mut toggles: Vec<gpui::Div> = Vec::new();
                if paged {
                    toggles.push(group(
                        "Page layout",
                        vec![
                            chip(
                                "dlg-single".into(),
                                "Single",
                                page_layout_pref == crate::store::PageLayout::Single,
                            )
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.set_page_layout(
                                        crate::store::PageLayout::Single,
                                        window,
                                        cx,
                                    );
                                },
                            )),
                            chip(
                                "dlg-double".into(),
                                "Double",
                                page_layout_pref == crate::store::PageLayout::Double,
                            )
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.set_page_layout(
                                        crate::store::PageLayout::Double,
                                        window,
                                        cx,
                                    );
                                },
                            )),
                            chip(
                                "dlg-auto-layout".into(),
                                "Automatic",
                                page_layout_pref == crate::store::PageLayout::Automatic,
                            )
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.set_page_layout(
                                        crate::store::PageLayout::Automatic,
                                        window,
                                        cx,
                                    );
                                },
                            )),
                        ],
                    ));
                    if self.double_page {
                        toggles.push(group(
                            "Spread alignment",
                            vec![
                                chip("dlg-shift-prev".into(), "Shift −1", false).on_click(
                                    cx.listener(|this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.step_single(-1, window, cx);
                                    }),
                                ),
                                chip("dlg-shift-next".into(), "Shift +1", false).on_click(
                                    cx.listener(|this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.step_single(1, window, cx);
                                    }),
                                ),
                            ],
                        ));
                    }
                    if page_layout_pref != crate::store::PageLayout::Single {
                        let inv_chips = [(false, "Off"), (true, "On")]
                            .into_iter()
                            .enumerate()
                            .map(|(i, (on, label))| {
                                chip(("dlg-inv-double", i).into(), label, invert_double == on)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.store.update(cx, |s, cx| {
                                            s.edit_prefs(cx, |p| p.invert_double_pages = on)
                                        });
                                        cx.notify();
                                    }))
                            })
                            .collect();
                        toggles.push(group("Invert double pages", inv_chips));
                    }
                }
                let crop_chips = [(false, "Off"), (true, "On")]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (on, label))| {
                        chip(("dlg-crop", i).into(), label, crop_on == on).on_click(cx.listener(
                            move |this, _, window, cx| {
                                cx.stop_propagation();
                                let paged = this.mode == Mode::Paged;
                                this.store.update(cx, |s, cx| {
                                    s.edit_prefs(cx, |p| {
                                        if paged {
                                            p.crop_borders_paged = on;
                                        } else {
                                            p.crop_borders_vertical = on;
                                        }
                                    })
                                });
                                this.reload_pages(window, cx);
                                cx.notify();
                            },
                        ))
                    })
                    .collect();
                toggles.push(group("Crop borders", crop_chips));
                if paged {
                    let split_chips = [(false, "Off"), (true, "On")]
                        .into_iter()
                        .enumerate()
                        .map(|(i, (on, label))| {
                            chip(("dlg-split", i).into(), label, split_wide == on).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.store.update(cx, |s, cx| {
                                        s.edit_prefs(cx, |p| p.split_wide_pages = on)
                                    });
                                    this.split_second = false;
                                    cx.notify();
                                }),
                            )
                        })
                        .collect();
                    toggles.push(group("Split wide pages", split_chips));
                    if split_wide {
                        let order_chips = [(false, "Normal"), (true, "Inverted")]
                            .into_iter()
                            .enumerate()
                            .map(|(i, (inv, label))| {
                                chip(("dlg-split-inv", i).into(), label, split_invert == inv)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.store.update(cx, |s, cx| {
                                            s.edit_prefs(cx, |p| p.split_wide_invert = inv)
                                        });
                                        cx.notify();
                                    }))
                            })
                            .collect();
                        toggles.push(group("Split order", order_chips));
                    }
                    let transition_chips = [(false, "Off"), (true, "On")]
                        .into_iter()
                        .enumerate()
                        .map(|(i, (on, label))| {
                            chip(("dlg-page-trans", i).into(), label, page_transitions == on)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.store.update(cx, |s, cx| {
                                        s.edit_prefs(cx, |p| p.page_transitions = on)
                                    });
                                    cx.notify();
                                }))
                        })
                        .collect();
                    toggles.push(group("Animate page transitions", transition_chips));
                } else {
                    let wt_split_chips = [(false, "Off"), (true, "On")]
                        .into_iter()
                        .enumerate()
                        .map(|(i, (on, label))| {
                            chip(("dlg-wt-split", i).into(), label, split_wide_vertical == on)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.store.update(cx, |s, cx| {
                                        s.edit_prefs(cx, |p| p.split_wide_vertical = on)
                                    });
                                    this.strip.remeasure();
                                    cx.notify();
                                }))
                        })
                        .collect();
                    toggles.push(group("Split wide pages", wt_split_chips));
                    if split_wide_vertical {
                        let wt_inv_chips = [(false, "Normal"), (true, "Inverted")]
                            .into_iter()
                            .enumerate()
                            .map(|(i, (inv, label))| {
                                chip(
                                    ("dlg-wt-split-inv", i).into(),
                                    label,
                                    split_wide_vertical_invert == inv,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.store.update(cx, |s, cx| {
                                            s.edit_prefs(cx, |p| p.split_wide_vertical_invert = inv)
                                        });
                                        this.strip.remeasure();
                                        cx.notify();
                                    },
                                ))
                            })
                            .collect();
                        toggles.push(group("Split order", wt_inv_chips));
                    }
                    let wt_dtap_chips = [(false, "Off"), (true, "On")]
                        .into_iter()
                        .enumerate()
                        .map(|(i, (on, label))| {
                            chip(
                                ("dlg-wt-dtap", i).into(),
                                label,
                                webtoon_double_tap_zoom == on,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.store.update(cx, |s, cx| {
                                        s.edit_prefs(cx, |p| p.webtoon_double_tap_zoom = on)
                                    });
                                    cx.notify();
                                },
                            ))
                        })
                        .collect();
                    toggles.push(group("Double-tap zoom", wt_dtap_chips));
                    let wt_no_zoom_out_chips = [(false, "Off"), (true, "On")]
                        .into_iter()
                        .enumerate()
                        .map(|(i, (on, label))| {
                            chip(
                                ("dlg-wt-no-zoom-out", i).into(),
                                label,
                                webtoon_disable_zoom_out == on,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.store.update(cx, |s, cx| {
                                        s.edit_prefs(cx, |p| p.webtoon_disable_zoom_out = on)
                                    });
                                    if on && this.mode == Mode::Vertical && this.zoom < 1.0 {
                                        this.set_zoom(1.0, cx);
                                    }
                                    cx.notify();
                                },
                            ))
                        })
                        .collect();
                    toggles.push(group("Disable zoom out", wt_no_zoom_out_chips));
                }
                let detect_wt_chips = [(false, "Off"), (true, "On")]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (on, label))| {
                        chip(("dlg-detect-wt", i).into(), label, detect_webtoons == on).on_click(
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.store.update(cx, |s, cx| {
                                    s.edit_prefs(cx, |p| p.detect_webtoons = on)
                                });
                                cx.notify();
                            }),
                        )
                    })
                    .collect();
                toggles.push(group("Detect webtoons", detect_wt_chips));
                col = col.child(compact_grid(toggles));
                if show_gap {
                    let gap_chips = PAGE_GAPS
                        .into_iter()
                        .map(|(value, label)| {
                            chip(
                                ("dlg-gap", value as usize).into(),
                                label,
                                self.page_gap == value,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.set_page_gap(value, cx);
                                },
                            ))
                        })
                        .collect();
                    col = col.child(group("Page spacing", gap_chips));
                }
                if paged {
                    let scale_chips = [
                        (crate::store::ImageScale::FitScreen, "Fit screen"),
                        (crate::store::ImageScale::FitWidth, "Fit width"),
                        (crate::store::ImageScale::FitHeight, "Fit height"),
                        (crate::store::ImageScale::Original, "Original"),
                    ]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (scale, label))| {
                        chip(("dlg-scale", i).into(), label, image_scale == scale).on_click(
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.store.update(cx, |s, cx| {
                                    s.edit_prefs(cx, |p| p.image_scale = scale)
                                });
                                this.pan = initial_pan(zoom_start, this.rtl);
                                this.reload_pages(window, cx);
                                cx.notify();
                            }),
                        )
                    })
                    .collect();
                    col = col.child(group("Image scale", scale_chips));
                    let zoom_chips = [
                        (crate::store::ZoomStartPosition::Automatic, "Automatic"),
                        (crate::store::ZoomStartPosition::Left, "Left"),
                        (crate::store::ZoomStartPosition::Right, "Right"),
                        (crate::store::ZoomStartPosition::Center, "Center"),
                    ]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (pos, label))| {
                        chip(("dlg-zoom-start", i).into(), label, zoom_start == pos).on_click(
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.store
                                    .update(cx, |s, cx| s.edit_prefs(cx, |p| p.zoom_start = pos));
                                this.pan = initial_pan(pos, this.rtl);
                                cx.notify();
                            }),
                        )
                    })
                    .collect();
                    col = col.child(group("Zoom start", zoom_chips));
                } else {
                    let padding_chips = [
                        (0u8, "0%"),
                        (5, "5%"),
                        (10, "10%"),
                        (15, "15%"),
                        (20, "20%"),
                        (25, "25%"),
                    ]
                    .into_iter()
                    .map(|(pct, label)| {
                        chip(("dlg-pad", pct as usize).into(), label, side_padding == pct).on_click(
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.store.update(cx, |s, cx| {
                                    s.edit_prefs(cx, |p| p.webtoon_side_padding = pct)
                                });
                                this.strip.remeasure();
                                this.reload_pages(window, cx);
                                cx.notify();
                            }),
                        )
                    })
                    .collect();
                    col = col.child(group("Side padding", padding_chips));
                }
                col
            }
            SettingsTab::Controls => {
                let tap_chips = [
                    (crate::store::TapZonePreset::RightAndLeft, "Right & left"),
                    (crate::store::TapZonePreset::Edge, "Edge"),
                    (crate::store::TapZonePreset::LShaped, "L-shaped"),
                    (crate::store::TapZonePreset::Kindle, "Kindle"),
                    (crate::store::TapZonePreset::Disabled, "Disabled"),
                    (crate::store::TapZonePreset::Custom, "Custom"),
                ]
                .into_iter()
                .enumerate()
                .map(|(i, (preset, label))| {
                    chip(("dlg-tap", i).into(), label, cur_tap == preset).on_click(cx.listener(
                        move |this, _, _, cx| {
                            cx.stop_propagation();
                            let paged = this.mode == Mode::Paged;
                            this.store.update(cx, |s, cx| {
                                s.edit_prefs(cx, |p| {
                                    if paged {
                                        p.tap_zones = preset;
                                    } else {
                                        p.vertical_tap_zones = Some(preset);
                                    }
                                    p.tap_zones_seen =
                                        preset == crate::store::TapZonePreset::Disabled;
                                })
                            });
                            this.tap_hint = preset != crate::store::TapZonePreset::Disabled;
                            cx.notify();
                        },
                    ))
                })
                .collect();
                let invert_chips = [
                    (crate::store::TapInvert::None, "None"),
                    (crate::store::TapInvert::Horizontal, "Horizontal"),
                    (crate::store::TapInvert::Vertical, "Vertical"),
                    (crate::store::TapInvert::Both, "Both"),
                ]
                .into_iter()
                .enumerate()
                .map(|(i, (inv, label))| {
                    chip(("dlg-tap-inv", i).into(), label, cur_invert == inv).on_click(cx.listener(
                        move |this, _, _, cx| {
                            cx.stop_propagation();
                            let paged = this.mode == Mode::Paged;
                            this.store.update(cx, |s, cx| {
                                s.edit_prefs(cx, |p| {
                                    if paged {
                                        p.tap_invert = inv;
                                    } else {
                                        p.vertical_tap_invert = inv;
                                    }
                                })
                            });
                            this.tap_hint = cur_tap != crate::store::TapZonePreset::Disabled;
                            cx.notify();
                        },
                    ))
                })
                .collect();
                let show_chips = [(false, "Off"), (true, "On")]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (on, label))| {
                        chip(("dlg-tap-show", i).into(), label, tap_always == on).on_click(
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.store.update(cx, |s, cx| {
                                    s.edit_prefs(cx, |p| p.tap_zones_always_show = on)
                                });
                                cx.notify();
                            }),
                        )
                    })
                    .collect();
                let mut toggles = vec![
                    group(
                        "Custom tap zones",
                        vec![
                            chip("dlg-tap-edit".into(), "Edit zones on the page", false).on_click(
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.open_tap_editor(cx);
                                }),
                            ),
                        ],
                    ),
                    group("Show tap zones on open", show_chips),
                    group(
                        "Long tap menu",
                        [(false, "Off"), (true, "On")]
                            .into_iter()
                            .enumerate()
                            .map(|(i, (on, label))| {
                                chip(("dlg-long-tap", i).into(), label, long_tap_menu == on)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.store.update(cx, |s, cx| {
                                            s.edit_prefs(cx, |p| p.long_tap_menu = on)
                                        });
                                        cx.notify();
                                    }))
                            })
                            .collect(),
                    ),
                ];
                if paged {
                    let wheel_chips = [(false, "Off"), (true, "On")]
                        .into_iter()
                        .enumerate()
                        .map(|(i, (on, label))| {
                            chip(("dlg-wheel-turn", i).into(), label, wheel_turn == on).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.store.update(cx, |s, cx| {
                                        s.edit_prefs(cx, |p| p.wheel_turn_pages = on)
                                    });
                                    cx.notify();
                                }),
                            )
                        })
                        .collect();
                    toggles.push(group("Scroll wheel turns pages", wheel_chips));
                    if wheel_turn {
                        let wheel_invert_chips = [(false, "Off"), (true, "On")]
                            .into_iter()
                            .enumerate()
                            .map(|(i, (on, label))| {
                                chip(("dlg-wheel-invert", i).into(), label, wheel_invert == on)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.store.update(cx, |s, cx| {
                                            s.edit_prefs(cx, |p| p.wheel_turn_invert = on)
                                        });
                                        cx.notify();
                                    }))
                            })
                            .collect();
                        toggles.push(group("Invert scroll wheel", wheel_invert_chips));
                    }
                }
                if paged {
                    let nav_pan_chips = [(false, "Off"), (true, "On")]
                        .into_iter()
                        .enumerate()
                        .map(|(i, (on, label))| {
                            chip(("dlg-nav-pan", i).into(), label, nav_to_pan == on).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.store.update(cx, |s, cx| {
                                        s.edit_prefs(cx, |p| p.navigate_to_pan = on)
                                    });
                                    cx.notify();
                                }),
                            )
                        })
                        .collect();
                    toggles.push(group("Navigate to pan", nav_pan_chips));
                }
                let zoom_speed_chips = [
                    (crate::store::DoubleTapAnimSpeed::Normal, "Normal"),
                    (crate::store::DoubleTapAnimSpeed::Fast, "Fast"),
                    (crate::store::DoubleTapAnimSpeed::Off, "None"),
                ]
                .into_iter()
                .enumerate()
                .map(|(i, (speed, label))| {
                    chip(
                        ("dlg-zoom-speed", i).into(),
                        label,
                        zoom_anim_speed == speed,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.store.update(cx, |s, cx| {
                            s.edit_prefs(cx, |p| p.double_tap_anim_speed = speed)
                        });
                        cx.notify();
                    }))
                })
                .collect();
                toggles.push(group("Double-tap zoom speed", zoom_speed_chips));
                toggles.push(group(
                    "Skip chapters",
                    vec![
                        chip("dlg-skip-read".into(), "Read", skip_read).on_click(cx.listener(
                            |this, _, _, cx| {
                                cx.stop_propagation();
                                this.store.update(cx, |s, cx| {
                                    s.edit_prefs(cx, |p| p.skip_read = !p.skip_read)
                                });
                                cx.notify();
                            },
                        )),
                        chip("dlg-skip-filtered".into(), "Filtered", skip_filtered).on_click(
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.store.update(cx, |s, cx| {
                                    s.edit_prefs(cx, |p| p.skip_filtered = !p.skip_filtered)
                                });
                                cx.notify();
                            }),
                        ),
                        chip("dlg-skip-dupe".into(), "Duplicates", skip_dupe).on_click(
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.store.update(cx, |s, cx| {
                                    s.edit_prefs(cx, |p| p.skip_dupe = !p.skip_dupe)
                                });
                                cx.notify();
                            }),
                        ),
                    ],
                ));
                let auto_scroll_chips = [(false, "Off"), (true, "On")]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (on, label))| {
                        chip(("dlg-autoscroll", i).into(), label, self.auto_scroll == on).on_click(
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                if this.auto_scroll != on {
                                    this.set_auto_scroll(on, window, cx);
                                }
                            }),
                        )
                    })
                    .collect();
                toggles.push(group("Auto-scroll", auto_scroll_chips));
                let smooth_scroll_chips = [(false, "Off"), (true, "On")]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (on, label))| {
                        chip(
                            ("dlg-smooth-autoscroll", i).into(),
                            label,
                            smooth_auto_scroll == on,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.store.update(cx, |s, cx| {
                                s.edit_prefs(cx, |p| p.smooth_auto_scroll = on)
                            });
                            cx.notify();
                        }))
                    })
                    .collect();
                toggles.push(group("Smooth auto-scroll", smooth_scroll_chips));
                let wheel_sens = prefs.wheel_sensitivity();
                let e_auto = cx.entity().downgrade();
                let autoscroll_slider = crate::slider::slider(
                    "dlg-autoscroll-speed",
                    "Auto-scroll interval",
                    autoscroll_tenths as i32,
                    5,
                    150,
                    false,
                    crate::theme().primary,
                    format!("{:.1}s", autoscroll_tenths as f32 / 10.0),
                    self.slider_drag.clone(),
                    Rc::new(move |v, _, cx| {
                        let tenths = v.clamp(5, 150) as u8;
                        let _ = e_auto.update(cx, |this, cx| {
                            this.store.update(cx, |s, cx| {
                                s.edit_prefs(cx, |p| p.autoscroll_interval_tenths = tenths)
                            });
                            cx.notify();
                        });
                    }),
                    None,
                );
                div()
                    .flex()
                    .flex_col()
                    .gap(crate::u(16.))
                    .child(group(
                        if paged {
                            "Tap zones (paged)"
                        } else {
                            "Tap zones (long strip)"
                        },
                        tap_chips,
                    ))
                    .child(group("Invert tap zones", invert_chips))
                    .child(compact_grid(toggles))
                    .child(autoscroll_slider)
                    .when(paged && wheel_turn, |d| {
                        let e = cx.entity().downgrade();
                        d.child(crate::slider::slider(
                            "dlg-wheel-sens",
                            "Scroll wheel sensitivity",
                            wheel_sens as i32,
                            25,
                            200,
                            false,
                            crate::theme().primary,
                            format!("{wheel_sens}%"),
                            self.slider_drag.clone(),
                            Rc::new(move |v, _, cx| {
                                let sens = v.clamp(25, 200) as u8;
                                let _ = e.update(cx, |this, cx| {
                                    this.store.update(cx, |s, cx| {
                                        s.edit_prefs(cx, |p| p.wheel_turn_sensitivity = sens)
                                    });
                                    cx.notify();
                                });
                            }),
                            None,
                        ))
                    })
            }
            SettingsTab::Display => {
                let pos_chips = [
                    (crate::store::ScrubberPosition::Auto, "Auto"),
                    (crate::store::ScrubberPosition::Bottom, "Bottom"),
                    (crate::store::ScrubberPosition::Left, "Left"),
                    (crate::store::ScrubberPosition::Right, "Right"),
                ]
                .into_iter()
                .enumerate()
                .map(|(i, (pos, label))| {
                    chip(("dlg-scrubber-pos", i).into(), label, scrubber_pos == pos).on_click(
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.store.update(cx, |s, cx| {
                                s.edit_prefs(cx, |p| p.scrubber_position = pos)
                            });
                            cx.notify();
                        }),
                    )
                })
                .collect();
                let mut col = div()
                    .flex()
                    .flex_col()
                    .gap(crate::u(16.))
                    .child(group("Scrubber position", pos_chips));
                if scrubber_pos != crate::store::ScrubberPosition::Bottom {
                    let height_chips = [
                        (50u8, "50%"),
                        (65, "65%"),
                        (75, "75%"),
                        (90, "90%"),
                        (100, "100%"),
                    ]
                    .into_iter()
                    .map(|(pct, label)| {
                        chip(
                            ("dlg-scrubber-h", pct as usize).into(),
                            label,
                            scrubber_height == pct,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.store.update(cx, |s, cx| {
                                s.edit_prefs(cx, |p| p.scrubber_height_pct = pct)
                            });
                            cx.notify();
                        }))
                    })
                    .collect();
                    col = col.child(group("Scrubber height", height_chips));
                }
                let bar_chips = bar_buttons
                    .into_iter()
                    .enumerate()
                    .map(|(i, (btn, label, visible))| {
                        chip(("dlg-bar", i).into(), label, visible).on_click(cx.listener(
                            move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.store.update(cx, |s, cx| {
                                    s.edit_prefs(cx, |p| {
                                        if let Some(pos) =
                                            p.reader_bar_hidden.iter().position(|b| *b == btn)
                                        {
                                            p.reader_bar_hidden.remove(pos);
                                        } else {
                                            p.reader_bar_hidden.push(btn);
                                        }
                                    })
                                });
                                cx.notify();
                            },
                        ))
                    })
                    .collect();
                let bar_pos_chips = [
                    (crate::store::ReaderBarPosition::Bottom, "Bottom"),
                    (crate::store::ReaderBarPosition::Top, "Top"),
                    (crate::store::ReaderBarPosition::Left, "Left"),
                    (crate::store::ReaderBarPosition::Right, "Right"),
                ]
                .into_iter()
                .enumerate()
                .map(|(i, (pos, label))| {
                    chip(("dlg-bar-pos", i).into(), label, bar_pos == pos).on_click(cx.listener(
                        move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.store.update(cx, |s, cx| {
                                s.edit_prefs(cx, |p| p.set_reader_bar_position(pos))
                            });
                            cx.notify();
                        },
                    ))
                })
                .collect();
                col = col.child(group("Bottom bar position", bar_pos_chips));
                let (bar_w_min, bar_w_max, bar_h_min, bar_h_max) =
                    crate::store::reader_bar_size_bounds(bar_pos);
                let bar_w_in_range = bar_w >= bar_w_min && bar_w <= bar_w_max;
                let bar_h_in_range = bar_h >= bar_h_min && bar_h <= bar_h_max;
                let (disp_w, disp_h) = (
                    if bar_w_in_range { bar_w } else { 0 },
                    if bar_h_in_range { bar_h } else { 0 },
                );
                let size_summary = crate::store::format_reader_bar_size(disp_w, disp_h);
                let size_header = div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(crate::u(12.))
                            .text_color(rgb(crate::theme().on_surface_variant))
                            .child("Bottom bar size"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(crate::u(8.))
                            .child(
                                div()
                                    .font_family(crate::fonts::mono())
                                    .text_size(crate::u(12.))
                                    .text_color(rgb(crate::theme().on_surface_variant))
                                    .child(size_summary),
                            )
                            .when(disp_w > 0 || disp_h > 0, |d| {
                                d.child(chip("dlg-bar-size-reset".into(), "Auto", false).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.store.update(cx, |s, cx| {
                                            s.edit_prefs(cx, |p| p.reset_reader_bar_size())
                                        });
                                        cx.notify();
                                    }),
                                ))
                            }),
                    );
                let e_w = cx.entity().downgrade();
                let w_slider = crate::slider::slider(
                    "dlg-bar-w",
                    "Width",
                    if bar_w_in_range {
                        bar_w as i32
                    } else {
                        bar_w_min as i32
                    },
                    bar_w_min as i32,
                    bar_w_max as i32,
                    false,
                    crate::theme().primary,
                    if bar_w_in_range {
                        format!("{bar_w} px")
                    } else {
                        "Auto".into()
                    },
                    self.slider_drag.clone(),
                    Rc::new(move |v, _, cx| {
                        let snapped =
                            crate::store::snap_reader_bar_width(v).clamp(bar_w_min, bar_w_max);
                        let _ = e_w.update(cx, |this, cx| {
                            this.store.update(cx, |s, cx| {
                                s.edit_prefs(cx, |p| p.set_reader_bar_width(snapped))
                            });
                            cx.notify();
                        });
                    }),
                    None,
                );
                let e_h = cx.entity().downgrade();
                let h_slider = crate::slider::slider(
                    "dlg-bar-h",
                    "Height",
                    if bar_h_in_range {
                        bar_h as i32
                    } else {
                        bar_h_min as i32
                    },
                    bar_h_min as i32,
                    bar_h_max as i32,
                    false,
                    crate::theme().primary,
                    if bar_h_in_range {
                        format!("{bar_h} px")
                    } else {
                        "Auto".into()
                    },
                    self.slider_drag.clone(),
                    Rc::new(move |v, _, cx| {
                        let snapped =
                            crate::store::snap_reader_bar_height(v).clamp(bar_h_min, bar_h_max);
                        let _ = e_h.update(cx, |this, cx| {
                            this.store.update(cx, |s, cx| {
                                s.edit_prefs(cx, |p| p.set_reader_bar_height(snapped))
                            });
                            cx.notify();
                        });
                    }),
                    None,
                );
                col = col.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(crate::u(8.))
                        .child(size_header)
                        .child(w_slider)
                        .child(h_slider),
                );
                col = col.child(group("Bottom bar", bar_chips));
                let bg_chips = [
                    (crate::store::ReaderBackground::Theme, "Theme"),
                    (crate::store::ReaderBackground::Black, "Black"),
                    (crate::store::ReaderBackground::Gray, "Gray"),
                    (crate::store::ReaderBackground::White, "White"),
                    (crate::store::ReaderBackground::Automatic, "Automatic"),
                ]
                .into_iter()
                .enumerate()
                .map(|(i, (bg, label))| {
                    chip(("dlg-bg", i).into(), label, reader_background == bg).on_click(
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.store
                                .update(cx, |s, cx| s.edit_prefs(cx, |p| p.reader_background = bg));
                            cx.notify();
                        }),
                    )
                })
                .collect();
                col = col.child(group("Background", bg_chips));
                let awake_chips = [(false, "Off"), (true, "On")]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (on, label))| {
                        chip(("dlg-awake", i).into(), label, keep_on == on).on_click(cx.listener(
                            move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.store.update(cx, |s, cx| {
                                    s.edit_prefs(cx, |p| p.allow_screen_sleep = !on)
                                });
                                this.keep_awake(on, cx);
                                cx.notify();
                            },
                        ))
                    })
                    .collect();
                let fullscreen_chips = [(false, "Off"), (true, "On")]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (on, label))| {
                        chip(("dlg-fullscreen", i).into(), label, reader_fullscreen == on).on_click(
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.store.update(cx, |s, cx| {
                                    s.edit_prefs(cx, |p| p.reader_fullscreen = on)
                                });
                                if window.is_fullscreen() != on {
                                    window.toggle_fullscreen();
                                }
                                cx.notify();
                            }),
                        )
                    })
                    .collect();
                let page_num_chips = [(false, "Off"), (true, "On")]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (on, label))| {
                        chip(("dlg-page-num", i).into(), label, show_page_number == on).on_click(
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.store.update(cx, |s, cx| {
                                    s.edit_prefs(cx, |p| p.show_page_number = on)
                                });
                                cx.notify();
                            }),
                        )
                    })
                    .collect();
                let flash_chips = [(false, "Off"), (true, "On")]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (on, label))| {
                        chip(("dlg-flash", i).into(), label, flash_on == on).on_click(cx.listener(
                            move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.store.update(cx, |s, cx| {
                                    s.edit_prefs(cx, |p| p.flash_on_page_change = on)
                                });
                                cx.notify();
                            },
                        ))
                    })
                    .collect();
                let ch_transition_chips = [(false, "Off"), (true, "On")]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (on, label))| {
                        chip(
                            ("dlg-ch-trans", i).into(),
                            label,
                            show_chapter_transition == on,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.store.update(cx, |s, cx| {
                                s.edit_prefs(cx, |p| p.show_chapter_transition = on)
                            });
                            cx.notify();
                        }))
                    })
                    .collect();
                let show_mode_chips = [(false, "Off"), (true, "On")]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (on, label))| {
                        chip(("dlg-show-mode", i).into(), label, show_reading_mode == on).on_click(
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.store.update(cx, |s, cx| {
                                    s.edit_prefs(cx, |p| p.show_reading_mode = on)
                                });
                                cx.notify();
                            }),
                        )
                    })
                    .collect();
                let folder_chips = [(false, "Off"), (true, "On")]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (on, label))| {
                        chip(
                            ("dlg-folder-manga", i).into(),
                            label,
                            folder_per_manga == on,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.store
                                .update(cx, |s, cx| s.edit_prefs(cx, |p| p.folder_per_manga = on));
                            cx.notify();
                        }))
                    })
                    .collect();
                col = col.child(compact_grid(vec![
                    group("Keep screen on", awake_chips),
                    group("Fullscreen on open", fullscreen_chips),
                    group("Show page number", page_num_chips),
                    group("E-ink flash", flash_chips),
                    group("Chapter transitions", ch_transition_chips),
                    group("Show reading mode", show_mode_chips),
                    group("Folder per manga", folder_chips),
                ]));
                {
                    let e_pre = cx.entity().downgrade();
                    col = col.child(crate::slider::slider(
                        "dlg-preload-size",
                        "Page preload amount",
                        preload_size as i32,
                        4,
                        20,
                        false,
                        crate::theme().primary,
                        format!("{preload_size} pages"),
                        self.slider_drag.clone(),
                        Rc::new(move |v, _, cx| {
                            let count = v.clamp(4, 20) as u8;
                            let _ = e_pre.update(cx, |this, cx| {
                                this.store.update(cx, |s, cx| {
                                    s.edit_prefs(cx, |p| p.preload_size = count)
                                });
                                cx.notify();
                            });
                        }),
                        None,
                    ));
                }
                if show_page_number {
                    let page_num_pos_chips = [
                        (crate::store::PageNumberPosition::BottomLeft, "Bottom left"),
                        (
                            crate::store::PageNumberPosition::BottomCenter,
                            "Bottom center",
                        ),
                        (
                            crate::store::PageNumberPosition::BottomRight,
                            "Bottom right",
                        ),
                        (crate::store::PageNumberPosition::TopLeft, "Top left"),
                        (crate::store::PageNumberPosition::TopCenter, "Top center"),
                        (crate::store::PageNumberPosition::TopRight, "Top right"),
                    ]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (pos, label))| {
                        chip(
                            ("dlg-page-num-pos", i).into(),
                            label,
                            page_number_pos == pos,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.store.update(cx, |s, cx| {
                                s.edit_prefs(cx, |p| p.page_number_position = pos)
                            });
                            cx.notify();
                        }))
                    })
                    .collect();
                    col = col.child(group("Page number position", page_num_pos_chips));
                }
                if flash_on {
                    let dur_chips = [
                        (100u32, "100ms"),
                        (250, "250ms"),
                        (500, "500ms"),
                        (750, "750ms"),
                        (1000, "1000ms"),
                    ]
                    .into_iter()
                    .map(|(ms, label)| {
                        chip(
                            ("dlg-flash-dur", ms as usize).into(),
                            label,
                            flash_duration == ms,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.store
                                .update(cx, |s, cx| s.edit_prefs(cx, |p| p.flash_duration_ms = ms));
                            cx.notify();
                        }))
                    })
                    .collect();
                    let int_chips = [
                        (1u32, "Every 1"),
                        (2, "Every 2"),
                        (3, "Every 3"),
                        (5, "Every 5"),
                        (10, "Every 10"),
                    ]
                    .into_iter()
                    .map(|(n, label)| {
                        chip(
                            ("dlg-flash-int", n as usize).into(),
                            label,
                            flash_interval == n,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.store
                                .update(cx, |s, cx| s.edit_prefs(cx, |p| p.flash_interval = n));
                            cx.notify();
                        }))
                    })
                    .collect();
                    let col_chips = [
                        (crate::store::FlashColor::Black, "Black"),
                        (crate::store::FlashColor::White, "White"),
                        (crate::store::FlashColor::WhiteAndBlack, "White & Black"),
                    ]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (c, label))| {
                        chip(("dlg-flash-col", i).into(), label, flash_color == c).on_click(
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.store
                                    .update(cx, |s, cx| s.edit_prefs(cx, |p| p.flash_color = c));
                                cx.notify();
                            }),
                        )
                    })
                    .collect();
                    col = col
                        .child(group("Flash duration", dur_chips))
                        .child(group("Flash interval", int_chips))
                        .child(group("Flash color", col_chips));
                }
                col
            }
            SettingsTab::ColorFilter => {
                let bool_group =
                    |id: &'static str,
                     title: &'static str,
                     on: bool,
                     f: fn(&mut crate::store::Prefs, bool)| {
                        let chips = [(false, "Off"), (true, "On")]
                            .into_iter()
                            .enumerate()
                            .map(|(i, (val, label))| {
                                chip((id, i).into(), label, on == val).on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.store
                                            .update(cx, |s, cx| s.edit_prefs(cx, |p| f(p, val)));
                                        this.sync_pixel_filter(window, cx);
                                        cx.notify();
                                    },
                                ))
                            })
                            .collect();
                        group(title, chips)
                    };
                let mut col = div()
                    .flex()
                    .flex_col()
                    .gap(crate::u(14.))
                    .child(compact_grid(vec![
                        bool_group(
                            "dlg-cb",
                            "Custom brightness",
                            filter.custom_brightness,
                            |p, on| p.reader_filter.custom_brightness = on,
                        ),
                        bool_group("dlg-cf", "Color filter", filter.enabled, |p, on| {
                            p.reader_filter.enabled = on;
                            if on
                                && (
                                    p.reader_filter.r,
                                    p.reader_filter.g,
                                    p.reader_filter.b,
                                    p.reader_filter.a,
                                ) == (0, 0, 0, 0)
                            {
                                (
                                    p.reader_filter.r,
                                    p.reader_filter.g,
                                    p.reader_filter.b,
                                    p.reader_filter.a,
                                ) = (255, 170, 68, 36);
                            }
                        }),
                        bool_group("dlg-gs", "Grayscale", filter.grayscale, |p, on| {
                            p.reader_filter.grayscale = on
                        }),
                        bool_group("dlg-inv", "Invert colors", filter.inverted, |p, on| {
                            p.reader_filter.inverted = on
                        }),
                    ]));
                let entity = cx.entity().downgrade();
                let commit: Rc<dyn Fn(&mut Window, &mut gpui::App)> = {
                    let e = entity.clone();
                    Rc::new(move |window, cx| {
                        let _ = e.update(cx, |this, cx| this.sync_pixel_filter(window, cx));
                    })
                };
                if filter.custom_brightness {
                    let e = entity.clone();
                    let label = if filter.brightness == 0 {
                        "0%".to_string()
                    } else {
                        format!("{:+}%", filter.brightness)
                    };
                    col = col.child(crate::slider::slider(
                        "dlg-bright",
                        "Brightness",
                        filter.brightness as i32,
                        -75,
                        100,
                        true,
                        crate::theme().primary,
                        label,
                        self.slider_drag.clone(),
                        Rc::new(move |v, _, cx| {
                            let _ = e.update(cx, |this, cx| {
                                this.store.update(cx, |s, cx| {
                                    s.edit_prefs(cx, |p| {
                                        p.reader_filter.brightness = v.clamp(-75, 100) as i8
                                    })
                                });
                                cx.notify();
                            });
                        }),
                        Some(commit.clone()),
                    ));
                }
                if filter.enabled {
                    let presets = [
                        ("Warm", (255u8, 170u8, 68u8, 36u8)),
                        ("Sepia", (200, 150, 80, 48)),
                        ("Cool", (85, 136, 255, 30)),
                        ("Clear", (0, 0, 0, 0)),
                    ]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (label, rgba))| {
                        let cur = (filter.r, filter.g, filter.b, filter.a);
                        chip(
                            ("dlg-cf-preset", i).into(),
                            label,
                            cur == rgba && rgba != (0, 0, 0, 0),
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.store.update(cx, |s, cx| {
                                    s.edit_prefs(cx, |p| {
                                        (
                                            p.reader_filter.r,
                                            p.reader_filter.g,
                                            p.reader_filter.b,
                                            p.reader_filter.a,
                                        ) = rgba;
                                    })
                                });
                                this.sync_pixel_filter(window, cx);
                                cx.notify();
                            },
                        ))
                    })
                    .collect();
                    let swatch_rgba = ((filter.r as u32) << 24)
                        | ((filter.g as u32) << 16)
                        | ((filter.b as u32) << 8)
                        | (filter.a as u32);
                    col = col.child(
                        div()
                            .flex()
                            .items_end()
                            .justify_between()
                            .gap(crate::u(12.))
                            .child(group("Presets", presets))
                            .child(
                                div()
                                    .w(crate::u(32.))
                                    .h(crate::u(crate::chip_height()))
                                    .rounded(crate::u(8.))
                                    .border_1()
                                    .border_color(rgb(crate::theme().outline))
                                    .bg(gpui::rgba(swatch_rgba)),
                            ),
                    );
                    let make_channel = |id: &'static str,
                                        label: &'static str,
                                        val: u8,
                                        accent: u32,
                                        idx: usize| {
                        let e = entity.clone();
                        crate::slider::slider(
                            id,
                            label,
                            val as i32,
                            0,
                            255,
                            false,
                            accent,
                            val.to_string(),
                            self.slider_drag.clone(),
                            Rc::new(move |v, _, cx| {
                                let byte = v.clamp(0, 255) as u8;
                                let _ = e.update(cx, |this, cx| {
                                    this.store.update(cx, |s, cx| {
                                        s.edit_prefs(cx, |p| match idx {
                                            0 => p.reader_filter.r = byte,
                                            1 => p.reader_filter.g = byte,
                                            2 => p.reader_filter.b = byte,
                                            _ => p.reader_filter.a = byte,
                                        })
                                    });
                                    cx.notify();
                                });
                            }),
                            Some(commit.clone()),
                        )
                    };
                    let r_slider = make_channel("dlg-cf-r", "Red", filter.r, 0xE05252, 0);
                    let g_slider = make_channel("dlg-cf-g", "Green", filter.g, 0x4CAF50, 1);
                    let b_slider = make_channel("dlg-cf-b", "Blue", filter.b, 0x4B8BF5, 2);
                    let a_slider =
                        make_channel("dlg-cf-a", "Alpha", filter.a, crate::theme().primary, 3);
                    if compact_cols >= 2 {
                        col = col
                            .child(
                                div()
                                    .flex()
                                    .gap(crate::u(16.))
                                    .child(div().flex_1().min_w_0().child(r_slider))
                                    .child(div().flex_1().min_w_0().child(g_slider)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap(crate::u(16.))
                                    .child(div().flex_1().min_w_0().child(b_slider))
                                    .child(div().flex_1().min_w_0().child(a_slider)),
                            );
                    } else {
                        col = col
                            .child(r_slider)
                            .child(g_slider)
                            .child(b_slider)
                            .child(a_slider);
                    }
                    let mode_chips = [
                        (crate::store::ColorBlendMode::Default, "Default"),
                        (crate::store::ColorBlendMode::Multiply, "Multiply"),
                        (crate::store::ColorBlendMode::Screen, "Screen"),
                        (crate::store::ColorBlendMode::Overlay, "Overlay"),
                        (crate::store::ColorBlendMode::Lighten, "Lighten"),
                        (crate::store::ColorBlendMode::Darken, "Darken"),
                    ]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (mode, label))| {
                        chip(("dlg-cf-blend", i).into(), label, filter.blend_mode == mode).on_click(
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.store.update(cx, |s, cx| {
                                    s.edit_prefs(cx, |p| p.reader_filter.blend_mode = mode)
                                });
                                this.sync_pixel_filter(window, cx);
                                cx.notify();
                            }),
                        )
                    })
                    .collect();
                    col = col.child(group("Blend mode", mode_chips));
                }
                col
            }
        };
        div()
            .id("reader-settings-scrim")
            .occlude()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .bg(crate::with_alpha(crate::theme().background, 0x88))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.toggle_settings(cx);
            }))
            .child(
                div()
                    .id("reader-settings-card")
                    .occlude()
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .w(crate::u(card_w))
                    .max_w(relative(0.92))
                    .rounded(crate::u(24.))
                    .bg(rgb(crate::theme().surface_container_high))
                    .border_1()
                    .border_color(rgb(crate::theme().outline))
                    .p(crate::u(20.))
                    .flex()
                    .flex_col()
                    .gap(crate::u(16.))
                    .child(
                        div()
                            .occlude()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(crate::u(18.))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(rgb(crate::theme().on_surface))
                                    .child("Reader settings"),
                            )
                            .child(
                                div()
                                    .id("reader-settings-done")
                                    .h(crate::u(32.))
                                    .px(crate::u(12.))
                                    .rounded(crate::u(8.))
                                    .flex()
                                    .items_center()
                                    .text_size(crate::u(13.))
                                    .text_color(rgb(crate::theme().primary))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .cursor_pointer()
                                    .hover(|s| s.bg(rgb(crate::theme().surface_container_highest)))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.toggle_settings(cx);
                                    }))
                                    .child("Done"),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .border_b_1()
                            .border_color(rgb(crate::theme().outline_variant))
                            .flex()
                            .gap(crate::u(6.))
                            .child(tab_btn(
                                "dlg-tab-mode",
                                "Reading mode",
                                SettingsTab::ReadingMode,
                            ))
                            .child(tab_btn(
                                "dlg-tab-controls",
                                "Controls",
                                SettingsTab::Controls,
                            ))
                            .child(tab_btn("dlg-tab-display", "Display", SettingsTab::Display))
                            .child(tab_btn(
                                "dlg-tab-filter",
                                "Color filter",
                                SettingsTab::ColorFilter,
                            )),
                    )
                    .child(
                        div()
                            .relative()
                            .overflow_hidden()
                            .child(
                                div()
                                    .id("reader-settings-body")
                                    .max_h(self.viewport.height * 0.68)
                                    .overflow_x_hidden()
                                    .overflow_y_scroll()
                                    .track_scroll(&self.settings_scroll)
                                    .pr(crate::u(16.))
                                    .child(body),
                            )
                            .child(crate::scrollbar::vertical(
                                "reader-settings-sb",
                                crate::scrollbar::ScrollTarget::Handle(
                                    self.settings_scroll.clone(),
                                ),
                                px(0.),
                            )),
                    ),
            )
            .into_any_element()
    }

    fn chapter_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let current = self.chapter;
        let list = uniform_list(
            "reader-chapters",
            self.chapters.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                range
                    .map(|i| {
                        let name = this.chapters[i]["name"]
                            .as_str()
                            .unwrap_or("Chapter")
                            .to_string();
                        let on = i == current;
                        div()
                            .id(("reader-ch", i))
                            .w_full()
                            .h(crate::u(36.))
                            .px(crate::u(14.))
                            .flex()
                            .items_center()
                            .rounded(crate::u(6.))
                            .cursor_pointer()
                            .text_size(crate::u(13.))
                            .when(on, |d| {
                                d.bg(rgb(crate::theme().surface_container_highest))
                                    .text_color(rgb(crate::theme().on_surface))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                            })
                            .when(!on, |d| {
                                d.text_color(rgb(crate::theme().on_surface_variant))
                                    .hover(|s| {
                                        s.bg(rgb(crate::theme().surface_container_highest))
                                            .text_color(rgb(crate::theme().on_surface))
                                    })
                            })
                            .child(div().truncate().child(name))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.chapter_menu = false;
                                let url = this.chapters[i]["url"].as_str().unwrap_or_default();
                                let page = this
                                    .store
                                    .read(cx)
                                    .get(
                                        &this.source.id,
                                        this.manga["url"].as_str().unwrap_or_default(),
                                    )
                                    .map_or(0, |s| s.resume_page(url));
                                this.open_chapter(i, page, cx);
                                this.show_chrome(Duration::from_secs(3), cx);
                            }))
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.chapter_scroll)
        .size_full();
        div()
            .absolute()
            .bottom(crate::u(84.))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                div()
                    .id("chapter-menu")
                    .occlude()
                    .w(crate::u(420.))
                    .h(crate::u(380.).min(self.viewport.height * 0.6))
                    .p(crate::u(6.))
                    .rounded(crate::u(12.))
                    .bg(rgb(crate::theme().surface_container_high))
                    .border_1()
                    .border_color(rgb(crate::theme().outline))
                    .child(
                        div()
                            .relative()
                            .size_full()
                            .child(div().size_full().pr(crate::u(14.)).child(list))
                            .child(crate::scrollbar::vertical(
                                "reader-chapters-sb",
                                crate::scrollbar::ScrollTarget::Uniform(
                                    self.chapter_scroll.clone(),
                                ),
                                px(0.),
                            )),
                    ),
            )
            .into_any_element()
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ed) = self.tap_editor.as_mut() {
            match ev.keystroke.key.as_str() {
                "escape" => {
                    if ed.drag.is_some() {
                        ed.drag = None;
                    } else {
                        self.tap_editor = None;
                    }
                    cx.notify();
                }
                "delete" | "backspace" => {
                    if let Some(i) = ed.selected.take()
                        && i < ed.rects.len()
                    {
                        ed.rects.remove(i);
                        cx.notify();
                    }
                }
                _ => {}
            }
            return;
        }
        let screen = f32::from(self.viewport.height) * 0.85;
        match (self.mode, ev.keystroke.key.as_str()) {
            (_, "=" | "+") => self.set_zoom(self.zoom + ZOOM_STEP, cx),
            (_, "-") => self.set_zoom(self.zoom - ZOOM_STEP, cx),
            (_, "0") => self.reset_zoom(cx),
            (_, "escape") if self.settings_open => self.toggle_settings(cx),
            (_, "escape") if self.chapter_menu => self.toggle_chapter_menu(cx),
            (_, "escape") => cx.emit(ReaderEvent::Close),
            (_, "v") => self.toggle_mode(window, cx),
            (_, "s") => self.toggle_settings(cx),
            (_, "g") if self.mode == Mode::Vertical || self.double_page => self.cycle_page_gap(cx),
            (_, "a") => self.set_auto_scroll(!self.auto_scroll, window, cx),
            (_, "f") => window.toggle_fullscreen(),
            (_, "b") if !ev.is_held && !ev.keystroke.modifiers.modified() => {
                self.toggle_page_bookmark(cx)
            }
            (_, "w") if !ev.is_held && !ev.keystroke.modifiers.modified() => {
                self.open_in_browser(cx)
            }
            (Mode::Paged, "d") => self.set_double_page(!self.double_page, window, cx),
            (Mode::Paged, "right") if ev.keystroke.modifiers.shift => {
                self.step_single(self.forward(), window, cx)
            }
            (Mode::Paged, "left") if ev.keystroke.modifiers.shift => {
                self.step_single(-self.forward(), window, cx)
            }
            (Mode::Paged, "right") => self.turn(self.forward(), window, cx),
            (Mode::Paged, "left") => self.turn(-self.forward(), window, cx),
            (Mode::Paged, "space" | "pagedown" | "down") => self.turn(1, window, cx),
            (Mode::Paged, "pageup" | "up") => self.turn(-1, window, cx),
            // A held key repeats, and each repeat would open another chapter
            (Mode::Vertical, "left") if !ev.is_held => self.prev_chapter(cx),
            (Mode::Vertical, "right") if !ev.is_held => self.next_chapter(cx),
            (Mode::Vertical, "down") => self.glide_by(KEY_STEP, cx),
            (Mode::Vertical, "up") => self.glide_by(-KEY_STEP, cx),
            (Mode::Vertical, "space" | "pagedown") => self.glide_by(screen, cx),
            (Mode::Vertical, "pageup") => self.glide_by(-screen, cx),
            _ => return,
        }
        // macOS can deliver an unclaimed key again, and leaves full screen on an unclaimed Escape
        cx.stop_propagation();
    }

    fn strip_item(&mut self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let col = self.column_width(cx) * self.zoom;
        if ix >= self.pages.len() {
            let has_next = self.next_skippable(self.chapter, -1, cx).is_some();
            let label = if has_next {
                "Next chapter →"
            } else {
                "You're on the latest chapter"
            };
            let has_prev = self.next_skippable(self.chapter, 1, cx).is_some();
            return div()
                .w_full()
                .pt_12()
                .pb(crate::u(120.))
                .flex()
                .justify_center()
                .gap(crate::u(12.))
                .when(has_prev, |d| {
                    d.child(pill("prev-chapter", "← Previous chapter", false).on_click(
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation(); // a control, not a tap on the page
                            this.prev_chapter(cx)
                        }),
                    ))
                })
                .child(pill("next-chapter", label, has_next).on_click(cx.listener(
                    |this, _, _, cx| {
                        cx.stop_propagation(); // a control, not a tap on the page
                        this.next_chapter(cx)
                    },
                )))
                .into_any_element();
        }
        let (grayscale, split_wide, split_invert) = {
            let p = self.store.read(cx).prefs();
            (
                p.reader_filter.grayscale,
                p.split_wide_vertical,
                p.split_wide_vertical_invert,
            )
        };
        let gap = if ix + 1 < self.pages.len() {
            self.page_gap as f32 * self.zoom
        } else {
            0.
        };
        self.track.laid.insert(ix, self.ratio(ix));
        let body = match self.cache.update(cx, |c, _| c.get(&self.key(ix))) {
            Some(picture) => {
                let (w, h) = picture_size(&picture);
                if split_wide && w > h {
                    let half = (w / 2).max(1);
                    let half_h = col * h as f32 / half as f32;
                    let half_el = |second: bool| {
                        let offset = if split_shows_left(second, self.rtl, split_invert) {
                            0.
                        } else {
                            -col
                        };
                        div()
                            .relative()
                            .w(px(col))
                            .h(px(half_h))
                            .overflow_hidden()
                            .child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .left(px(offset))
                                    .child(picture_element(&picture, col * 2., grayscale)),
                            )
                    };
                    div()
                        .flex()
                        .flex_col()
                        .when(gap > 0., |d| d.gap(px(gap)))
                        .child(half_el(false))
                        .child(half_el(true))
                        .into_any_element()
                } else {
                    picture_element(&picture, col, grayscale).into_any_element()
                }
            }
            None => {
                let failed = self.failed.contains(&ix);
                let slot = self
                    .inflight
                    .contains(&ix)
                    .then(|| self.loading.get(&ix).cloned())
                    .flatten();
                let tall = col * self.ratio(ix);
                // A tall page repeats it so one is always in view
                let notes = if self.ratio(ix) > 3. {
                    (tall / f32::from(self.viewport.height).max(1.)).ceil() as usize
                } else {
                    1
                };
                let note = |n: usize| {
                    div()
                        .id(("page-note", n))
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(crate::u(12.))
                        .items_center()
                        .justify_center()
                        .child(if failed {
                            div()
                                .child(format!("Couldn't load page {}", ix + 1))
                                .into_any_element()
                        } else {
                            spinner(ix, slot.clone())
                        })
                        .when(failed, |d| {
                            d.child(div().id(("retry-page", ix)).child(
                                pill("retry", "Retry", false).on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.retry_page(ix, cx)
                                    },
                                )),
                            ))
                        })
                };
                div()
                    .id(("page-wait", ix))
                    .w(px(col))
                    .h(px(tall))
                    .flex()
                    .flex_col()
                    .text_color(rgb(crate::theme().on_surface_variant))
                    .children((0..notes).map(note))
                    .into_any_element()
            }
        };
        div()
            .w_full()
            .when(gap > 0., |d| d.pb(px(gap)))
            .flex()
            .justify_center()
            .child(
                div()
                    .relative()
                    .flex_none()
                    .left(px(self.pan.x))
                    .child(body),
            )
            .into_any_element()
    }

    /// NANO_DEMO reads forward every 700 ms and logs the image cache, to check memory stays flat.
    fn run_demo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            for step in 0..60 {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(700))
                    .await;
                let Ok(()) = this.update_in(cx, |this, window, cx| {
                    let mb = this.cache.read(cx).used_bytes() as f64 / 1_048_576.;
                    eprintln!(
                        "demo step {step:2}: {:?} chapter {} page {}/{}  cache {mb:.1} MB",
                        this.mode,
                        this.chapter,
                        this.page + 1,
                        this.pages.len()
                    );
                    match this.mode {
                        Mode::Paged => this.go(1, window, cx),
                        Mode::Vertical => {
                            this.strip
                                .scroll_by(px(f32::from(this.viewport.height) * 0.85));
                            cx.notify();
                        }
                    }
                }) else {
                    return;
                };
            }
            eprintln!("demo done");
        })
        .detach();
    }

    fn render_chapter_transition_card(
        &self,
        edge: ChapterTransitionEdge,
        reader_bg: crate::store::ReaderBackground,
        cx: &Context<Self>,
    ) -> (AnyElement, f32, f32) {
        let vw = f32::from(self.viewport.width);
        let card_w = (vw - 32.).clamp(200., 460.);
        let card_h = 260.;
        let auto_bg = self.page_bg.get(&self.page).copied();
        let fg = reader_fg_color(reader_bg, crate::theme().on_surface, auto_bg);
        let muted = reader_fg_color(reader_bg, crate::theme().on_surface_variant, auto_bg);
        let cur = &self.chapters[self.chapter];
        let (target_ix, gap) = self.transition_target_and_gap(edge, cx);
        let target = target_ix.map(|i| &self.chapters[i]);

        let chapter_block = |header: &'static str, ch: &Value| {
            let name = ch["name"].as_str().unwrap_or("Chapter").to_string();
            let scanlator = ch["scanlator"]
                .as_str()
                .unwrap_or_default()
                .trim()
                .to_string();
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(crate::u(4.))
                .child(
                    div()
                        .text_size(crate::u(15.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(fg))
                        .child(header),
                )
                .child(
                    div()
                        .text_size(crate::u(14.))
                        .text_color(rgb(fg))
                        .child(name),
                )
                .when(!scanlator.is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(crate::u(12.))
                            .text_color(rgb(muted))
                            .child(scanlator),
                    )
                })
                .into_any_element()
        };

        let notice_card = |badge: &'static str, accent: u32, text: String| {
            div()
                .w_full()
                .flex()
                .justify_center()
                .child(
                    div()
                        .px(crate::u(16.))
                        .py(crate::u(12.))
                        .rounded(crate::u(12.))
                        .border_1()
                        .border_color(rgb(crate::theme().outline))
                        .bg(rgb(crate::theme().surface_container))
                        .flex()
                        .items_center()
                        .gap(crate::u(12.))
                        .child(
                            div()
                                .w(crate::u(20.))
                                .h(crate::u(20.))
                                .rounded_full()
                                .border_1()
                                .border_color(rgb(accent))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(crate::u(12.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(accent))
                                .child(badge),
                        )
                        .child(
                            div()
                                .text_size(crate::u(14.))
                                .text_color(rgb(crate::theme().on_surface))
                                .child(text),
                        ),
                )
                .into_any_element()
        };

        let gap_msg = if gap == 1 {
            "Missing 1 chapter".to_string()
        } else {
            format!("Missing {gap} chapters")
        };
        let (top_el, bottom_el) = match edge {
            ChapterTransitionEdge::Next => (
                chapter_block("Finished:", cur),
                match target {
                    Some(t) => chapter_block("Next:", t),
                    None => notice_card(
                        "i",
                        crate::theme().primary,
                        "There's no next chapter".to_string(),
                    ),
                },
            ),
            ChapterTransitionEdge::Prev => (
                match target {
                    Some(t) => chapter_block("Previous:", t),
                    None => notice_card(
                        "i",
                        crate::theme().primary,
                        "There's no previous chapter".to_string(),
                    ),
                },
                chapter_block("Current:", cur),
            ),
        };

        let el = div()
            .w(px(card_w))
            .px(crate::u(24.))
            .py(crate::u(20.))
            .flex()
            .flex_col()
            .gap(crate::u(20.))
            .child(top_el)
            .when(target.is_some() && gap > 0, |d| {
                d.child(notice_card("!", crate::theme().warning, gap_msg))
            })
            .child(bottom_el)
            .into_any_element();
        (el, card_w, card_h)
    }

    fn render_paged_item(
        &self,
        item: PagedItem,
        grayscale: bool,
        reader_bg: crate::store::ReaderBackground,
        cx: &mut Context<Self>,
    ) -> Option<(AnyElement, f32, f32)> {
        match item {
            PagedItem::Page(slot) => self.render_paged_slot(slot, grayscale, cx),
            PagedItem::PrevTransition => Some(self.render_chapter_transition_card(
                ChapterTransitionEdge::Prev,
                reader_bg,
                cx,
            )),
            PagedItem::NextTransition => Some(self.render_chapter_transition_card(
                ChapterTransitionEdge::Next,
                reader_bg,
                cx,
            )),
        }
    }

    fn render_paged_slot(
        &self,
        slot: PageSlot,
        grayscale: bool,
        cx: &mut Context<Self>,
    ) -> Option<(AnyElement, f32, f32)> {
        if slot.page >= self.pages.len() {
            return None;
        }
        let first = self.cache.update(cx, |c, _| c.get(&self.key(slot.page)));
        let second = if first.is_some() && self.showing_pair_at(slot.page, cx) {
            self.cache
                .update(cx, |c, _| c.get(&self.key(slot.page + 1)))
        } else {
            None
        };
        match (first, second) {
            (Some(a), Some(b)) => {
                let ltr = spread_is_ltr(self.rtl, self.store.read(cx).prefs().invert_double_pages);
                let (left_pic, right_pic) = if ltr { (a, b) } else { (b, a) };
                let base_gap = self.page_gap as f32;
                let (lw, rw, h) = fit_pair(
                    picture_size(&left_pic),
                    picture_size(&right_pic),
                    base_gap,
                    self.viewport,
                );
                let (lw, rw, h, gap) = (
                    lw * self.zoom,
                    rw * self.zoom,
                    h * self.zoom,
                    base_gap * self.zoom,
                );
                let el = div()
                    .flex()
                    .items_center()
                    .when(gap > 0., |d| d.gap(px(gap)))
                    .child(picture_element(&left_pic, lw, grayscale))
                    .child(picture_element(&right_pic, rw, grayscale))
                    .into_any_element();
                Some((el, lw + rw + gap, h))
            }
            (Some(picture), None) if self.splits_at(slot.page, cx) => {
                let (w, h) = picture_size(&picture);
                let half = (w / 2).max(1);
                let image_scale = self.store.read(cx).prefs().image_scale;
                let half_w = scaled_page_width((half, h), self.viewport, image_scale, self.scale)
                    * self.zoom;
                let height = half_w * h as f32 / half as f32;
                let invert = self.store.read(cx).prefs().split_wide_invert;
                let offset = if split_shows_left(slot.split_second, self.rtl, invert) {
                    0.
                } else {
                    -half_w
                };
                let el = div()
                    .relative()
                    .w(px(half_w))
                    .h(px(height))
                    .overflow_hidden()
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left(px(offset))
                            .child(picture_element(&picture, half_w * 2., grayscale)),
                    )
                    .into_any_element();
                Some((el, half_w, height))
            }
            (Some(picture), None) => {
                let (w, h) = picture_size(&picture);
                let image_scale = self.store.read(cx).prefs().image_scale;
                let width =
                    scaled_page_width((w, h), self.viewport, image_scale, self.scale) * self.zoom;
                let height = width * h as f32 / w.max(1) as f32;
                let el = picture_element(&picture, width, grayscale).into_any_element();
                Some((el, width, height))
            }
            _ => None,
        }
    }
}

fn unique_screenshot_path(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let mut path = dir.join(format!("{stem}.{ext}"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{stem} ({n}).{ext}"));
        n += 1;
    }
    path
}

fn is_jxl(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xFF, 0x0A]) || bytes.starts_with(b"\x00\x00\x00\x0CJXL \x0D\x0A\x87\x0A")
}

fn start_page(series: Option<&crate::store::Series>, url: &str, start: usize) -> usize {
    let reset = series
        .is_some_and(|s| s.marks.get(url) == Some(&false) && !s.chapter_progress.contains_key(url));
    if reset { 0 } else { start }
}

/// A notch can't pass part of a page unseen
fn within_screen(dy: f32, view: f32) -> f32 {
    dy.clamp(-view * 0.85, view * 0.85)
}

fn glide_step(remaining: f32, dt: f32) -> f32 {
    remaining * (1. - (-dt.min(0.05) / 0.09).exp())
}

fn slide_step(remaining: f32, dt: f32) -> f32 {
    remaining * (1. - (-dt.min(0.05) / 0.075).exp())
}

/// Center-to-center horizontal distance between two adjacent paged slots so their edges stay `gap` px apart and a zero-offset companion sits off-screen.
fn transition_stride(viewport_width: f32, cur_width: f32, other_width: f32, gap: f32) -> f32 {
    let a = (viewport_width + cur_width) * 0.5;
    let b = (viewport_width + other_width) * 0.5;
    let c = (cur_width + other_width) * 0.5;
    a.max(b).max(c) + gap.max(0.)
}

/// Returns `(side, delta)` for the neighbor exposed when dragging by `swipe_x` (`side`: `1` = right, `-1` = left).
fn swipe_companion(swipe_x: f32, forward: isize) -> Option<(i8, isize)> {
    if swipe_x.abs() < 0.5 {
        return None;
    }
    if swipe_x < 0. {
        Some((1, forward))
    } else {
        Some((-1, -forward))
    }
}

/// Side (`1` = right, `-1` = left) where the outgoing page sits relative to the incoming page after turning `dir`.
fn turn_companion_side(dir: isize, forward: isize) -> i8 {
    -((dir * forward).signum() as i8)
}

/// Remaining horizontal slide offset for the incoming page when turning `dir` from an active drag `drag_x`.
fn turn_slide_from_drag(drag_x: f32, dir: isize, forward: isize, stride: f32) -> f32 {
    if dir == 0 || stride <= 0. {
        return 0.;
    }
    let sign = (dir * forward).signum() as f32;
    if drag_x * sign < 0. {
        let rem = sign * stride + drag_x;
        if rem * sign <= 0. { 0. } else { rem }
    } else {
        sign * stride
    }
}

/// Counts integer chapters missing between `higher` and `lower` (matches Animetail's `calculateChapterGap`).
fn calculate_chapter_gap(higher: f64, lower: f64) -> usize {
    if higher < 0.0 || lower < 0.0 {
        return 0;
    }
    (higher.floor() as i64 - lower.floor() as i64 - 1).max(0) as usize
}

fn should_show_transition_card(always: bool, has_target: bool, gap: usize) -> bool {
    always || !has_target || gap > 0
}

fn step_paged_item(
    current: PagedItem,
    current_slot: PageSlot,
    delta: isize,
    next_in_chapter: Option<PageSlot>,
    show_prev_card: bool,
    show_next_card: bool,
) -> PagedStep {
    if delta == 0 {
        return PagedStep::Stay;
    }
    match current {
        PagedItem::Page(_) => {
            if let Some(slot) = next_in_chapter {
                PagedStep::Item(PagedItem::Page(slot))
            } else if delta > 0 {
                if show_next_card {
                    PagedStep::Item(PagedItem::NextTransition)
                } else {
                    PagedStep::OpenNextChapter
                }
            } else if show_prev_card {
                PagedStep::Item(PagedItem::PrevTransition)
            } else {
                PagedStep::OpenPrevChapter
            }
        }
        PagedItem::NextTransition => {
            if delta < 0 {
                PagedStep::Item(PagedItem::Page(current_slot))
            } else {
                PagedStep::OpenNextChapter
            }
        }
        PagedItem::PrevTransition => {
            if delta > 0 {
                PagedStep::Item(PagedItem::Page(current_slot))
            } else {
                PagedStep::OpenPrevChapter
            }
        }
    }
}

/// Computes the in-chapter destination slot when stepping by `delta` (`+1` next, `-1` previous), matching `Reader::go`.
#[allow(clippy::too_many_arguments)]
fn step_slot(
    page: usize,
    split_second: bool,
    delta: isize,
    len: usize,
    double_page: bool,
    splits_cur: bool,
    showing_pair: bool,
    prev_size: Option<(u32, u32)>,
    prev2_size: Option<(u32, u32)>,
    splits_prev: bool,
) -> Option<PageSlot> {
    if len == 0 || delta == 0 {
        return None;
    }
    if splits_cur {
        if delta > 0 && !split_second {
            return Some(PageSlot {
                page,
                split_second: true,
            });
        }
        if delta < 0 && split_second {
            return Some(PageSlot {
                page,
                split_second: false,
            });
        }
    }
    if !double_page {
        let next = page as isize + delta;
        if next < 0 || next as usize >= len {
            return None;
        }
        let p = next as usize;
        return Some(PageSlot {
            page: p,
            split_second: delta < 0 && p + 1 == page && splits_prev,
        });
    }
    if delta > 0 {
        let step = if showing_pair { 2 } else { 1 };
        let next = page + step;
        if next >= len {
            None
        } else {
            Some(PageSlot {
                page: next,
                split_second: false,
            })
        }
    } else if page == 0 {
        None
    } else {
        let p = double_step_back(page, prev_size, prev2_size);
        Some(PageSlot {
            page: p,
            split_second: p + 1 == page && splits_prev,
        })
    }
}

/// Converts a discrete mouse wheel delta into a page-turn direction (`1` = next, `-1` = previous).
fn wheel_discrete_dir(dx: f32, dy: f32, forward: isize, invert: bool) -> Option<isize> {
    let dir = if dy.abs() >= dx.abs() && dy != 0. {
        if dy < 0. { 1 } else { -1 }
    } else if dx != 0. {
        if dx < 0. { forward } else { -forward }
    } else {
        return None;
    };
    Some(if invert { -dir } else { dir })
}

fn wheel_precise_step(dx: f32, dy: f32, forward: isize, invert: bool) -> f32 {
    let step = if dx.abs() > dy.abs() {
        -dx * forward as f32
    } else {
        -dy
    };
    if invert { -step } else { step }
}

fn wheel_turn_threshold(viewport_width: f32, sensitivity: u8) -> f32 {
    let base = (viewport_width * 0.48).clamp(192., 440.);
    base * (100. / sensitivity.clamp(25, 200) as f32)
}

fn wheel_discrete_step(accum: &mut f32, dir: isize, sensitivity: u8) -> Option<isize> {
    let step = dir as f32 * (sensitivity.clamp(25, 200) as f32 / 400.);
    if (*accum > 0. && step < 0.) || (*accum < 0. && step > 0.) {
        *accum = 0.;
    }
    *accum += step;
    if accum.abs() >= 1.0 - 1e-5 {
        *accum = 0.;
        Some(dir)
    } else {
        None
    }
}

fn scrub_index(t: f32, n: usize) -> usize {
    (t.clamp(0., 1.) * (n - 1) as f32).round() as usize
}

fn dot_step(length: f32, n: usize) -> usize {
    let gap = length / (n.max(2) - 1) as f32;
    [1, 2, 5, 10, 20, 50, 100]
        .into_iter()
        .find(|k| *k as f32 * gap >= 7.)
        .unwrap_or(100)
}

/// Keeps a page that's bigger than the window from being dragged past its edges, and centres a smaller one
fn clamp_pan(pan: f32, content: f32, view: f32) -> f32 {
    let room = ((content - view) / 2.).max(0.);
    pan.clamp(-room, room)
}

/// Returns whether pointer/touch dragging should horizontally swipe to turn pages instead of panning X.
fn drag_swipes_pages(mode: Mode, zoom: f32) -> bool {
    mode == Mode::Paged && zoom <= 1.01
}

/// Applies a pointer drag delta `(dx, dy)` to the current pan state.
/// In vertical mode, vertical drag scrolls the strip (`-dy`) so content follows the cursor.
fn pan_delta(mode: Mode, pan: Point<f32>, dx: f32, dy: f32) -> (Point<f32>, f32) {
    match mode {
        Mode::Paged => (point(pan.x + dx, pan.y + dy), 0.),
        Mode::Vertical => (point(pan.x + dx, pan.y), -dy),
    }
}

fn zoom_pan(pan: Point<f32>, focal: Point<f32>, ratio: f32) -> Point<f32> {
    point(
        pan.x * ratio + focal.x * (1. - ratio),
        pan.y * ratio + focal.y * (1. - ratio),
    )
}

fn swipe_delta(swipe_x: f32, viewport_width: f32, forward: isize) -> Option<isize> {
    let threshold = (viewport_width * 0.15).clamp(48., 120.);
    if swipe_x <= -threshold {
        Some(forward)
    } else if swipe_x >= threshold {
        Some(-forward)
    } else {
        None
    }
}

/// The page on screen, then the next one up, then the rest
fn next_fetch(
    page: usize,
    next_up: usize,
    window: RangeInclusive<usize>,
    wanted: impl Fn(usize) -> bool,
    fits: impl Fn(usize) -> bool,
) -> Option<usize> {
    [page, next_up]
        .into_iter()
        .chain(page + 1..=*window.end())
        .chain(*window.start()..page)
        .filter(|i| window.contains(i))
        // Preloading into a full cache would push out other pages of this window
        .find(|&i| wanted(i) && (i == page || i == next_up || fits(i)))
}

/// An unknown size counts as the biggest known one
fn all_fit(sizes: &[Option<usize>], budget: usize) -> bool {
    let biggest = sizes.iter().flatten().max().copied().unwrap_or(0);
    sizes.iter().map(|s| s.unwrap_or(biggest)).sum::<usize>() <= budget
}

/// A ring that spins, then fills as the page arrives, with its number below.
fn spinner(ix: usize, slot: Option<Arc<AtomicU8>>) -> AnyElement {
    let track = crate::theme().outline_variant;
    let fill = crate::theme().on_surface_variant;
    let ring = div().flex_none().size(crate::u(40.)).with_animation(
        ("page-spinner", ix),
        Animation::new(Duration::from_millis(900)).repeat(),
        move |d, t| {
            let pct = slot
                .as_ref()
                .map_or(NO_PROGRESS, |s| s.load(Ordering::Relaxed));
            d.child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        let width = f32::from(crate::u(3.));
                        let r = f32::from(bounds.size.width) / 2. - width / 2.;
                        let top = -std::f32::consts::FRAC_PI_2;
                        arc(
                            window,
                            bounds.center(),
                            r,
                            width,
                            top,
                            std::f32::consts::TAU,
                            track,
                        );
                        let (from, sweep) = match pct {
                            NO_PROGRESS => {
                                (top + std::f32::consts::TAU * t, std::f32::consts::FRAC_PI_2)
                            }
                            p => (top, std::f32::consts::TAU * f32::from(p.max(3)) / 100.),
                        };
                        arc(window, bounds.center(), r, width, from, sweep, fill);
                    },
                )
                .size_full(),
            )
        },
    );
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(crate::u(12.))
        .child(ring)
        .child(format!("Page {}", ix + 1))
        .into_any_element()
}

/// Strokes `sweep` radians of a circle from angle `from`, clockwise.
fn arc(
    window: &mut Window,
    center: Point<Pixels>,
    r: f32,
    width: f32,
    from: f32,
    sweep: f32,
    color: u32,
) {
    let at = |a: f32| point(center.x + px(r * a.cos()), center.y + px(r * a.sin()));
    let mut path = PathBuilder::stroke(px(width)).with_style(PathStyle::Stroke(StrokeOptions {
        line_width: width,
        line_cap: LineCap::Round,
        ..Default::default()
    }));
    path.move_to(at(from));
    // One arc command can't draw a full circle, so go in quarters.
    let steps = (sweep / std::f32::consts::FRAC_PI_2).ceil().max(1.) as usize;
    for k in 1..=steps {
        path.arc_to(
            point(px(r), px(r)),
            px(0.),
            false,
            true,
            at(from + sweep * k as f32 / steps as f32),
        );
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, rgb(color));
    }
}

/// Gives up on `work` once `limit` is up.
async fn within<T>(
    limit: impl Future<Output = ()>,
    work: impl Future<Output = Result<T, String>>,
) -> Result<T, String> {
    futures::pin_mut!(work, limit);
    match futures::future::select(work, limit).await {
        futures::future::Either::Left((result, _)) => result,
        futures::future::Either::Right(_) => Err("Took too long to load".into()),
    }
}

fn is_wide((w, h): (u32, u32)) -> bool {
    w > h
}

/// Effective double-page mode from `layout` and the current viewport dimensions.
fn effective_double_page(layout: crate::store::PageLayout, vw: f32, vh: f32) -> bool {
    match layout {
        crate::store::PageLayout::Single => false,
        crate::store::PageLayout::Double => true,
        crate::store::PageLayout::Automatic => vw > vh,
    }
}

/// Which page(s) a page-actions menu entry targets.
#[derive(Clone, Copy)]
enum PageActionTarget {
    Page(usize),
    Spread,
}

/// Whether paired pages draw left-to-right (flipped by RTL or `invert_double_pages`).
fn spread_is_ltr(rtl: bool, invert_double_pages: bool) -> bool {
    (!rtl) ^ invert_double_pages
}

/// Returns `(left_page_index, right_page_index)` on screen for a two-page spread starting at `page`.
fn spread_side_indices(page: usize, rtl: bool, invert_double_pages: bool) -> (usize, usize) {
    if spread_is_ltr(rtl, invert_double_pages) {
        (page, page + 1)
    } else {
        (page + 1, page)
    }
}

/// When zoomed horizontally past the viewport, returns the next clamped `pan.x` in `screen_dir`, or `None` at the edge.
fn navigate_pan_step(pan_x: f32, content_w: f32, view_w: f32, screen_dir: isize) -> Option<f32> {
    let room = ((content_w - view_w) * 0.5).max(0.);
    if room <= 1.0 || screen_dir == 0 {
        return None;
    }
    if screen_dir > 0 && pan_x > -room + 1.0 {
        Some((pan_x - view_w).max(-room))
    } else if screen_dir < 0 && pan_x < room - 1.0 {
        Some((pan_x + view_w).min(room))
    } else {
        None
    }
}

fn reading_mode_toast_label(mode: Mode, rtl: bool) -> &'static str {
    match mode {
        Mode::Vertical => "Long strip",
        Mode::Paged if rtl => "Right to left",
        Mode::Paged => "Left to right",
    }
}

/// Fast start, gentle stop; `t` is clamped to `0..=1`.
fn ease_out_cubic(t: f32) -> f32 {
    1. - (1. - t.clamp(0., 1.)).powi(3)
}

/// Whether a split wide spread shows its left half. The first half is the right one for RTL, flipped by `invert`.
fn split_shows_left(second: bool, rtl: bool, invert: bool) -> bool {
    let first_is_right = rtl ^ invert;
    if second {
        first_is_right
    } else {
        !first_is_right
    }
}

/// Two pages pair side by side only when both are decoded and neither is a landscape spread.
fn can_pair(first: Option<(u32, u32)>, second: Option<(u32, u32)>) -> bool {
    matches!((first, second), (Some(a), Some(b)) if !is_wide(a) && !is_wide(b))
}

/// Which page turning backward lands on in double-page mode, without skipping a solo wide spread.
fn double_step_back(page: usize, prev: Option<(u32, u32)>, prev2: Option<(u32, u32)>) -> usize {
    if page <= 1 {
        0
    } else if can_pair(prev2, prev) {
        page - 2
    } else {
        page - 1
    }
}

fn fit_width((w, h): (u32, u32), viewport: Size<Pixels>) -> f32 {
    let (vw, vh) = (f32::from(viewport.width), f32::from(viewport.height));
    w as f32 * (vw / w.max(1) as f32).min(vh / h.max(1) as f32)
}

fn start_zoom(own: Option<f32>, default: Option<f32>) -> f32 {
    own.or(default).unwrap_or(1.).clamp(ZOOM_MIN, ZOOM_MAX)
}

fn next_page_gap(current: u32) -> u32 {
    PAGE_GAPS
        .iter()
        .map(|(g, _)| *g)
        .find(|&g| g > current)
        .unwrap_or(0)
}

/// Fits two pages side by side with `gap` px between them at a shared height inside `viewport`. Returns `(left_w, right_w, height)`.
fn fit_pair(
    (lw, lh): (u32, u32),
    (rw, rh): (u32, u32),
    gap: f32,
    viewport: Size<Pixels>,
) -> (f32, f32, f32) {
    let (vw, vh) = (f32::from(viewport.width), f32::from(viewport.height));
    let lr = lw as f32 / lh.max(1) as f32;
    let rr = rw as f32 / rh.max(1) as f32;
    let avail_w = (vw - gap.max(0.)).max(1.);
    let h = vh.min(avail_w / (lr + rr).max(1e-4));
    (h * lr, h * rr, h)
}

/// Sizes every tile explicitly. GPUI's own aspect ratio let tall pages run past the window.
fn picture_element(picture: &Picture, width: f32, grayscale: bool) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .children(picture.iter().map(move |tile| {
            let s = tile.size(0);
            // Keeping proportions leaves thin lines between tiles
            img(tile.clone())
                .grayscale(grayscale)
                .object_fit(ObjectFit::Fill)
                .w(px(width))
                .h(px(width * s.height.0 as f32 / s.width.0.max(1) as f32))
        }))
}

impl Render for Reader {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.viewport = crate::titlebar::viewport(window);
        self.scale = window.scale_factor();
        let len = self.pages.len();

        if self.glide != 0. {
            let now = Instant::now();
            let step = glide_step(self.glide, now.duration_since(self.glide_at).as_secs_f32());
            self.glide_at = now;
            self.strip.scroll_by(px(step));
            self.glide -= step;
            if self.glide.abs() < 0.5 {
                self.glide = 0.;
            } else {
                window.request_animation_frame();
            }
        }
        if self.turn_slide != 0. {
            let now = Instant::now();
            let step = slide_step(
                self.turn_slide,
                now.duration_since(self.turn_slide_at).as_secs_f32(),
            );
            self.turn_slide_at = now;
            self.turn_slide -= step;
            if self.turn_slide.abs() < 0.5 {
                self.turn_slide = 0.;
                self.turn_transition = None;
            } else {
                window.request_animation_frame();
            }
        } else if self.turn_transition.is_some() {
            self.turn_transition = None;
        }

        // Pages decode to fit the window, so redo them once fullscreen has its size
        if self.refit && window.is_fullscreen() && self.viewport != self.decoded_for {
            self.refit = false;
            self.decoded_for = self.viewport;
            if len > 0 {
                self.release_all(Some(window), cx);
                self.inflight.clear();
                self.loading.clear();
                self.generation += 1;
                self.sync(Some(window), cx);
            }
        }

        // A newly turned page starts at its configured zoom corner/edge.
        let (zoom_start, long_tap_menu, page_layout) = {
            let p = self.store.read(cx).prefs();
            (p.zoom_start, p.long_tap_menu, p.page_layout)
        };
        if self.mode == Mode::Paged && page_layout == crate::store::PageLayout::Automatic {
            let want_double = effective_double_page(
                page_layout,
                f32::from(self.viewport.width),
                f32::from(self.viewport.height),
            );
            if self.double_page != want_double {
                self.double_page = want_double;
                self.chapter_transition = None;
                self.swipe_x = 0.;
                self.swiping = false;
                self.turn_slide = 0.;
                self.turn_transition = None;
                if len > 0 {
                    self.sync(Some(window), cx);
                }
            }
        }
        if self.shown != (self.chapter, self.page) {
            self.shown = (self.chapter, self.page);
            self.pan = initial_pan(zoom_start, self.rtl);
            self.swipe_x = 0.;
            self.swiping = false;
            if self.flash_armed && self.mode == Mode::Paged {
                self.maybe_trigger_flash(cx);
            } else {
                self.flash_armed = true;
            }
        }
        if self.mode == Mode::Vertical {
            self.pan.x = clamp_pan(
                self.pan.x,
                self.column_width(cx) * self.zoom,
                f32::from(self.viewport.width),
            );
        }
        self.apply_jump(window, cx);

        // In vertical mode the reading position is the page at the top.
        if self.mode == Mode::Vertical && len > 0 {
            self.track_strip(cx);
            let at_end = self
                .strip
                .bounds_for_item(len)
                .is_some_and(|b| b.bottom() <= self.strip.viewport_bounds().bottom() + px(1.));
            let top = if at_end {
                len - 1
            } else {
                self.strip.logical_scroll_top().item_ix.min(len - 1)
            };
            // Any sooner could push out a page still on screen
            let fills = self
                .strip
                .bounds_for_item(top)
                .map(|b| b.bottom() >= self.strip.viewport_bounds().bottom());
            let above = self.track.up && fills.unwrap_or(self.track.above);
            let turned = std::mem::replace(&mut self.track.above, above) != above;
            if top == self.page && turned {
                self.fetched.clear();
                self.load_next(cx);
            }
            if top != self.page {
                self.page = top;
                self.sync(Some(window), cx);
            }
        }

        let (grayscale, reader_bg) = {
            let p = self.store.read(cx).prefs();
            (p.reader_filter.grayscale, p.reader_background)
        };
        let body: AnyElement = match self.mode {
            Mode::Paged => {
                let current_item = self.current_item();
                let x_off = self.swipe_x + self.turn_slide;
                let companion_info = if self.zoom <= 1.01 && len > 0 {
                    if self.swipe_x.abs() >= 0.5 {
                        swipe_companion(self.swipe_x, self.forward()).and_then(|(side, delta)| {
                            self.adjacent_item(delta, cx).map(|comp| (side, comp))
                        })
                    } else if self.turn_slide != 0. {
                        self.turn_transition.map(|t| (t.side, t.companion))
                    } else {
                        None
                    }
                } else {
                    None
                };
                let vw = f32::from(self.viewport.width);
                let vh = f32::from(self.viewport.height);
                let current = if len == 0 {
                    None
                } else {
                    self.render_paged_item(current_item, grayscale, reader_bg, cx)
                };
                let companion = companion_info.map(|(side, item)| {
                    (side, self.render_paged_item(item, grayscale, reader_bg, cx))
                });
                match (current, companion) {
                    (Some((cur_el, cur_w, cur_h)), comp) => {
                        self.pan.x = clamp_pan(self.pan.x, cur_w, vw);
                        self.pan.y = clamp_pan(self.pan.y, cur_h, vh);
                        let mut container = div().size_full().relative().overflow_hidden().child(
                            div()
                                .absolute()
                                .inset_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    div()
                                        .relative()
                                        .flex_none()
                                        .left(px(self.pan.x + x_off))
                                        .top(px(self.pan.y))
                                        .child(cur_el),
                                ),
                        );
                        if let Some((side, rendered)) = comp {
                            let (comp_el, comp_w) = match rendered {
                                Some((el, w, _)) => (el, w),
                                None => (
                                    div()
                                        .w(px(cur_w))
                                        .h(px(cur_h))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_color(rgb(crate::theme().on_surface_variant))
                                        .child("Loading page…")
                                        .into_any_element(),
                                    cur_w,
                                ),
                            };
                            let stride = transition_stride(vw, cur_w, comp_w, self.swipe_gap())
                                + self.pan.x.abs();
                            container = container.child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        div()
                                            .relative()
                                            .flex_none()
                                            .left(px(self.pan.x + x_off + (side as f32) * stride))
                                            .top(px(0.))
                                            .child(comp_el),
                                    ),
                            );
                        }
                        container.into_any_element()
                    }
                    (None, Some((side, Some((comp_el, comp_w, _))))) => {
                        let stride = transition_stride(vw, comp_w, comp_w, self.swipe_gap());
                        div()
                            .size_full()
                            .relative()
                            .overflow_hidden()
                            .child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        div()
                                            .relative()
                                            .flex_none()
                                            .left(px(x_off))
                                            .text_color(rgb(crate::theme().on_surface_variant))
                                            .child(self.status.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        div()
                                            .relative()
                                            .flex_none()
                                            .left(px(x_off + (side as f32) * stride))
                                            .child(comp_el),
                                    ),
                            )
                            .into_any_element()
                    }
                    _ => {
                        let page = self.page;
                        let failed = self.failed.contains(&page);
                        let slot = self
                            .inflight
                            .contains(&page)
                            .then(|| self.loading.get(&page).cloned())
                            .flatten();
                        div()
                            .size_full()
                            .flex()
                            .flex_col()
                            .gap(crate::u(16.))
                            .items_center()
                            .justify_center()
                            .text_color(rgb(crate::theme().on_surface_variant))
                            .child(if len > 0 && !failed {
                                spinner(page, slot)
                            } else {
                                div().child(self.status.clone()).into_any_element()
                            })
                            .when(len > 0 && failed, |d| {
                                d.child(pill("retry", "Retry", false).on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.retry_page(page, cx)
                                    },
                                )))
                            })
                            .into_any_element()
                    }
                }
            }
            Mode::Vertical if len == 0 => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(rgb(crate::theme().on_surface_variant))
                .child(self.status.clone())
                .into_any_element(),
            Mode::Vertical => {
                let this = cx.entity();
                div()
                    .id("strip")
                    .size_full()
                    .on_click(cx.listener(|this, ev: &ClickEvent, window, cx| {
                        if ev.click_count() >= 2 {
                            if !this.store.read(cx).prefs().webtoon_double_tap_zoom {
                                return;
                            }
                            let target = if this.zoom > 1.05 { 1.0 } else { 2.0 };
                            this.animate_zoom_at(target, ev.position(), window, cx);
                            this.chrome = false;
                            this.chrome_gen += 1;
                            cx.notify();
                        } else {
                            let origin = crate::titlebar::origin(window);
                            let nx = ((f32::from(ev.position().x) - origin.0)
                                / f32::from(this.viewport.width).max(1.))
                            .clamp(0., 1.);
                            let ny = ((f32::from(ev.position().y) - origin.1)
                                / f32::from(this.viewport.height).max(1.))
                            .clamp(0., 1.);
                            let (preset, invert) = this.tap_config(this.store.read(cx).prefs());
                            let step = f32::from(this.viewport.height) * 0.85;
                            let action = tap_action_for(
                                preset,
                                invert,
                                &this.store.read(cx).prefs().custom_tap_zones,
                                nx,
                                ny,
                            );
                            match action {
                                TapAction::Prev => {
                                    this.strip.scroll_by(px(-step));
                                    cx.notify();
                                }
                                TapAction::Next => {
                                    this.strip.scroll_by(px(step));
                                    cx.notify();
                                }
                                TapAction::Menu => this.toggle_chrome(cx),
                            }
                        }
                    }))
                    .child(
                        list(self.strip.clone(), move |ix, _window, cx| {
                            this.update(cx, |this, cx| this.strip_item(ix, cx))
                        })
                        .size_full(),
                    )
                    .when(
                        long_tap_menu
                            && !self.settings_open
                            && !self.chapter_menu
                            && self.tap_editor.is_none(),
                        |d| d.child(self.long_press_layer(cx)),
                    )
                    .into_any_element()
            }
        };

        let chapter: SharedString = self.chapters[self.chapter]["name"]
            .as_str()
            .unwrap_or("Chapter")
            .to_string()
            .into();
        let last_shown = self.last_visible(cx);
        let position = format_page_position(self.page, last_shown, len);
        let keys = match self.mode {
            Mode::Paged if self.double_page => {
                "← → turn · + − zoom · D double · G gap · A auto · V mode · S settings · F fullscreen · B browser · esc close"
            }
            Mode::Paged => {
                "← → turn · + − zoom · D double · A auto · V mode · S settings · F fullscreen · B browser · esc close"
            }
            Mode::Vertical => {
                "↑ ↓ scroll · ← → chapter · + − zoom · G gap · A auto · V mode · S settings · F fullscreen · B browser · esc close"
            }
        };
        let entity = cx.entity().downgrade();
        let wheel = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let e = entity.clone();
                window.on_mouse_event(move |ev: &ScrollEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture
                        && bounds.contains(&ev.position)
                        && e.read_with(cx, |r, _| {
                            !r.chapter_menu && !r.settings_open && r.tap_editor.is_none()
                        })
                        .unwrap_or(false)
                    {
                        let _ = e.update(cx, |r, cx| r.on_wheel(ev, window, cx));
                    }
                });
                let e = entity.clone();
                window.on_mouse_event(move |ev: &MouseDownEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture
                        && ev.button == MouseButton::Middle
                        && bounds.contains(&ev.position)
                        && e.read_with(cx, |r, _| {
                            !r.chapter_menu
                                && !r.settings_open
                                && r.tap_editor.is_none()
                                && r.page_menu.is_none()
                                && !r.scrubbing
                        })
                        .unwrap_or(false)
                    {
                        cx.stop_propagation();
                        let _ = e.update(cx, |r, cx| {
                            r.middle_pan_pos = Some(ev.position);
                            r.glide = 0.;
                            if drag_swipes_pages(r.mode, r.zoom) {
                                r.begin_swipe(0.);
                            }
                            cx.notify();
                        });
                    }
                });
                let e = entity.clone();
                window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        let _ = e.update(cx, |r, cx| {
                            let Some(prev) = r.middle_pan_pos else { return };
                            if ev.pressed_button != Some(MouseButton::Middle)
                                || r.chapter_menu
                                || r.settings_open
                                || r.tap_editor.is_some()
                                || r.page_menu.is_some()
                            {
                                r.middle_pan_pos = None;
                                r.cancel_swipe(cx);
                                cx.notify();
                                return;
                            }
                            cx.stop_propagation();
                            let (dx, dy) = (
                                f32::from(ev.position.x - prev.x),
                                f32::from(ev.position.y - prev.y),
                            );
                            r.middle_pan_pos = Some(ev.position);
                            if drag_swipes_pages(r.mode, r.zoom) {
                                if !r.swiping {
                                    r.begin_swipe(0.);
                                }
                                r.move_swipe(dx, cx);
                                r.pan.y += dy;
                                cx.notify();
                            } else {
                                r.cancel_swipe(cx);
                                r.pan_by(dx, dy, cx);
                            }
                        });
                    }
                });
                let e = entity.clone();
                window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture && ev.button == MouseButton::Middle {
                        let _ = e.update(cx, |r, cx| {
                            if r.middle_pan_pos.take().is_some() {
                                cx.stop_propagation();
                                r.end_swipe(window, cx);
                                cx.notify();
                            }
                        });
                    }
                });
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();

        let (dim_rgba, tint_rgba, reader_bg, show_page_number, page_number_pos) = {
            let p = self.store.read(cx).prefs();
            let (d, t) = filter_overlay_rgba(p.reader_filter);
            (
                d,
                t,
                p.reader_background,
                p.show_page_number,
                p.page_number_position,
            )
        };
        let auto_bg = self.page_bg.get(&self.page).copied();
        let mut root = div()
            .id("reader")
            .when(self.middle_pan_pos.is_some(), |d| {
                d.cursor(gpui::CursorStyle::ClosedHand)
            })
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            // The app's zoom shortcuts stop here while reading, so only the page changes size
            .on_action(cx.listener(|this, _: &crate::ZoomIn, _, cx| {
                this.set_zoom(this.zoom + ZOOM_STEP, cx)
            }))
            .on_action(cx.listener(|this, _: &crate::ZoomOut, _, cx| {
                this.set_zoom(this.zoom - ZOOM_STEP, cx)
            }))
            .on_action(cx.listener(|this, _: &crate::ZoomReset, _, cx| this.reset_zoom(cx)))
            .on_pinch(
                cx.listener(|this, ev: &gpui::PinchEvent, window, cx| match ev.phase {
                    TouchPhase::Started => {
                        this.pinch_pos = Some(ev.position);
                    }
                    TouchPhase::Moved => {
                        if let Some(prev) = this.pinch_pos {
                            let dx = f32::from(ev.position.x - prev.x);
                            let dy = f32::from(ev.position.y - prev.y);
                            this.pan_by(dx, dy, cx);
                        }
                        this.pinch_pos = Some(ev.position);
                        this.set_zoom_at(this.zoom * (1. + ev.delta), ev.position, window, cx);
                        cx.notify();
                    }
                    TouchPhase::Ended | TouchPhase::Cancelled => {
                        this.pinch_pos = None;
                    }
                }),
            )
            .size_full()
            .relative()
            .bg(rgb(reader_bg_color(
                reader_bg,
                crate::theme().background,
                auto_bg,
            )))
            .text_color(rgb(reader_fg_color(
                reader_bg,
                crate::theme().on_surface,
                auto_bg,
            )))
            .child(body)
            .when_some(dim_rgba, |d, c| {
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .bg(gpui::rgba(c)),
                )
            })
            .when_some(tint_rgba, |d, c| {
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .bg(gpui::rgba(c)),
                )
            })
            .when_some(self.flash_overlay, |d, color| {
                d.child(div().absolute().top_0().left_0().size_full().bg(rgb(color)))
            })
            .child(wheel);
        if self.mode == Mode::Paged {
            root = root.child(
                div()
                    .id("tap-surface")
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .when(
                        long_tap_menu
                            && !self.settings_open
                            && !self.chapter_menu
                            && self.tap_editor.is_none(),
                        |d| d.child(self.long_press_layer(cx)),
                    )
                    .on_click(cx.listener(|this, ev: &ClickEvent, window, cx| {
                        let origin = crate::titlebar::origin(window);
                        let nx = ((f32::from(ev.position().x) - origin.0)
                            / f32::from(this.viewport.width).max(1.))
                        .clamp(0., 1.);
                        let ny = ((f32::from(ev.position().y) - origin.1)
                            / f32::from(this.viewport.height).max(1.))
                        .clamp(0., 1.);
                        let (preset, invert) = this.tap_config(this.store.read(cx).prefs());
                        let action = tap_action_for(
                            preset,
                            invert,
                            &this.store.read(cx).prefs().custom_tap_zones,
                            nx,
                            ny,
                        );
                        if ev.click_count() >= 2 {
                            match action {
                                TapAction::Menu => {
                                    let target = if this.zoom > 1.05 { 1.0 } else { 2.0 };
                                    this.animate_zoom_at(target, ev.position(), window, cx);
                                    this.chrome = false;
                                    this.chrome_gen += 1;
                                    cx.notify();
                                }
                                TapAction::Prev | TapAction::Next if this.zoom > 1.05 => {
                                    this.animate_zoom_at(1.0, ev.position(), window, cx);
                                    this.chrome = false;
                                    this.chrome_gen += 1;
                                    cx.notify();
                                }
                                TapAction::Prev => this.turn(-this.forward(), window, cx),
                                TapAction::Next => this.turn(this.forward(), window, cx),
                            }
                        } else {
                            match action {
                                TapAction::Prev => this.turn(-this.forward(), window, cx),
                                TapAction::Next => this.turn(this.forward(), window, cx),
                                TapAction::Menu => this.toggle_chrome(cx),
                            }
                        }
                    })),
            );
        }
        let prefs = self.store.read(cx).prefs();
        let bar_pos = prefs.reader_bar_position;
        let (bar_w_opt, bar_h_opt) = prefs.reader_bar_size_for_position();
        let vertical_bar = bar_pos.is_vertical();
        let (_, _, info_left, keys_right, top_toast_offset) =
            reader_bar_offsets(bar_pos, false, false, bar_w_opt, bar_h_opt);
        if self.tap_editor.is_some() {
            return root.child(self.tap_zone_editor(cx));
        }
        if self.tap_hint {
            root = root.child(self.tap_zone_overlay(cx));
        }
        if let Some(msg) = self.toast.clone() {
            let toast_top = if self.chrome { top_toast_offset } else { 24. };
            root = root.child(
                div()
                    .absolute()
                    .top(crate::u(toast_top))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .px(crate::u(14.))
                            .py(crate::u(7.))
                            .rounded(crate::u(18.))
                            .bg(rgb(crate::theme().surface_container_high))
                            .border_1()
                            .border_color(rgb(crate::theme().outline))
                            .shadow_md()
                            .text_size(crate::u(13.))
                            .text_color(rgb(crate::theme().on_surface))
                            .child(msg),
                    ),
            );
        }
        if !self.chrome
            && !self.scrubbing
            && !self.chapter_menu
            && !self.settings_open
            && self.page_menu.is_none()
        {
            let bookmarked = self.page_bookmarked(cx);
            if show_page_number && len > 0 {
                let page_pill = div()
                    .px(crate::u(8.))
                    .py(crate::u(3.))
                    .rounded(crate::u(10.))
                    .bg(crate::with_alpha(0x000000, 0x99))
                    .flex()
                    .items_center()
                    .gap(crate::u(4.))
                    .font_family(crate::fonts::mono())
                    .text_size(crate::u(12.))
                    .text_color(rgb(0xF0F0F0))
                    .when(bookmarked, |d| {
                        d.child(
                            gpui::svg()
                                .path("icons/bookmark.svg")
                                .flex_none()
                                .size(crate::u(10.))
                                .text_color(rgb(crate::theme().primary)),
                        )
                    })
                    .child(position);
                let wrap = match page_number_pos {
                    crate::store::PageNumberPosition::BottomLeft => {
                        div().absolute().bottom(crate::u(12.)).left(crate::u(8.))
                    }
                    crate::store::PageNumberPosition::BottomCenter => div()
                        .absolute()
                        .bottom(crate::u(12.))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center(),
                    crate::store::PageNumberPosition::BottomRight => {
                        div().absolute().bottom(crate::u(12.)).right(crate::u(8.))
                    }
                    crate::store::PageNumberPosition::TopLeft => {
                        div().absolute().top(crate::u(12.)).left(crate::u(8.))
                    }
                    crate::store::PageNumberPosition::TopCenter => div()
                        .absolute()
                        .top(crate::u(12.))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center(),
                    crate::store::PageNumberPosition::TopRight => {
                        div().absolute().top(crate::u(12.)).right(crate::u(8.))
                    }
                };
                root = root.child(wrap.child(page_pill));
            }
            return root;
        }
        let root = if !self.settings_open && !self.chapter_menu && len > 1 {
            root.child(self.scrubber(cx))
        } else {
            root
        };
        let (has_prev, has_next) = (
            self.next_skippable(self.chapter, 1, cx).is_some(),
            self.next_skippable(self.chapter, -1, cx).is_some(),
        );
        let paged = self.mode == Mode::Paged;
        let show_gap = !paged || self.double_page;
        let gap_label = if self.page_gap == 0 {
            "Gap".to_string()
        } else {
            format!("Gap {}", self.page_gap)
        };
        let corner_base = |id: &'static str| {
            div()
                .id(id)
                .absolute()
                .flex()
                .flex_col()
                .gap_1()
                .font_family(crate::fonts::mono())
                .text_size(crate::u(12.))
                .text_color(rgb(crate::theme().on_surface_faint))
                .bg(crate::with_alpha(crate::theme().background, 0xB0))
                .px_2()
                .py_1()
                .rounded(crate::u(4.))
        };
        let corner = |id: &'static str| corner_base(id).bottom(crate::u(16.));
        let hover = |this: &mut Self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>| {
            if *hovered {
                this.extend_chrome(cx)
            }
        };
        let prefs = self.store.read(cx).prefs();
        let show_chapters = prefs.reader_bar_shows(crate::store::ReaderBarButton::Chapters);
        let show_mode = prefs.reader_bar_shows(crate::store::ReaderBarButton::ReadingMode);
        let show_layout =
            paged && prefs.reader_bar_shows(crate::store::ReaderBarButton::PageLayout);
        let show_gap_btn =
            show_gap && prefs.reader_bar_shows(crate::store::ReaderBarButton::PageGap);
        let show_zoom = prefs.reader_bar_shows(crate::store::ReaderBarButton::Zoom);
        let vert_w = bar_w_opt.unwrap_or(124.);
        let touch = crate::density().is_touch();
        let btn_h = if vertical_bar {
            if let Some(h) = bar_h_opt {
                let mut rows = 3usize;
                if show_zoom {
                    rows += 2;
                }
                if show_gap_btn {
                    rows += 1;
                }
                if show_layout {
                    rows += if self.double_page { 3 } else { 2 };
                }
                if show_mode {
                    rows += 3;
                }
                if show_chapters {
                    rows += 2;
                }
                let seps = (show_zoom as usize)
                    + (show_gap_btn as usize)
                    + (show_layout as usize)
                    + (show_mode as usize)
                    + (show_chapters as usize);
                let avail =
                    (h - 10. - (rows.saturating_sub(1) as f32) * 4. - (seps as f32) * 5.).max(22.);
                (avail / rows as f32).clamp(22., 44.)
            } else {
                36.
            }
        } else if let Some(h) = bar_h_opt {
            if bar_w_opt.is_some() && h > 56. {
                36.
            } else {
                (h - 10.).clamp(24., 64.)
            }
        } else if touch {
            40.
        } else {
            36.
        };
        let btn_r = (btn_h * 0.5).min(20.);
        let btn_px = if vertical_bar {
            if vert_w < 84. {
                2.
            } else if vert_w < 110. {
                4.
            } else {
                10.
            }
        } else {
            14.
        };
        let btn_text = if vertical_bar && vert_w < 84. {
            11.5
        } else {
            13.
        };
        let mode_button = |id: &'static str, label: &'static str, on: bool| {
            div()
                .id(id)
                .h(crate::u(btn_h))
                .px(crate::u(btn_px))
                .rounded(crate::u(btn_r))
                .overflow_hidden()
                .flex()
                .items_center()
                .when(!vertical_bar, |d| d.whitespace_nowrap())
                .when(vertical_bar, |d| d.justify_center())
                .text_size(crate::u(btn_text))
                .cursor_pointer()
                .when(on, |d| {
                    d.bg(rgb(crate::theme().on_surface))
                        .text_color(rgb(crate::theme().background))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                })
                .when(!on, |d| {
                    d.text_color(rgb(crate::theme().on_surface_variant))
                        .hover(|s| s.bg(rgb(crate::theme().surface_container_highest)))
                })
                .child(label)
        };
        let actions_btn = mode_button("page-actions", "Save", self.page_menu.is_some()).on_click(
            cx.listener(|this, ev: &gpui::ClickEvent, _, cx| {
                cx.stop_propagation();
                this.page_menu = Some(ev.position());
                cx.notify();
            }),
        );
        let settings_btn = mode_button("settings", "Settings", self.settings_open).on_click(
            cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.toggle_settings(cx)
            }),
        );
        let close_btn = mode_button("close", "Close", false)
            .on_click(cx.listener(|_, _, _, cx| cx.emit(ReaderEvent::Close)));

        let bar =
            if vertical_bar {
                let hsep = || {
                    div()
                        .h(px(1.))
                        .w_full()
                        .my(crate::u(2.))
                        .bg(rgb(crate::theme().outline))
                };
                let mut bar = div()
                    .id("bar")
                    .on_hover(cx.listener(hover))
                    .w(crate::u(vert_w))
                    .when_some(bar_h_opt, |d, h| d.h(crate::u(h)).justify_between())
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .items_stretch()
                    .gap_1()
                    .p_1()
                    .rounded(crate::u(22.))
                    .bg(rgb(crate::theme().surface_container_high))
                    .border_1()
                    .border_color(rgb(crate::theme().outline))
                    .child(close_btn)
                    .child(settings_btn)
                    .child(actions_btn);
                let mut started_controls = false;
                let push_sep = |bar: gpui::Stateful<gpui::Div>, started: &mut bool| {
                    if *started {
                        bar.child(hsep())
                    } else {
                        *started = true;
                        bar.child(hsep())
                    }
                };
                if show_zoom {
                    bar = push_sep(bar, &mut started_controls);
                    bar = bar
                        .child(
                            div()
                                .flex()
                                .gap_1()
                                .child(
                                    mode_button("zoom-out", "−", false)
                                        .flex_1()
                                        .px(crate::u(4.))
                                        .when(self.zoom <= self.min_zoom(cx), |d| d.opacity(0.3))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.set_zoom(this.zoom - ZOOM_STEP, cx)
                                        })),
                                )
                                .child(
                                    mode_button("zoom-in", "+", false)
                                        .flex_1()
                                        .px(crate::u(4.))
                                        .when(self.zoom >= ZOOM_MAX, |d| d.opacity(0.3))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.set_zoom(this.zoom + ZOOM_STEP, cx)
                                        })),
                                ),
                        )
                        .child(
                            mode_button("zoom-reset", "", false)
                                .px(crate::u(4.))
                                .child(format!("{:.0}%", self.zoom * 100.))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.set_zoom(1., cx)
                                })),
                        );
                }
                if show_gap_btn {
                    if !started_controls || !show_layout {
                        bar = push_sep(bar, &mut started_controls);
                    }
                    bar = bar.child(
                        mode_button("page-gap", "", self.page_gap > 0)
                            .child(gap_label)
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.cycle_page_gap(cx)
                            })),
                    );
                }
                if show_layout {
                    bar = push_sep(bar, &mut started_controls);
                    bar = bar
                        .child(mode_button("single", "Single", !self.double_page).on_click(
                            cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                this.extend_chrome(cx);
                                this.set_double_page(false, window, cx)
                            }),
                        ))
                        .child(mode_button("double", "Double", self.double_page).on_click(
                            cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                this.extend_chrome(cx);
                                this.set_double_page(true, window, cx)
                            }),
                        ))
                        .when(self.double_page, |d| {
                            d.child(mode_button("shift-page", "Shift", false).on_click(
                                cx.listener(|this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.extend_chrome(cx);
                                    this.step_single(1, window, cx)
                                }),
                            ))
                        });
                }
                if show_mode {
                    bar = push_sep(bar, &mut started_controls);
                    bar = bar
                        .child(
                            mode_button(
                                "ltr",
                                if vert_w < 104. {
                                    "LTR"
                                } else {
                                    "Left to right"
                                },
                                paged && !self.rtl,
                            )
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.extend_chrome(cx);
                                    this.set_direction(false, window, cx);
                                },
                            )),
                        )
                        .child(
                            mode_button(
                                "rtl",
                                if vert_w < 104. {
                                    "RTL"
                                } else {
                                    "Right to left"
                                },
                                paged && self.rtl,
                            )
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.extend_chrome(cx);
                                    this.set_direction(true, window, cx);
                                },
                            )),
                        )
                        .child(
                            mode_button("vertical", "Vertical", !paged).on_click(cx.listener(
                                |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.extend_chrome(cx);
                                    if this.mode != Mode::Vertical {
                                        this.toggle_mode(window, cx)
                                    }
                                },
                            )),
                        );
                }
                if show_chapters {
                    bar = push_sep(bar, &mut started_controls);
                    bar = bar
                        .child(
                            mode_button("chapters", "Chapters", self.chapter_menu).on_click(
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.toggle_chapter_menu(cx)
                                }),
                            ),
                        )
                        .child(
                            div()
                                .flex()
                                .gap_1()
                                .child(
                                    mode_button("prev-ch", "‹", false)
                                        .flex_1()
                                        .px(crate::u(4.))
                                        .when(!has_prev, |d| d.opacity(0.3))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.extend_chrome(cx);
                                            this.prev_chapter(cx);
                                        })),
                                )
                                .child(
                                    mode_button("next-ch", "›", false)
                                        .flex_1()
                                        .px(crate::u(4.))
                                        .when(!has_next, |d| d.opacity(0.3))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.extend_chrome(cx);
                                            if this.chapter > 0 {
                                                this.next_chapter(cx)
                                            }
                                        })),
                                ),
                        );
                }
                bar
            } else {
                let sep = || {
                    div()
                        .w(px(1.))
                        .h(crate::u(20.))
                        .mx(crate::u(4.))
                        .bg(rgb(crate::theme().outline))
                };
                let mut bar = div()
                    .id("bar")
                    .when(bar_pos == crate::store::ReaderBarPosition::Bottom, |d| {
                        let bar_right = self.bar_right.clone();
                        d.relative().child(
                            canvas(
                                move |b, window, _| {
                                    let right = f32::from(b.origin.x + b.size.width);
                                    if bar_right.replace(right) != right {
                                        // The hints were laid out for the old width. A refresh while drawing is ignored, so ask for the next frame.
                                        window.on_next_frame(|window, _| window.refresh());
                                    }
                                },
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full(),
                        )
                    })
                    .on_hover(cx.listener(hover))
                    .when_some(bar_w_opt, |d, w| {
                        d.w(crate::u(w)).justify_center().overflow_hidden()
                    })
                    .when_some(bar_h_opt, |d, h| d.h(crate::u(h)).overflow_hidden())
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .p_1()
                    .rounded(crate::u(24.))
                    .bg(rgb(crate::theme().surface_container_high))
                    .border_1()
                    .border_color(rgb(crate::theme().outline));
                let mut any_left = false;
                if show_chapters {
                    bar = bar
                        .child(
                            mode_button("prev-ch", "‹", false)
                                .when(!has_prev, |d| d.opacity(0.3))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.extend_chrome(cx);
                                    this.prev_chapter(cx);
                                })),
                        )
                        .child(
                            mode_button("chapters", "Chapters", self.chapter_menu).on_click(
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.toggle_chapter_menu(cx)
                                }),
                            ),
                        )
                        .child(
                            mode_button("next-ch", "›", false)
                                .when(!has_next, |d| d.opacity(0.3))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.extend_chrome(cx);
                                    if this.chapter > 0 {
                                        this.next_chapter(cx)
                                    }
                                })),
                        );
                    any_left = true;
                }
                if show_mode {
                    if any_left {
                        bar = bar.child(sep());
                    }
                    bar = bar
                        .child(
                            mode_button("ltr", "Left to right", paged && !self.rtl).on_click(
                                cx.listener(|this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.extend_chrome(cx);
                                    this.set_direction(false, window, cx);
                                }),
                            ),
                        )
                        .child(
                            mode_button("rtl", "Right to left", paged && self.rtl).on_click(
                                cx.listener(|this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.extend_chrome(cx);
                                    this.set_direction(true, window, cx);
                                }),
                            ),
                        )
                        .child(
                            mode_button("vertical", "Vertical", !paged).on_click(cx.listener(
                                |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.extend_chrome(cx);
                                    if this.mode != Mode::Vertical {
                                        this.toggle_mode(window, cx)
                                    }
                                },
                            )),
                        );
                    any_left = true;
                }
                if show_layout {
                    if any_left {
                        bar = bar.child(sep());
                    }
                    bar = bar
                        .child(mode_button("single", "Single", !self.double_page).on_click(
                            cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                this.extend_chrome(cx);
                                this.set_double_page(false, window, cx)
                            }),
                        ))
                        .child(mode_button("double", "Double", self.double_page).on_click(
                            cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                this.extend_chrome(cx);
                                this.set_double_page(true, window, cx)
                            }),
                        ))
                        .when(self.double_page, |d| {
                            d.child(mode_button("shift-page", "Shift", false).on_click(
                                cx.listener(|this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.extend_chrome(cx);
                                    this.step_single(1, window, cx)
                                }),
                            ))
                        });
                    any_left = true;
                }
                if show_gap_btn {
                    if any_left && (!paged || !show_layout) {
                        bar = bar.child(sep());
                    }
                    bar = bar.child(
                        mode_button("page-gap", "", self.page_gap > 0)
                            .child(gap_label)
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.cycle_page_gap(cx)
                            })),
                    );
                    any_left = true;
                }
                if show_zoom {
                    if any_left {
                        bar = bar.child(sep());
                    }
                    let zoom_btn = |id: &'static str, glyph: &'static str| {
                        if touch {
                            div()
                                .id(id)
                                .size(crate::u(btn_h))
                                .rounded_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(crate::u(15.))
                                .cursor_pointer()
                                .text_color(rgb(crate::theme().on_surface_variant))
                                .hover(|s| s.bg(rgb(crate::theme().surface_container_highest)))
                                .child(glyph)
                        } else {
                            mode_button(id, glyph, false)
                        }
                    };
                    bar = bar
                        .child(
                            zoom_btn("zoom-out", "−")
                                .when(self.zoom <= self.min_zoom(cx), |d| d.opacity(0.3))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.set_zoom(this.zoom - ZOOM_STEP, cx)
                                })),
                        )
                        .child(
                            mode_button("zoom-reset", "", false)
                                .child(format!("{:.0}%", self.zoom * 100.))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.set_zoom(1., cx)
                                })),
                        )
                        .child(
                            zoom_btn("zoom-in", "+")
                                .when(self.zoom >= ZOOM_MAX, |d| d.opacity(0.3))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.set_zoom(this.zoom + ZOOM_STEP, cx)
                                })),
                        );
                    any_left = true;
                }
                if any_left {
                    bar = bar.child(sep());
                }
                bar.child(actions_btn).child(settings_btn).child(close_btn)
            };
        let bar_wrap = match bar_pos {
            crate::store::ReaderBarPosition::Bottom => div()
                .absolute()
                .bottom(crate::u(24.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(bar)
                .with_animation(
                    ("reader-bar-in", self.chrome_anim),
                    Animation::new(Duration::from_millis(200)).with_easing(gpui::ease_out_quint()),
                    |d, t| d.bottom(crate::u(24. * t)).opacity(t),
                ),
            crate::store::ReaderBarPosition::Top => div()
                .absolute()
                .top(crate::u(24.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(bar)
                .with_animation(
                    ("reader-bar-in", self.chrome_anim),
                    Animation::new(Duration::from_millis(200)).with_easing(gpui::ease_out_quint()),
                    |d, t| d.top(crate::u(24. * t)).opacity(t),
                ),
            crate::store::ReaderBarPosition::Left => div()
                .absolute()
                .left(crate::u(16.))
                .top_0()
                .bottom_0()
                .py(crate::u(16.))
                .flex()
                .items_center()
                .child(bar)
                .with_animation(
                    ("reader-bar-in", self.chrome_anim),
                    Animation::new(Duration::from_millis(200)).with_easing(gpui::ease_out_quint()),
                    |d, t| d.left(crate::u(16. * t)).opacity(t),
                ),
            crate::store::ReaderBarPosition::Right => div()
                .absolute()
                .right(crate::u(16.))
                .top_0()
                .bottom_0()
                .py(crate::u(16.))
                .flex()
                .items_center()
                .child(bar)
                .with_animation(
                    ("reader-bar-in", self.chrome_anim),
                    Animation::new(Duration::from_millis(200)).with_easing(gpui::ease_out_quint()),
                    |d, t| d.right(crate::u(16. * t)).opacity(t),
                ),
        };
        if bar_pos != crate::store::ReaderBarPosition::Bottom {
            self.bar_right.set(0.);
        }
        let keys_room = if bar_pos == crate::store::ReaderBarPosition::Bottom {
            let bar_right = self.bar_right.get();
            let room =
                window.viewport_size().width - crate::u(keys_right) - crate::u(16.) - px(bar_right);
            (bar_right == 0. || room >= crate::u(90.)).then_some(if bar_right == 0. {
                crate::u(480.)
            } else {
                room
            })
        } else {
            None
        };
        let series_title = self
            .store
            .read(cx)
            .get(
                &self.source.id,
                self.manga["url"].as_str().unwrap_or_default(),
            )
            .map(|s| s.title().to_string())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| self.manga["title"].as_str().unwrap_or_default().to_string());
        let root = root
            .when(!series_title.is_empty(), |r| {
                r.child(
                    corner_base("title")
                        .top(crate::u(16.))
                        .left(crate::u(info_left))
                        .max_w(crate::u(320.))
                        .overflow_hidden()
                        .on_hover(cx.listener(hover))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_color(rgb(crate::theme().on_surface))
                                .child(series_title),
                        ),
                )
            })
            .child(
                corner("info")
                    .on_hover(cx.listener(hover))
                    .left(crate::u(info_left))
                    .max_w(crate::u(320.))
                    .overflow_hidden()
                    .child(
                        div()
                            .text_color(rgb(crate::theme().on_surface))
                            .child(position),
                    )
                    .child(div().truncate().child(chapter))
                    .children(
                        self.notice
                            .clone()
                            .map(|n| div().text_color(rgb(crate::theme().primary_text)).child(n)),
                    ),
            )
            .when(crate::density() == crate::store::Density::Classic, |r| {
                if let Some(room) = keys_room {
                    // Each hint keeps its dot, so a wrapped line still reads as a list of separate keys.
                    let parts: Vec<&str> = keys.split(" · ").collect();
                    let last = parts.len().saturating_sub(1);
                    let hints = parts.into_iter().enumerate().map(move |(i, k)| {
                        div().flex_none().child(if i < last {
                            format!("{k} ·")
                        } else {
                            k.to_string()
                        })
                    });
                    r.child(
                        corner("keys")
                            .on_hover(cx.listener(hover))
                            .right(crate::u(keys_right))
                            .max_w(room)
                            .flex_row()
                            .flex_wrap()
                            .justify_end()
                            .gap_x(crate::u(6.))
                            .children(hints),
                    )
                } else {
                    r.child(
                        corner("keys")
                            .on_hover(cx.listener(hover))
                            .right(crate::u(keys_right))
                            .child(keys),
                    )
                }
            })
            .child(bar_wrap);
        let root = if self.settings_open {
            root.child(self.settings_dialog(cx))
        } else if self.chapter_menu {
            root.child(self.chapter_list(cx))
        } else {
            root
        };
        if let Some(at) = self.page_menu {
            root.child(self.page_actions_menu(at, cx))
        } else {
            root
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::{px, size};

    #[test]
    fn a_stuck_request_is_given_up_on() {
        use futures::future::{pending, ready};
        let stuck =
            futures::executor::block_on(super::within(ready(()), pending::<Result<u8, String>>()));
        assert_eq!(stuck, Err("Took too long to load".into()));
        let done =
            futures::executor::block_on(super::within(pending::<()>(), ready(Ok::<u8, String>(7))));
        assert_eq!(done, Ok(7));
    }

    #[test]
    fn start_page_resets_unstarted_unread_mark_but_resumes_in_progress() {
        let mut s =
            crate::store::Series::new("1".into(), "S".into(), serde_json::json!({ "url": "/m" }));
        s.set_progress(crate::store::Progress {
            chapter_url: "/c1".into(),
            chapter_name: "Ch.1".into(),
            page: 9,
            pages: 20,
            at: 100,
        });

        // Marked unread: chapter_progress is cleared, while s.progress still points to /c1 at page 9.
        s.mark(&["/c1".into()], false);
        assert_eq!(super::start_page(Some(&s), "/c1", 9), 0);

        // Partially read after being marked unread: marks["/c1"] is still false, but chapter_progress is set.
        s.set_progress(crate::store::Progress {
            chapter_url: "/c1".into(),
            chapter_name: "Ch.1".into(),
            page: 5,
            pages: 20,
            at: 200,
        });
        assert_eq!(super::start_page(Some(&s), "/c1", 5), 5);
    }

    #[test]
    fn a_wheel_notch_stays_within_the_screen() {
        assert_eq!(super::within_screen(-100., 1000.), -100.);
        assert_eq!(super::within_screen(-1200., 1000.), -850.);
        // Windows sends this for one screen at a time
        assert_eq!(super::within_screen(u32::MAX as f32 * 80., 1000.), 850.);
    }

    #[test]
    fn glide_eats_a_share_and_settles() {
        assert_eq!(super::glide_step(100., 0.), 0.);
        let (mut left, mut frames) = (-100f32, 0);
        while left.abs() >= 0.5 {
            left -= super::glide_step(left, 1. / 60.);
            frames += 1;
        }
        assert!(left <= 0. && frames < 60);
    }

    #[test]
    fn a_series_zoom_wins_over_the_default() {
        assert_eq!(super::start_zoom(None, None), 1.);
        assert_eq!(super::start_zoom(None, Some(1.25)), 1.25);
        assert_eq!(super::start_zoom(Some(2.), Some(1.25)), 2.);
        assert_eq!(super::start_zoom(Some(9.), None), super::ZOOM_MAX);
    }

    #[test]
    fn zoomed_pages_pan_only_as_far_as_their_edges() {
        assert_eq!(super::clamp_pan(500., 800., 1000.), 0.);
        assert_eq!(super::clamp_pan(500., 1600., 1000.), 300.);
        assert_eq!(super::clamp_pan(-1e9, 1600., 1000.), -300.);
        assert_eq!(super::clamp_pan(100., 1600., 1000.), 100.);
    }

    #[test]
    fn middle_mouse_pan_delta_handles_paged_and_vertical_modes() {
        use super::{Mode, drag_swipes_pages, pan_delta};
        use gpui::point;

        assert!(drag_swipes_pages(Mode::Paged, 1.0));
        assert!(!drag_swipes_pages(Mode::Paged, 1.5));
        assert!(!drag_swipes_pages(Mode::Vertical, 1.0));
        assert!(!drag_swipes_pages(Mode::Vertical, 1.5));

        let (paged_pan, paged_scroll) = pan_delta(Mode::Paged, point(10., -20.), 15., 35.);
        assert_eq!(paged_pan, point(25., 15.));
        assert_eq!(paged_scroll, 0.);

        let (vert_pan, vert_scroll) = pan_delta(Mode::Vertical, point(10., -20.), 15., 35.);
        assert_eq!(vert_pan, point(25., -20.));
        assert_eq!(vert_scroll, -35.);

        let (vert_pan_up, vert_scroll_up) = pan_delta(Mode::Vertical, point(0., 0.), -8., -40.);
        assert_eq!(vert_pan_up, point(-8., 0.));
        assert_eq!(vert_scroll_up, 40.);
    }

    #[test]
    fn scrubber_maps_and_spaces_pages() {
        assert_eq!(super::scrub_index(-1., 10), 0);
        assert_eq!(super::scrub_index(0.5, 11), 5);
        assert_eq!(super::scrub_index(2., 10), 9);
        assert_eq!(super::dot_step(600., 30), 1);
        assert_eq!(super::dot_step(600., 200), 5);
    }

    #[test]
    fn wheel_turn_direction_and_slide_match_reading_order() {
        use super::{
            slide_step, turn_companion_side, turn_slide_from_drag, wheel_discrete_dir,
            wheel_precise_step,
        };

        // Vertical wheel: scroll down turns next, scroll up turns previous.
        assert_eq!(wheel_discrete_dir(0., -80., 1, false), Some(1));
        assert_eq!(wheel_discrete_dir(0., 80., -1, false), Some(-1));
        // Horizontal wheel follows swipe direction (matches LTR / RTL).
        assert_eq!(wheel_discrete_dir(-80., 0., 1, false), Some(1));
        assert_eq!(wheel_discrete_dir(-80., 0., -1, false), Some(-1));
        assert_eq!(wheel_discrete_dir(0., 0., 1, false), None);

        // Inverting reverses both vertical and horizontal wheel directions as well as precise scrolling.
        assert_eq!(wheel_discrete_dir(0., -80., 1, true), Some(-1));
        assert_eq!(wheel_discrete_dir(0., 80., -1, true), Some(1));
        assert_eq!(wheel_discrete_dir(-80., 0., 1, true), Some(-1));
        assert_eq!(wheel_discrete_dir(-80., 0., -1, true), Some(1));
        assert_eq!(wheel_precise_step(0., -20., 1, false), 20.);
        assert_eq!(wheel_precise_step(0., -20., 1, true), -20.);
        assert_eq!(wheel_precise_step(-20., 0., -1, false), -20.);
        assert_eq!(wheel_precise_step(-20., 0., -1, true), 20.);

        // Discrete turn slide starts at full stride; outgoing companion sits on the opposite side.
        assert_eq!(turn_slide_from_drag(0., 1, 1, 1000.), 1000.);
        assert_eq!(turn_slide_from_drag(0., -1, 1, 1000.), -1000.);
        assert_eq!(turn_slide_from_drag(0., 1, -1, 1000.), -1000.);
        assert_eq!(turn_slide_from_drag(0., 0, 1, 1000.), 0.);
        assert_eq!(turn_companion_side(1, 1), -1);
        assert_eq!(turn_companion_side(-1, 1), 1);
        assert_eq!(turn_companion_side(1, -1), 1);

        // Slide eases down cleanly within a second even across a full stride.
        let (mut rem, mut frames) = (1200.0f32, 0);
        while rem.abs() >= 0.5 && frames < 60 {
            rem -= slide_step(rem, 1. / 60.);
            frames += 1;
        }
        assert!(rem.abs() < 0.5 && frames < 60);
    }

    #[test]
    fn ahead_chapters_queues_missing_upcoming_unread_only() {
        use serde_json::json;
        use std::collections::HashSet;

        // Newest-first: Ch.5 (0), Ch.4 (1), Ch.3 (2), Ch.2 (3), Ch.1 (4)
        let chapters = vec![
            json!({ "name": "Ch. 5", "url": "/5" }),
            json!({ "name": "Ch. 4", "url": "/4" }),
            json!({ "name": "Ch. 3", "url": "/3" }),
            json!({ "name": "Ch. 2", "url": "/2" }),
            json!({ "name": "Ch. 1", "url": "/1" }),
        ];
        // Reading Ch. 1 (index 4); Ch. 3 is already read, Ch. 2 is already downloaded.
        let read = vec![false, false, true, false, false];
        let have = crate::downloads::Downloaded::from_names(HashSet::from(["Ch. 2".to_string()]));
        let picked = super::ahead_chapters(&chapters, 4, 2, &read, &have);
        let names: Vec<&str> = picked.iter().map(|c| c["name"].as_str().unwrap()).collect();
        // Window of 2 unread upcoming chapters covers Ch. 2 (already downloaded) and Ch. 4.
        assert_eq!(names, vec!["Ch. 4"]);
    }

    #[test]
    fn zoom_animation_eases_out_and_clamps() {
        use super::ease_out_cubic as e;
        assert_eq!(e(-1.), 0.);
        assert_eq!(e(0.), 0.);
        assert_eq!(e(1.), 1.);
        assert_eq!(e(2.), 1.);
        // Most of the movement happens early
        assert!(e(0.5) > 0.8 && e(0.5) < 0.9);
    }

    #[test]
    fn split_wide_half_order() {
        use super::split_shows_left as l;
        // (second, rtl, invert)
        assert!(l(false, false, false) && !l(true, false, false));
        assert!(!l(false, true, false) && l(true, true, false));
        assert!(!l(false, false, true) && l(true, false, true));
        assert!(l(false, true, true) && !l(true, true, true));
    }

    #[test]
    fn custom_tap_zones_round_trip_and_support_legacy_grids() {
        use super::{
            TapAction, TapRect, default_custom_rects, parse_custom_tap_rects,
            serialize_custom_tap_rects, tap_zone_action,
        };
        use crate::store::TapZonePreset::Custom;

        // Bad or missing configs fall back to the default side zones
        assert_eq!(parse_custom_tap_rects(""), default_custom_rects());
        assert_eq!(parse_custom_tap_rects("pn"), default_custom_rects());
        assert_eq!(parse_custom_tap_rects("r:bad"), default_custom_rects());

        // Empty custom format keeps all areas as Menu
        assert!(parse_custom_tap_rects("r:").is_empty());
        assert_eq!(serialize_custom_tap_rects(&[]), "r:");
        assert_eq!(tap_zone_action(Custom, "r:", 0.1, 0.5), TapAction::Menu);

        // Legacy 3x3 grid: top row next, middle row menu, bottom row previous
        let legacy = parse_custom_tap_rects("nnnmmmppp");
        assert_eq!(legacy.len(), 2);
        assert_eq!(
            tap_zone_action(Custom, "nnnmmmppp", 0.5, 0.1),
            TapAction::Next
        );
        assert_eq!(
            tap_zone_action(Custom, "nnnmmmppp", 0.9, 0.5),
            TapAction::Menu
        );
        assert_eq!(
            tap_zone_action(Custom, "nnnmmmppp", 0.1, 0.9),
            TapAction::Prev
        );

        // Merged vertical columns in legacy grid match defaults (`p` left, `m` middle, `n` right)
        assert_eq!(parse_custom_tap_rects("pmnpmnpmn"), default_custom_rects());
        assert!(parse_custom_tap_rects("mmmmmmmmm").is_empty());

        // Freeform round-trip and overlapping rects resolve topmost-wins (last in list)
        let rects = vec![
            TapRect {
                left: 0.0,
                top: 0.0,
                right: 0.6,
                bottom: 1.0,
                action: TapAction::Prev,
            },
            TapRect {
                left: 0.3,
                top: 0.2,
                right: 0.9,
                bottom: 0.8,
                action: TapAction::Next,
            },
        ];
        let encoded = serialize_custom_tap_rects(&rects);
        assert!(encoded.starts_with("r:"));
        let decoded = parse_custom_tap_rects(&encoded);
        assert_eq!(decoded, rects);
        assert_eq!(tap_zone_action(Custom, &encoded, 0.1, 0.5), TapAction::Prev);
        assert_eq!(
            tap_zone_action(Custom, &encoded, 0.45, 0.5),
            TapAction::Next
        );
        assert_eq!(
            tap_zone_action(Custom, &encoded, 0.95, 0.5),
            TapAction::Menu
        );
    }

    #[test]
    fn tap_rect_hit_testing_and_drag_editing() {
        use super::{
            ResizeEdge, TapAction, TapRect, apply_tap_adjust, hit_test_tap_rect, pick_tap_rect,
            rect_from_drag,
        };

        let r = TapRect {
            left: 0.2,
            top: 0.2,
            right: 0.6,
            bottom: 0.6,
            action: TapAction::Next,
        };
        let tol = 0.03;

        // 4 corners, 4 edges, interior, outside
        assert_eq!(
            hit_test_tap_rect(r, 0.2, 0.2, tol, tol),
            Some(ResizeEdge::NW)
        );
        assert_eq!(
            hit_test_tap_rect(r, 0.6, 0.2, tol, tol),
            Some(ResizeEdge::NE)
        );
        assert_eq!(
            hit_test_tap_rect(r, 0.2, 0.6, tol, tol),
            Some(ResizeEdge::SW)
        );
        assert_eq!(
            hit_test_tap_rect(r, 0.6, 0.6, tol, tol),
            Some(ResizeEdge::SE)
        );
        assert_eq!(
            hit_test_tap_rect(r, 0.4, 0.2, tol, tol),
            Some(ResizeEdge::N)
        );
        assert_eq!(
            hit_test_tap_rect(r, 0.4, 0.6, tol, tol),
            Some(ResizeEdge::S)
        );
        assert_eq!(
            hit_test_tap_rect(r, 0.2, 0.4, tol, tol),
            Some(ResizeEdge::W)
        );
        assert_eq!(
            hit_test_tap_rect(r, 0.6, 0.4, tol, tol),
            Some(ResizeEdge::E)
        );
        assert_eq!(
            hit_test_tap_rect(r, 0.4, 0.4, tol, tol),
            Some(ResizeEdge::Move)
        );
        assert_eq!(hit_test_tap_rect(r, 0.1, 0.4, tol, tol), None);

        // Selection priority & topmost z-order
        let top = TapRect {
            left: 0.3,
            top: 0.3,
            right: 0.7,
            bottom: 0.7,
            action: TapAction::Prev,
        };
        assert_eq!(
            pick_tap_rect(&[r, top], None, 0.4, 0.4, tol, tol),
            Some((1, ResizeEdge::Move))
        );
        assert_eq!(
            pick_tap_rect(&[r, top], Some(0), 0.4, 0.4, tol, tol),
            Some((0, ResizeEdge::Move))
        );

        // Move clamps cleanly without shrinking
        let moved = apply_tap_adjust(r, ResizeEdge::Move, 0.8, -0.5);
        assert!((moved.left - 0.6).abs() < 1e-5 && (moved.right - 1.0).abs() < 1e-5);
        assert!(moved.top.abs() < 1e-5 && (moved.bottom - 0.4).abs() < 1e-5);

        // Resize clamps against opposite edge ± MIN_TAP_RECT and [0, 1]
        let resized = apply_tap_adjust(r, ResizeEdge::W, 0.9, 0.0);
        assert!(
            (resized.right - 0.6).abs() < 1e-5
                && (resized.right - resized.left - 0.04).abs() < 1e-5
        );
        let se = apply_tap_adjust(r, ResizeEdge::SE, 1.0, 1.0);
        assert_eq!(se.right, 1.0);
        assert_eq!(se.bottom, 1.0);

        // Drag creation handles reversed coordinates and rejects tiny clicks
        assert_eq!(rect_from_drag(0.1, 0.1, 0.12, 0.12, TapAction::Prev), None);
        let drawn = rect_from_drag(0.8, 0.7, 0.3, 0.2, TapAction::Prev).unwrap();
        assert_eq!(
            drawn,
            TapRect {
                left: 0.3,
                top: 0.2,
                right: 0.8,
                bottom: 0.7,
                action: TapAction::Prev
            }
        );
    }

    #[test]
    fn tap_invert_mirrors_zones() {
        use super::{TapAction, tap_action_for};
        use crate::store::{TapInvert, TapZonePreset};

        assert_eq!(
            tap_action_for(TapZonePreset::RightAndLeft, TapInvert::None, "", 0.1, 0.5),
            TapAction::Prev
        );
        assert_eq!(
            tap_action_for(
                TapZonePreset::RightAndLeft,
                TapInvert::Horizontal,
                "",
                0.1,
                0.5
            ),
            TapAction::Next
        );
        assert_eq!(
            tap_action_for(TapZonePreset::LShaped, TapInvert::Vertical, "", 0.5, 0.15),
            TapAction::Next
        );
        assert_eq!(
            tap_action_for(TapZonePreset::Kindle, TapInvert::Both, "", 0.8, 0.2),
            TapAction::Prev
        );
        assert_eq!(
            crate::store::Prefs::default().vertical_tap_zones(),
            TapZonePreset::Disabled
        );
    }

    #[test]
    fn reader_color_filter_computes_dim_and_tint_layers() {
        use crate::store::{ColorBlendMode, ReaderFilter};

        assert_eq!(
            super::filter_overlay_rgba(ReaderFilter::default()),
            (None, None)
        );
        assert_eq!(
            super::filter_overlay_rgba(ReaderFilter {
                custom_brightness: true,
                brightness: 45,
                enabled: false,
                ..Default::default()
            }),
            (None, None)
        );
        assert_eq!(
            super::filter_overlay_rgba(ReaderFilter {
                custom_brightness: true,
                brightness: -30,
                enabled: true,
                r: 255,
                g: 170,
                b: 68,
                a: 36,
                blend_mode: ColorBlendMode::Default,
                ..Default::default()
            }),
            (Some(76), Some(0xFFAA4424))
        );
        assert_eq!(
            super::filter_overlay_rgba(ReaderFilter {
                custom_brightness: true,
                brightness: -99,
                enabled: true,
                r: 200,
                g: 150,
                b: 80,
                a: 48,
                blend_mode: ColorBlendMode::Multiply,
                ..Default::default()
            }),
            (Some((75 * 255) / 100), None)
        );
        assert_eq!(
            super::filter_overlay_rgba(ReaderFilter {
                enabled: true,
                r: 85,
                g: 136,
                b: 255,
                a: 30,
                blend_mode: ColorBlendMode::Default,
                ..Default::default()
            }),
            (None, Some(0x5588FF1E))
        );
    }

    #[test]
    fn pages_fit_inside_the_window() {
        let window = size(px(1280.), px(800.));
        let w = super::fit_width((1000, 3000), window);
        assert!((w - 266.666).abs() < 0.01 && w * 3. <= 800.01);
        assert_eq!(super::fit_width((3000, 1000), window), 1280.);
        assert!((super::fit_width((400, 600), window) * 1.5 - 800.).abs() < 0.01);
    }

    /// Fetches until nothing more fits, holding `room` pages.
    fn preload(page: usize, next_up: usize, room: usize) -> Vec<usize> {
        let mut held: Vec<usize> = vec![];
        while let Some(i) = super::next_fetch(
            page,
            next_up,
            0..=7,
            |i| !held.contains(&i),
            |_| super::all_fit(&vec![Some(400); held.len() + 1], room * 400),
        ) {
            held.push(i);
        }
        held
    }

    #[test]
    fn preloading_stops_when_the_window_does_not_fit_the_cache() {
        assert_eq!(preload(2, 3, 5), [2, 3, 4, 5, 6]);
    }

    #[test]
    fn the_page_above_comes_first_when_reading_up() {
        assert_eq!(preload(3, 2, 2), [3, 2]);
        assert_eq!(preload(3, 4, 2), [3, 4]);
        assert_eq!(
            preload(0, 1, 1),
            [0, 1],
            "the next page loads even when it won't fit"
        );
    }

    #[test]
    fn pages_still_loading_count_towards_the_cache() {
        let (mb, budget) = (1 << 20, 128 << 20);
        let tall = Some(46 * mb);
        assert!(super::all_fit(&[tall, tall], budget));
        assert!(!super::all_fit(&[tall, tall, tall], budget));
        assert!(
            !super::all_fit(&[tall, None, None], budget),
            "an unknown size is taken to be as big"
        );
        assert!(super::all_fit(&[None, None, None], budget));
    }

    #[test]
    fn the_strip_turns_only_after_a_real_move_back() {
        let mut t = super::Track::default();
        t.follow(5, 1., 0.25);
        t.follow(5, 1.5, 0.25);
        t.follow(5, 1.4, 0.25);
        assert!(!t.up, "a nudge isn't a turn");
        t.follow(5, 1.6, 0.25);
        t.follow(5, 1.4, 0.25);
        assert!(!t.up, "reading on starts the count again");
        t.follow(5, 1.2, 0.25);
        assert!(t.up);
        t.follow(6, 0., 0.25);
        assert!(!t.up, "the page below means reading down");
    }

    #[test]
    fn a_page_entered_from_its_end_keeps_its_end_in_place() {
        let mut t = super::Track::default();
        t.follow(5, 0., 0.25);
        t.laid.insert(4, 1.42);
        t.laid.insert(6, 1.42);
        t.follow(4, 1.4, 0.25);
        assert_eq!(t.hold(15.), 15. - 1.42);
        assert_eq!(t.hold(1.42), 0.);
        t.follow(6, 0., 0.25);
        assert_eq!(t.hold(15.), 0., "read from its top, it grows downwards");
        t.land(4, 0.71, 0.25, 0.5, 1.42);
        assert_eq!(t.hold(15.), 0., "the slider isn't scrolling up");
    }

    #[test]
    fn a_slider_jump_remembers_how_far_down_the_page_it_landed() {
        let mut t = super::Track::default();
        t.follow(9, 0., 0.25);
        t.land(4, 1., 0.25, 0.5, 2.);
        t.follow(4, 1., 0.25);
        assert_eq!((t.landed, t.from_below), (Some(0.5), false));
        t.follow(4, 1.5, 0.25);
        assert_eq!(t.landed, Some(0.75), "scrolling on moves it along");
        t.follow(3, 1., 0.25);
        assert_eq!((t.landed, t.from_below), (None, true));
    }

    #[test]
    fn double_pages_pair_fit_and_step_around_wide_spreads() {
        let portrait = Some((1000, 1500));
        let wide = Some((2000, 1400));
        assert!(super::can_pair(portrait, portrait));
        assert!(!super::can_pair(wide, portrait));
        assert!(!super::can_pair(portrait, wide));
        assert!(!super::can_pair(portrait, None));

        // Stepping backward skips two portrait pages, or lands on a solo wide spread.
        assert_eq!(super::double_step_back(4, portrait, portrait), 2);
        assert_eq!(super::double_step_back(3, wide, portrait), 2);
        assert_eq!(super::double_step_back(3, portrait, wide), 2);
        assert_eq!(super::double_step_back(1, portrait, None), 0);
        // A page that isn't decoded yet could be wide, so only one page back.
        assert_eq!(super::double_step_back(4, None, portrait), 3);
        assert_eq!(super::double_step_back(4, portrait, None), 3);

        // Height-constrained pair on a wide window: both share full height.
        let (lw, rw, h) =
            super::fit_pair((1000, 1500), (1000, 1500), 0., size(px(1440.), px(900.)));
        assert!((h - 900.).abs() < 0.01 && (lw - 600.).abs() < 0.01 && (rw - 600.).abs() < 0.01);

        // Width-constrained pair on a narrow window: combined width equals viewport width.
        let (lw, rw, h) =
            super::fit_pair((1000, 1500), (1000, 1500), 0., size(px(1000.), px(900.)));
        assert!((lw + rw - 1000.).abs() < 0.01 && (h - 750.).abs() < 0.01);

        // Width-constrained pair with a 20px gap: pages + gap fit inside the viewport width.
        let (lw, rw, h) =
            super::fit_pair((1000, 1500), (1000, 1500), 20., size(px(1000.), px(900.)));
        assert!((lw + rw + 20. - 1000.).abs() < 0.01 && (h - 735.).abs() < 0.01);

        // Page gap cycles through presets and wraps back to 0.
        assert_eq!(super::next_page_gap(0), 8);
        assert_eq!(super::next_page_gap(8), 16);
        assert_eq!(super::next_page_gap(16), 24);
        assert_eq!(super::next_page_gap(24), 0);
    }

    #[test]
    fn zoom_pan_keeps_focal_point_fixed() {
        let p = super::zoom_pan(gpui::point(0., 0.), gpui::point(100., -50.), 2.0);
        assert_eq!(p, gpui::point(-100., 50.));

        let center = super::zoom_pan(gpui::point(40., -20.), gpui::point(0., 0.), 1.5);
        assert_eq!(center, gpui::point(60., -30.));
    }

    #[test]
    fn swipe_delta_turns_pages_past_threshold_in_ltr_and_rtl() {
        // Below threshold: no turn
        assert_eq!(super::swipe_delta(-40., 800., 1), None);
        assert_eq!(super::swipe_delta(40., 800., 1), None);

        // LTR (forward = 1): swipe left turns forward, swipe right turns back
        assert_eq!(super::swipe_delta(-125., 800., 1), Some(1));
        assert_eq!(super::swipe_delta(125., 800., 1), Some(-1));

        // RTL (forward = -1): swipe left turns backward (-1), swipe right turns forward (1)
        assert_eq!(super::swipe_delta(-125., 800., -1), Some(-1));
        assert_eq!(super::swipe_delta(125., 800., -1), Some(1));
    }

    #[test]
    fn transition_stride_is_symmetric_offscreen_at_rest_and_non_overlapping() {
        use super::transition_stride;

        let cases = [
            (1280., 600., 600., 16.),
            (1280., 1280., 600., 16.),
            (1280., 600., 1280., 24.),
            (1000., 1600., 1600., 16.),
        ];
        for (vw, a, b, gap) in cases {
            let s1 = transition_stride(vw, a, b, gap);
            let s2 = transition_stride(vw, b, a, gap);
            assert_eq!(s1, s2);
            // Companion edge clears the viewport edge by at least `gap` at rest.
            assert!(s1 - b * 0.5 >= vw * 0.5 + gap - 1e-3);
            // Centered slots separated by `s1` never overlap and stay at least `gap` apart.
            assert!(s1 - (a + b) * 0.5 >= gap - 1e-3);
        }
    }

    #[test]
    fn swipe_companion_and_drag_handoff_preserve_continuity() {
        use super::{swipe_companion, turn_companion_side, turn_slide_from_drag};

        // Tiny offsets do not pull in a neighbor yet.
        assert_eq!(swipe_companion(0.2, 1), None);
        assert_eq!(swipe_companion(-0.2, -1), None);

        // LTR: dragging left previews right-hand next (+1); dragging right previews left-hand prev (-1).
        assert_eq!(swipe_companion(-40., 1), Some((1, 1)));
        assert_eq!(swipe_companion(40., 1), Some((-1, -1)));
        // RTL: dragging right previews left-hand next (+1); dragging left previews right-hand prev (-1).
        assert_eq!(swipe_companion(40., -1), Some((-1, 1)));
        assert_eq!(swipe_companion(-40., -1), Some((1, -1)));

        let stride = 976.;
        // LTR forward drag (-200 px): incoming was at -200 + 976 = +776, outgoing stays at 776 - 976 = -200.
        let rem_ltr = turn_slide_from_drag(-200., 1, 1, stride);
        assert!((rem_ltr - 776.).abs() < 1e-3);
        let side_ltr = turn_companion_side(1, 1) as f32;
        assert!((rem_ltr + side_ltr * stride - (-200.)).abs() < 1e-3);

        // RTL forward drag (+240 px): incoming was at +240 - 976 = -736, outgoing stays at -736 + 976 = +240.
        let rem_rtl = turn_slide_from_drag(240., 1, -1, stride);
        assert!((rem_rtl - (-736.)).abs() < 1e-3);
        let side_rtl = turn_companion_side(1, -1) as f32;
        assert!((rem_rtl + side_rtl * stride - 240.).abs() < 1e-3);

        // Overshooting past a full stride snaps to 0 instead of bouncing past center.
        assert_eq!(turn_slide_from_drag(-1100., 1, 1, stride), 0.);
        assert_eq!(turn_slide_from_drag(1100., 1, -1, stride), 0.);
    }

    #[test]
    fn step_slot_covers_single_double_split_and_boundaries() {
        use super::{PageSlot, step_slot};

        let portrait = Some((1000, 1500));
        let wide = Some((2000, 1400));

        // Single-page stepping and chapter boundaries.
        assert_eq!(
            step_slot(0, false, -1, 5, false, false, false, None, None, false),
            None
        );
        assert_eq!(
            step_slot(4, false, 1, 5, false, false, false, None, None, false),
            None
        );
        assert_eq!(
            step_slot(1, false, 1, 5, false, false, false, None, None, false),
            Some(PageSlot {
                page: 2,
                split_second: false
            })
        );
        assert_eq!(
            step_slot(2, false, -1, 5, false, false, false, portrait, None, true),
            Some(PageSlot {
                page: 1,
                split_second: true
            })
        );

        // Split wide spread: first half -> second half -> next page, and back.
        assert_eq!(
            step_slot(2, false, 1, 5, false, true, false, None, None, false),
            Some(PageSlot {
                page: 2,
                split_second: true
            })
        );
        assert_eq!(
            step_slot(2, true, 1, 5, false, true, false, None, None, false),
            Some(PageSlot {
                page: 3,
                split_second: false
            })
        );
        assert_eq!(
            step_slot(2, true, -1, 5, false, true, false, None, None, false),
            Some(PageSlot {
                page: 2,
                split_second: false
            })
        );

        // Double-page spreads: paired steps by 2, solo wide steps by 1, backward respects wide pages.
        assert_eq!(
            step_slot(0, false, 1, 6, true, false, true, None, None, false),
            Some(PageSlot {
                page: 2,
                split_second: false
            })
        );
        assert_eq!(
            step_slot(2, false, 1, 6, true, false, false, None, None, false),
            Some(PageSlot {
                page: 3,
                split_second: false
            })
        );
        assert_eq!(
            step_slot(
                4, false, -1, 6, true, false, false, portrait, portrait, false
            ),
            Some(PageSlot {
                page: 2,
                split_second: false
            })
        );
        assert_eq!(
            step_slot(3, false, -1, 6, true, false, false, wide, portrait, true),
            Some(PageSlot {
                page: 2,
                split_second: true
            })
        );
        assert_eq!(
            step_slot(4, false, 1, 6, true, false, true, None, None, false),
            None
        );
    }

    #[test]
    fn chapter_gap_and_transition_card_visibility_match_animetail() {
        use super::{calculate_chapter_gap, should_show_transition_card};

        assert_eq!(calculate_chapter_gap(11.0, 10.0), 0);
        assert_eq!(calculate_chapter_gap(13.0, 10.0), 2);
        assert_eq!(calculate_chapter_gap(11.2, 10.5), 0);
        assert_eq!(calculate_chapter_gap(-1.0, 10.0), 0);
        assert_eq!(calculate_chapter_gap(10.0, -1.0), 0);

        assert!(should_show_transition_card(true, true, 0));
        assert!(should_show_transition_card(false, false, 0));
        assert!(should_show_transition_card(false, true, 2));
        assert!(!should_show_transition_card(false, true, 0));
    }

    #[test]
    fn step_paged_item_handles_chapter_transition_cards_and_return() {
        use super::{PageSlot, PagedItem, PagedStep, step_paged_item};

        let last = PageSlot {
            page: 4,
            split_second: false,
        };
        let first = PageSlot {
            page: 0,
            split_second: false,
        };

        // Past last page stops on NextTransition when transition cards are shown, then steps back or opens next chapter.
        assert_eq!(
            step_paged_item(PagedItem::Page(last), last, 1, None, true, true),
            PagedStep::Item(PagedItem::NextTransition)
        );
        assert_eq!(
            step_paged_item(PagedItem::NextTransition, last, -1, None, true, true),
            PagedStep::Item(PagedItem::Page(last))
        );
        assert_eq!(
            step_paged_item(PagedItem::NextTransition, last, 1, None, true, true),
            PagedStep::OpenNextChapter
        );

        // Before page 0 stops on PrevTransition when transition cards are shown, then steps back or opens prev chapter.
        assert_eq!(
            step_paged_item(PagedItem::Page(first), first, -1, None, true, true),
            PagedStep::Item(PagedItem::PrevTransition)
        );
        assert_eq!(
            step_paged_item(PagedItem::PrevTransition, first, 1, None, true, true),
            PagedStep::Item(PagedItem::Page(first))
        );
        assert_eq!(
            step_paged_item(PagedItem::PrevTransition, first, -1, None, true, true),
            PagedStep::OpenPrevChapter
        );

        // Skipping transition cards when disabled and consecutive jumps straight to chapter open.
        assert_eq!(
            step_paged_item(PagedItem::Page(last), last, 1, None, false, false),
            PagedStep::OpenNextChapter
        );
        assert_eq!(
            step_paged_item(PagedItem::Page(first), first, -1, None, false, false),
            PagedStep::OpenPrevChapter
        );
    }

    #[test]
    fn scrubber_layout_and_height_behave_across_modes() {
        use super::{Mode, scrubber_layout};
        use crate::store::{Prefs, ScrubberPosition};

        assert_eq!(
            scrubber_layout(ScrubberPosition::Auto, Mode::Paged),
            (false, false)
        );
        assert_eq!(
            scrubber_layout(ScrubberPosition::Auto, Mode::Vertical),
            (true, false)
        );
        assert_eq!(
            scrubber_layout(ScrubberPosition::Bottom, Mode::Paged),
            (false, false)
        );
        assert_eq!(
            scrubber_layout(ScrubberPosition::Bottom, Mode::Vertical),
            (false, false)
        );
        assert_eq!(
            scrubber_layout(ScrubberPosition::Left, Mode::Paged),
            (true, true)
        );
        assert_eq!(
            scrubber_layout(ScrubberPosition::Left, Mode::Vertical),
            (true, true)
        );
        assert_eq!(
            scrubber_layout(ScrubberPosition::Right, Mode::Paged),
            (true, false)
        );
        assert_eq!(
            scrubber_layout(ScrubberPosition::Right, Mode::Vertical),
            (true, false)
        );

        let mut p = Prefs::default();
        assert_eq!(p.scrubber_height(), 75);
        p.scrubber_height_pct = 10;
        assert_eq!(p.scrubber_height(), 40);
        p.scrubber_height_pct = 120;
        assert_eq!(p.scrubber_height(), 100);
        p.scrubber_height_pct = 65;
        assert_eq!(p.scrubber_height(), 65);

        use super::reader_bar_offsets;
        use crate::store::ReaderBarPosition;
        assert_eq!(
            reader_bar_offsets(ReaderBarPosition::Bottom, false, false, None, None),
            (84., 16., 10., 28., 24.)
        );
        assert_eq!(
            reader_bar_offsets(ReaderBarPosition::Bottom, false, false, None, Some(80.)),
            (118., 16., 10., 28., 24.)
        );
        assert_eq!(
            reader_bar_offsets(ReaderBarPosition::Top, false, false, None, None),
            (24., 16., 10., 28., 80.)
        );
        assert_eq!(
            reader_bar_offsets(ReaderBarPosition::Top, false, false, None, Some(70.)),
            (24., 16., 10., 28., 104.)
        );
        assert_eq!(
            reader_bar_offsets(ReaderBarPosition::Left, true, true, None, None),
            (24., 152., 10., 28., 24.)
        );
        assert_eq!(
            reader_bar_offsets(ReaderBarPosition::Left, true, true, Some(200.), None),
            (24., 228., 10., 28., 24.)
        );
        assert_eq!(
            reader_bar_offsets(ReaderBarPosition::Left, true, false, None, None),
            (24., 16., 10., 28., 24.)
        );
        assert_eq!(
            reader_bar_offsets(ReaderBarPosition::Right, true, false, None, None),
            (24., 152., 10., 152., 24.)
        );
        assert_eq!(
            reader_bar_offsets(ReaderBarPosition::Right, true, false, Some(180.), None),
            (24., 208., 10., 208., 24.)
        );
        assert_eq!(
            reader_bar_offsets(ReaderBarPosition::Right, true, true, None, None),
            (24., 16., 10., 152., 24.)
        );
    }

    #[test]
    fn tap_zone_presets_map_positions_correctly() {
        use super::{TapAction, tap_zone_action};
        use crate::store::TapZonePreset;

        // Right & left: 25% edges, 50% center menu
        assert_eq!(
            tap_zone_action(TapZonePreset::RightAndLeft, "", 0.10, 0.50),
            TapAction::Prev
        );
        assert_eq!(
            tap_zone_action(TapZonePreset::RightAndLeft, "", 0.50, 0.50),
            TapAction::Menu
        );
        assert_eq!(
            tap_zone_action(TapZonePreset::RightAndLeft, "", 0.90, 0.50),
            TapAction::Next
        );

        // Edge: left & right edges are Next, bottom center is Prev, top center is Menu
        assert_eq!(
            tap_zone_action(TapZonePreset::Edge, "", 0.10, 0.20),
            TapAction::Next
        );
        assert_eq!(
            tap_zone_action(TapZonePreset::Edge, "", 0.90, 0.20),
            TapAction::Next
        );
        assert_eq!(
            tap_zone_action(TapZonePreset::Edge, "", 0.50, 0.80),
            TapAction::Prev
        );
        assert_eq!(
            tap_zone_action(TapZonePreset::Edge, "", 0.50, 0.30),
            TapAction::Menu
        );

        // L-shaped: top band & left band are Prev, bottom band & right band are Next, center is Menu
        assert_eq!(
            tap_zone_action(TapZonePreset::LShaped, "", 0.50, 0.15),
            TapAction::Prev
        );
        assert_eq!(
            tap_zone_action(TapZonePreset::LShaped, "", 0.10, 0.50),
            TapAction::Prev
        );
        assert_eq!(
            tap_zone_action(TapZonePreset::LShaped, "", 0.50, 0.50),
            TapAction::Menu
        );
        assert_eq!(
            tap_zone_action(TapZonePreset::LShaped, "", 0.90, 0.50),
            TapAction::Next
        );
        assert_eq!(
            tap_zone_action(TapZonePreset::LShaped, "", 0.50, 0.85),
            TapAction::Next
        );

        // Kindle: top strip is Menu, lower left is Prev, lower right is Next
        assert_eq!(
            tap_zone_action(TapZonePreset::Kindle, "", 0.50, 0.15),
            TapAction::Menu
        );
        assert_eq!(
            tap_zone_action(TapZonePreset::Kindle, "", 0.20, 0.60),
            TapAction::Prev
        );
        assert_eq!(
            tap_zone_action(TapZonePreset::Kindle, "", 0.60, 0.60),
            TapAction::Next
        );

        // Disabled: whole page toggles menu
        assert_eq!(
            tap_zone_action(TapZonePreset::Disabled, "", 0.10, 0.50),
            TapAction::Menu
        );
        assert_eq!(
            tap_zone_action(TapZonePreset::Disabled, "", 0.90, 0.50),
            TapAction::Menu
        );
    }

    #[test]
    fn reader_bar_visibility_defaults_and_toggles() {
        use crate::store::{Prefs, ReaderBarButton};

        let mut p = Prefs::default();
        for btn in [
            ReaderBarButton::Chapters,
            ReaderBarButton::ReadingMode,
            ReaderBarButton::PageLayout,
            ReaderBarButton::PageGap,
            ReaderBarButton::Zoom,
        ] {
            assert!(p.reader_bar_shows(btn));
        }

        p.reader_bar_hidden = vec![ReaderBarButton::PageGap, ReaderBarButton::Zoom];
        assert!(p.reader_bar_shows(ReaderBarButton::Chapters));
        assert!(p.reader_bar_shows(ReaderBarButton::ReadingMode));
        assert!(p.reader_bar_shows(ReaderBarButton::PageLayout));
        assert!(!p.reader_bar_shows(ReaderBarButton::PageGap));
        assert!(!p.reader_bar_shows(ReaderBarButton::Zoom));
    }

    #[test]
    fn page_position_reserves_total_width() {
        use super::format_page_position;

        assert_eq!(format_page_position(0, 0, 0), "");
        assert_eq!(format_page_position(0, 0, 23), "p. 1 / 23");
        assert_eq!(format_page_position(22, 22, 23), "p.23 / 23");
        assert_eq!(
            format_page_position(0, 0, 23).len(),
            format_page_position(22, 22, 23).len()
        );
        assert_eq!(format_page_position(1, 2, 120), "p.  2–  3 / 120");
    }

    #[test]
    fn settings_dialog_layout_uses_columns_in_landscape() {
        use super::settings_dialog_layout;

        assert_eq!(settings_dialog_layout(800., 1280., 1.0), (1, 460.));
        assert_eq!(settings_dialog_layout(900., 900., 1.0), (1, 460.));
        assert_eq!(settings_dialog_layout(520., 400., 1.0), (1, 460.));
        assert_eq!(settings_dialog_layout(680., 500., 1.0), (2, 520.));
        assert_eq!(settings_dialog_layout(1280., 720., 1.0), (3, 680.));
        assert_eq!(settings_dialog_layout(1000., 700., 1.5), (2, 520.));
    }

    #[test]
    fn reader_background_colors_pick_readable_contrast() {
        use super::{reader_bg_color, reader_fg_color};
        use crate::store::ReaderBackground;

        assert_eq!(
            reader_bg_color(ReaderBackground::Theme, 0x112233, None),
            0x112233
        );
        assert_eq!(
            reader_fg_color(ReaderBackground::Theme, 0xAABBCC, None),
            0xAABBCC
        );
        assert_eq!(
            reader_bg_color(ReaderBackground::Black, 0x112233, None),
            0x000000
        );
        assert_eq!(
            reader_fg_color(ReaderBackground::Black, 0xAABBCC, None),
            0xE6E7EB
        );
        assert_eq!(
            reader_bg_color(ReaderBackground::Gray, 0x112233, None),
            0x202125
        );
        assert_eq!(
            reader_fg_color(ReaderBackground::Gray, 0xAABBCC, None),
            0xE6E7EB
        );
        assert_eq!(
            reader_bg_color(ReaderBackground::White, 0x112233, None),
            0xFFFFFF
        );
        assert_eq!(
            reader_fg_color(ReaderBackground::White, 0xAABBCC, None),
            0x1A1B1E
        );
        assert_eq!(
            reader_bg_color(ReaderBackground::Automatic, 0x112233, None),
            0x112233
        );
        assert_eq!(
            reader_fg_color(ReaderBackground::Automatic, 0xAABBCC, None),
            0xAABBCC
        );
        assert_eq!(
            reader_bg_color(ReaderBackground::Automatic, 0x112233, Some(0xF5F5F5)),
            0xF5F5F5
        );
        assert_eq!(
            reader_fg_color(ReaderBackground::Automatic, 0xAABBCC, Some(0xF5F5F5)),
            0x1A1B1E
        );
        assert_eq!(
            reader_bg_color(ReaderBackground::Automatic, 0x112233, Some(0x101010)),
            0x101010
        );
        assert_eq!(
            reader_fg_color(ReaderBackground::Automatic, 0xAABBCC, Some(0x101010)),
            0xE6E7EB
        );
    }

    #[test]
    fn webtoon_detection_matches_animetail_heuristics() {
        use super::{
            WebtoonVerdict, extract_manga_genres, webtoon_verdict_from_metadata,
            webtoon_verdict_from_pages,
        };

        // Metadata detection via tags and source name
        assert_eq!(
            webtoon_verdict_from_metadata(&["Action".into(), "Long Strip".into()], "MangaDex"),
            WebtoonVerdict::Webtoon
        );
        assert_eq!(
            webtoon_verdict_from_metadata(&["Manhwa".into()], "OtherSource"),
            WebtoonVerdict::Webtoon
        );
        assert_eq!(
            webtoon_verdict_from_metadata(&["Comedy".into()], "Toonily"),
            WebtoonVerdict::Webtoon
        );
        assert_eq!(
            webtoon_verdict_from_metadata(&["Action".into(), "Adventure".into()], "MangaDex"),
            WebtoonVerdict::Undecided
        );

        let arr = serde_json::json!({ "genre": ["Fantasy", "Webtoon"] });
        assert_eq!(extract_manga_genres(&arr), vec!["Fantasy", "Webtoon"]);
        let csv = serde_json::json!({ "genre": "Action, Long Strip" });
        assert_eq!(extract_manga_genres(&csv), vec!["Action", "Long Strip"]);

        // Page dimension heuristic (ratio >= 2.5, sample size 4, >= 2/3 tall)
        assert_eq!(
            webtoon_verdict_from_pages(&[(800, 2400), (800, 2400), (800, 2400)], 10),
            WebtoonVerdict::Undecided
        );
        assert_eq!(
            webtoon_verdict_from_pages(&[(800, 2400), (800, 2400), (800, 2400), (800, 1200)], 10),
            WebtoonVerdict::Webtoon
        );
        assert_eq!(
            webtoon_verdict_from_pages(&[(800, 2400), (800, 2400), (800, 1200), (800, 1200)], 10),
            WebtoonVerdict::NotWebtoon
        );
        assert_eq!(
            webtoon_verdict_from_pages(&[(800, 2400), (800, 2400), (800, 1200)], 3),
            WebtoonVerdict::Webtoon
        );
        assert_eq!(
            webtoon_verdict_from_pages(&[(800, 2400)], 1),
            WebtoonVerdict::Webtoon
        );
    }

    #[test]
    fn image_scale_and_webtoon_padding_size_pages() {
        use super::{scaled_page_width, vertical_column_width};
        use crate::store::ImageScale;

        let vp = size(px(1280.), px(800.));
        // Portrait page 1000x1500
        assert!(
            (scaled_page_width((1000, 1500), vp, ImageScale::FitScreen, 2.0)
                - (800. * 1000. / 1500.))
                .abs()
                < 0.01
        );
        assert_eq!(
            scaled_page_width((1000, 1500), vp, ImageScale::FitWidth, 2.0),
            1280.
        );
        assert!(
            (scaled_page_width((1000, 1500), vp, ImageScale::FitHeight, 2.0)
                - (800. * 1000. / 1500.))
                .abs()
                < 0.01
        );
        assert_eq!(
            scaled_page_width((1000, 1500), vp, ImageScale::Original, 2.0),
            500.
        );
        // Wide page 2400x1000: FitHeight expands beyond 1280px width while FitScreen stays 1280px
        assert!(
            (scaled_page_width((2400, 1000), vp, ImageScale::FitScreen, 1.0) - 1280.).abs() < 0.01
        );
        assert!(
            (scaled_page_width((2400, 1000), vp, ImageScale::FitHeight, 1.0) - 1920.).abs() < 0.01
        );

        // Webtoon column width respects side padding up to 25% per side
        assert_eq!(vertical_column_width(1280., 0), 900.);
        assert_eq!(vertical_column_width(1280., 10), 720.);
        assert_eq!(vertical_column_width(1280., 25), 450.);
        assert_eq!(vertical_column_width(1280., 40), 450.);
    }

    #[test]
    fn series_reading_mode_resolves_default_and_overrides() {
        use super::{Mode, resolve_reading_mode};
        use crate::store::{Prefs, SeriesReadingMode};

        let mut prefs = Prefs::default();
        assert_eq!(
            resolve_reading_mode(SeriesReadingMode::Default, &prefs),
            (Mode::Paged, true)
        );
        assert_eq!(
            resolve_reading_mode(SeriesReadingMode::Ltr, &prefs),
            (Mode::Paged, false)
        );
        assert_eq!(
            resolve_reading_mode(SeriesReadingMode::Vertical, &prefs),
            (Mode::Vertical, true)
        );

        prefs.right_to_left = false;
        prefs.vertical_reader = true;
        assert_eq!(
            resolve_reading_mode(SeriesReadingMode::Default, &prefs),
            (Mode::Vertical, false)
        );
        assert_eq!(
            resolve_reading_mode(SeriesReadingMode::Ltr, &prefs),
            (Mode::Paged, false)
        );
        assert_eq!(
            resolve_reading_mode(SeriesReadingMode::Rtl, &prefs),
            (Mode::Paged, true)
        );
    }

    #[test]
    fn zoom_start_initial_pan_handles_ltr_and_rtl() {
        use super::{clamp_pan, initial_pan};
        use crate::store::ZoomStartPosition;

        let auto_ltr = initial_pan(ZoomStartPosition::Automatic, false);
        assert!(auto_ltr.x > 0. && auto_ltr.y > 0.);
        assert_eq!(clamp_pan(auto_ltr.x, 2000., 1000.), 500.);
        assert_eq!(clamp_pan(auto_ltr.y, 2000., 1000.), 500.);

        let auto_rtl = initial_pan(ZoomStartPosition::Automatic, true);
        assert!(auto_rtl.x < 0. && auto_rtl.y > 0.);
        assert_eq!(clamp_pan(auto_rtl.x, 2000., 1000.), -500.);

        assert!(initial_pan(ZoomStartPosition::Left, true).x > 0.);
        assert!(initial_pan(ZoomStartPosition::Right, false).x < 0.);
        let center = initial_pan(ZoomStartPosition::Center, false);
        assert_eq!((center.x, center.y), (0., 0.));
    }

    #[test]
    fn eink_flash_interval_and_steps() {
        use super::{flash_steps, should_flash};
        use crate::store::FlashColor;

        assert!(should_flash(1, 1) && should_flash(2, 1));
        assert!(
            !should_flash(1, 3) && !should_flash(2, 3) && should_flash(3, 3) && should_flash(6, 3)
        );

        assert_eq!(flash_steps(FlashColor::Black, 250), vec![(0x000000, 250)]);
        assert_eq!(flash_steps(FlashColor::White, 50), vec![(0xFFFFFF, 100)]);
        assert_eq!(
            flash_steps(FlashColor::WhiteAndBlack, 251),
            vec![(0xFFFFFF, 125), (0x000000, 126)]
        );
    }

    #[test]
    fn export_helpers_format_dedup_and_stitch_spreads() {
        use super::{combine_spread_bytes, export_filename, image_ext, unique_export_path};

        assert_eq!(image_ext(&[0x89, b'P', b'N', b'G', 0, 0]), "png");
        assert_eq!(image_ext(b"RIFF\x00\x00\x00\x00WEBPVP8 "), "webp");
        assert_eq!(image_ext(b"GIF89a"), "gif");
        assert_eq!(image_ext(&[0xFF, 0x0A, 0x00]), "jxl");
        assert_eq!(
            image_ext(&[0x00, 0x00, 0x00, 0x0C, b'J', b'X', b'L', b' ']),
            "jxl"
        );
        assert_eq!(image_ext(&[0xFF, 0xD8, 0xFF]), "jpg");

        assert_eq!(
            export_filename("Witch Hat: Atelier?", "Ch. 12 / Vol. 3", 7, None, "png"),
            "Witch Hat_ Atelier_ - Ch. 12 _ Vol. 3 - p007.png"
        );
        assert_eq!(
            export_filename("...", "", 12, Some(13), "png"),
            "page - page - p012-013.png"
        );

        let dir = std::env::temp_dir().join(format!("nano-export-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p0 = unique_export_path(&dir, "shot.png");
        assert_eq!(p0, dir.join("shot.png"));
        std::fs::write(&p0, b"1").unwrap();
        let p1 = unique_export_path(&dir, "shot.png");
        assert_eq!(p1, dir.join("shot (1).png"));
        std::fs::write(&p1, b"2").unwrap();
        assert_eq!(
            unique_export_path(&dir, "shot.png"),
            dir.join("shot (2).png")
        );
        let _ = std::fs::remove_dir_all(&dir);

        let mut left_buf = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            2,
            4,
            image::Rgba([255, 0, 0, 255]),
        ))
        .write_to(&mut left_buf, image::ImageFormat::Png)
        .unwrap();
        let mut right_buf = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            3,
            2,
            image::Rgba([0, 0, 255, 255]),
        ))
        .write_to(&mut right_buf, image::ImageFormat::Png)
        .unwrap();

        let combined = combine_spread_bytes(left_buf.get_ref(), right_buf.get_ref()).unwrap();
        let decoded = image::load_from_memory(&combined).unwrap().into_rgba8();
        assert_eq!(decoded.dimensions(), (5, 4));
        assert_eq!(decoded.get_pixel(0, 1).0, [255, 0, 0, 255]);
        assert_eq!(decoded.get_pixel(2, 1).0, [0, 0, 255, 255]);
        assert_eq!(decoded.get_pixel(4, 2).0, [0, 0, 255, 255]);
    }

    #[test]
    fn paged_layout_nav_to_pan_export_folder_and_reading_mode_toast() {
        use super::{
            Mode, effective_double_page, export_target_dir, navigate_pan_step,
            reading_mode_toast_label, spread_is_ltr,
        };
        use crate::store::{DoubleTapAnimSpeed, PageLayout, Prefs};

        assert!(!effective_double_page(PageLayout::Single, 1600., 900.));
        assert!(effective_double_page(PageLayout::Double, 800., 1200.));
        assert!(effective_double_page(PageLayout::Automatic, 1600., 900.));
        assert!(!effective_double_page(PageLayout::Automatic, 800., 1200.));

        assert!(spread_is_ltr(false, false));
        assert!(!spread_is_ltr(false, true));
        assert!(!spread_is_ltr(true, false));
        assert!(spread_is_ltr(true, true));

        // Zoomed content 1600px inside 1000px viewport -> room 300px each side.
        assert_eq!(navigate_pan_step(300., 1600., 1000., 1), Some(-300.));
        assert_eq!(navigate_pan_step(-300., 1600., 1000., 1), None);
        assert_eq!(navigate_pan_step(-300., 1600., 1000., -1), Some(300.));
        assert_eq!(navigate_pan_step(300., 1600., 1000., -1), None);
        assert_eq!(navigate_pan_step(0., 800., 1000., 1), None);

        let base = std::path::Path::new("/exports");
        assert_eq!(export_target_dir(base, "Series: One?", false), base);
        assert_eq!(
            export_target_dir(base, "Series: One?", true),
            base.join("Series_ One_")
        );

        assert_eq!(
            reading_mode_toast_label(Mode::Paged, false),
            "Left to right"
        );
        assert_eq!(reading_mode_toast_label(Mode::Paged, true), "Right to left");
        assert_eq!(reading_mode_toast_label(Mode::Vertical, true), "Long strip");

        assert_eq!(DoubleTapAnimSpeed::Normal.duration_secs(), 0.50);
        assert_eq!(DoubleTapAnimSpeed::Fast.duration_secs(), 0.25);
        assert_eq!(DoubleTapAnimSpeed::Off.duration_secs(), 0.0);

        let mut p = Prefs::default();
        assert_eq!(p.preload_size_clamped(), 4);
        p.preload_size = 2;
        assert_eq!(p.preload_size_clamped(), 4);
        p.preload_size = 50;
        assert_eq!(p.preload_size_clamped(), 20);
    }

    #[test]
    fn wheel_sensitivity_scales_threshold_and_discrete_notches() {
        use super::{wheel_discrete_step, wheel_turn_threshold};

        let normal = wheel_turn_threshold(800., 100);
        let sensitive = wheel_turn_threshold(800., 200);
        let stiff = wheel_turn_threshold(800., 50);
        assert!((normal - 384.).abs() < 0.01);
        assert!((sensitive - 192.).abs() < 0.01);
        assert!((stiff - 768.).abs() < 0.01);

        let mut accum = 0.;
        assert_eq!(wheel_discrete_step(&mut accum, 1, 100), None);
        assert_eq!(wheel_discrete_step(&mut accum, 1, 100), None);
        assert_eq!(wheel_discrete_step(&mut accum, 1, 100), None);
        assert_eq!(wheel_discrete_step(&mut accum, 1, 100), Some(1));
        assert_eq!(accum, 0.);

        assert_eq!(wheel_discrete_step(&mut accum, 1, 200), None);
        assert_eq!(wheel_discrete_step(&mut accum, 1, 200), Some(1));

        // Reversing direction clears partial notch accumulation instead of fighting it.
        assert_eq!(wheel_discrete_step(&mut accum, 1, 200), None);
        assert_eq!(wheel_discrete_step(&mut accum, -1, 200), None);
        assert_eq!(wheel_discrete_step(&mut accum, -1, 200), Some(-1));
    }

    #[test]
    fn cover_export_helpers_detect_formats_and_avoid_overwrites() {
        use super::{cover_export_filename, export_target_dir, image_ext, unique_export_path};

        assert_eq!(image_ext(b"\x89PNG\r\n\x1a\n"), "png");
        assert_eq!(image_ext(b"RIFF1234WEBP"), "webp");
        assert_eq!(image_ext(b"GIF89a"), "gif");
        assert_eq!(image_ext(b"\x00\x00\x00\x0cJXL "), "jxl");
        assert_eq!(image_ext(b"\x00\x00\x00\x1cftypavif"), "avif");
        assert_eq!(image_ext(b"\xff\xd8\xff\xe0"), "jpg");

        assert_eq!(
            cover_export_filename("Witch Hat Atelier", "webp"),
            "Witch Hat Atelier - cover.webp"
        );
        assert_eq!(cover_export_filename("A:B/C?", "png"), "A_B_C_ - cover.png");

        let root = std::env::temp_dir().join(format!("nano-cover-export-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let nested = export_target_dir(&root, "Witch Hat", true);
        assert_eq!(nested, root.join("Witch Hat"));
        assert_eq!(export_target_dir(&root, "Witch Hat", false), root);

        std::fs::create_dir_all(&nested).unwrap();
        let first = unique_export_path(&nested, "Witch Hat - cover.png");
        assert_eq!(first, nested.join("Witch Hat - cover.png"));
        std::fs::write(&first, b"cover").unwrap();
        let second = unique_export_path(&nested, "Witch Hat - cover.png");
        assert_eq!(second, nested.join("Witch Hat - cover (1).png"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn spread_side_indices_match_reading_direction_and_invert() {
        use super::{export_filename, spread_side_indices};

        // LTR: page on left, page + 1 on right.
        assert_eq!(spread_side_indices(4, false, false), (4, 5));
        // RTL (manga): page + 1 on left, page on right.
        assert_eq!(spread_side_indices(4, true, false), (5, 4));
        // Inverted swaps them back.
        assert_eq!(spread_side_indices(4, false, true), (5, 4));
        assert_eq!(spread_side_indices(4, true, true), (4, 5));

        let (left, right) = spread_side_indices(4, true, false);
        assert_eq!(
            export_filename("Witch Hat", "Ch.1", left + 1, None, "jpg"),
            "Witch Hat - Ch.1 - p006.jpg"
        );
        assert_eq!(
            export_filename("Witch Hat", "Ch.1", right + 1, None, "jpg"),
            "Witch Hat - Ch.1 - p005.jpg"
        );
    }
}

pub(crate) fn image_ext(bytes: &[u8]) -> &'static str {
    match bytes {
        b if b.starts_with(&[0x89, b'P', b'N', b'G']) => "png",
        b if b.starts_with(b"RIFF") && b.len() >= 12 && &b[8..12] == b"WEBP" => "webp",
        b if b.starts_with(b"GIF8") => "gif",
        b if b.starts_with(&[0xFF, 0x0A])
            || b.starts_with(&[0x00, 0x00, 0x00, 0x0C, b'J', b'X', b'L', b' ']) =>
        {
            "jxl"
        }
        b if b.len() >= 12
            && &b[4..8] == b"ftyp"
            && (&b[8..12] == b"avif" || &b[8..12] == b"avis") =>
        {
            "avif"
        }
        _ => "jpg",
    }
}

pub(crate) fn sanitize_filename_part(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = collapsed.trim_matches(|c: char| c == ' ' || c == '.');
    let truncated: String = trimmed.chars().take(60).collect();
    let final_part = truncated.trim_matches(|c: char| c == ' ' || c == '.');
    if final_part.is_empty() {
        "page".into()
    } else {
        final_part.to_string()
    }
}

pub(crate) fn export_target_dir(
    base: &std::path::Path,
    series: &str,
    folder_per_manga: bool,
) -> PathBuf {
    if folder_per_manga {
        base.join(sanitize_filename_part(series))
    } else {
        base.to_path_buf()
    }
}

pub(crate) fn cover_export_filename(series: &str, ext: &str) -> String {
    format!("{} - cover.{ext}", sanitize_filename_part(series))
}

fn export_filename(
    series: &str,
    chapter: &str,
    first_page: usize,
    second_page: Option<usize>,
    ext: &str,
) -> String {
    let series = sanitize_filename_part(series);
    let chapter = sanitize_filename_part(chapter);
    match second_page {
        Some(second) => format!("{series} - {chapter} - p{first_page:03}-{second:03}.{ext}"),
        None => format!("{series} - {chapter} - p{first_page:03}.{ext}"),
    }
}

pub(crate) fn unique_export_path(dir: &std::path::Path, filename: &str) -> std::path::PathBuf {
    let candidate = dir.join(filename);
    if !candidate.exists() {
        return candidate;
    }
    let path = std::path::Path::new(filename);
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("page");
    let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("");
    for i in 1usize.. {
        let next = if ext.is_empty() {
            format!("{stem} ({i})")
        } else {
            format!("{stem} ({i}).{ext}")
        };
        let trial = dir.join(next);
        if !trial.exists() {
            return trial;
        }
    }
    candidate
}

fn combine_spread_bytes(left_bytes: &[u8], right_bytes: &[u8]) -> Result<Vec<u8>, String> {
    let left = crate::images::open(left_bytes)?.into_rgba8();
    let right = crate::images::open(right_bytes)?.into_rgba8();
    let width = left.width() + right.width();
    let height = left.height().max(right.height());
    let mut canvas = image::RgbaImage::from_pixel(width, height, image::Rgba([0, 0, 0, 255]));
    image::imageops::overlay(
        &mut canvas,
        &left,
        0,
        i64::from((height - left.height()) / 2),
    );
    image::imageops::overlay(
        &mut canvas,
        &right,
        i64::from(left.width()),
        i64::from((height - right.height()) / 2),
    );
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(canvas)
        .write_to(&mut out, image::ImageFormat::Png)
        .map_err(|e| format!("Encode failed: {e}"))?;
    Ok(out.into_inner())
}

fn initial_pan(pos: crate::store::ZoomStartPosition, rtl: bool) -> Point<f32> {
    match pos {
        crate::store::ZoomStartPosition::Automatic => {
            if rtl {
                point(-1e9, 1e9)
            } else {
                point(1e9, 1e9)
            }
        }
        crate::store::ZoomStartPosition::Left => point(1e9, 1e9),
        crate::store::ZoomStartPosition::Right => point(-1e9, 1e9),
        crate::store::ZoomStartPosition::Center => point(0., 0.),
    }
}

fn should_flash(turn: u32, interval: u32) -> bool {
    interval <= 1 || turn.is_multiple_of(interval)
}

fn flash_steps(color: crate::store::FlashColor, duration_ms: u32) -> Vec<(u32, u64)> {
    let d = duration_ms.clamp(100, 1000) as u64;
    match color {
        crate::store::FlashColor::Black => vec![(0x000000, d)],
        crate::store::FlashColor::White => vec![(0xFFFFFF, d)],
        crate::store::FlashColor::WhiteAndBlack => vec![(0xFFFFFF, d / 2), (0x000000, d - d / 2)],
    }
}

fn resolve_reading_mode(
    series_mode: crate::store::SeriesReadingMode,
    prefs: &crate::store::Prefs,
) -> (Mode, bool) {
    match series_mode {
        crate::store::SeriesReadingMode::Default => (
            if prefs.vertical_reader {
                Mode::Vertical
            } else {
                Mode::Paged
            },
            prefs.right_to_left,
        ),
        crate::store::SeriesReadingMode::Ltr => (Mode::Paged, false),
        crate::store::SeriesReadingMode::Rtl => (Mode::Paged, true),
        crate::store::SeriesReadingMode::Vertical => (Mode::Vertical, prefs.right_to_left),
    }
}

fn vertical_column_width(vw: f32, side_padding_pct: u8) -> f32 {
    let pct = side_padding_pct.min(25) as f32 / 100.;
    (vw.min(COLUMN_MAX) * (1. - 2. * pct)).max(120.)
}

fn scaled_page_width(
    (w, h): (u32, u32),
    viewport: Size<Pixels>,
    scale: crate::store::ImageScale,
    display_scale: f32,
) -> f32 {
    match scale {
        crate::store::ImageScale::FitScreen => fit_width((w, h), viewport),
        crate::store::ImageScale::FitWidth => f32::from(viewport.width),
        crate::store::ImageScale::FitHeight => {
            w as f32 * (f32::from(viewport.height) / h.max(1) as f32)
        }
        crate::store::ImageScale::Original => (w as f32 / display_scale.max(1.)).max(1.),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum WebtoonVerdict {
    Undecided,
    Webtoon,
    NotWebtoon,
}

const WEBTOON_TALL_PAGE_RATIO: f64 = 2.5;
const WEBTOON_SAMPLE_SIZE: usize = 4;

fn extract_manga_genres(manga: &Value) -> Vec<String> {
    match &manga["genre"] {
        Value::Array(items) => items
            .iter()
            .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
            .filter(|s| !s.is_empty())
            .collect(),
        Value::String(s) => s
            .split(',')
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

fn webtoon_verdict_from_metadata(genres: &[String], source_name: &str) -> WebtoonVerdict {
    const WEBTOON_TAGS: &[&str] = &[
        "webtoon",
        "webtoons",
        "manhwa",
        "manhua",
        "longstrip",
        "vertical",
        "verticalscroll",
    ];
    const SOURCE_PARTS: &[&str] = &["webtoon", "toon", "manhwa", "manhua"];

    let tagged = genres.iter().any(|g| {
        let norm: String = g
            .chars()
            .filter(|c| c.is_ascii_alphabetic())
            .flat_map(|c| c.to_lowercase())
            .collect();
        WEBTOON_TAGS.contains(&norm.as_str())
    });
    let src_lower = source_name.to_lowercase();
    let from_source = SOURCE_PARTS.iter().any(|part| src_lower.contains(part));
    if tagged || from_source {
        WebtoonVerdict::Webtoon
    } else {
        WebtoonVerdict::Undecided
    }
}

fn webtoon_verdict_from_pages(sizes: &[(u32, u32)], chapter_page_count: usize) -> WebtoonVerdict {
    let measured: Vec<(u32, u32)> = sizes
        .iter()
        .copied()
        .filter(|&(w, h)| w > 0 && h > 0)
        .collect();
    let needed = WEBTOON_SAMPLE_SIZE.min(chapter_page_count).max(1);
    if measured.len() < needed {
        return WebtoonVerdict::Undecided;
    }
    let tall = measured
        .iter()
        .filter(|&&(w, h)| (h as f64) / (w as f64) >= WEBTOON_TALL_PAGE_RATIO)
        .count();
    if tall * 3 >= measured.len() * 2 {
        WebtoonVerdict::Webtoon
    } else {
        WebtoonVerdict::NotWebtoon
    }
}

fn reader_bg_color(bg: crate::store::ReaderBackground, theme_bg: u32, auto_bg: Option<u32>) -> u32 {
    match bg {
        crate::store::ReaderBackground::Theme => theme_bg,
        crate::store::ReaderBackground::Black => 0x000000,
        crate::store::ReaderBackground::Gray => 0x202125,
        crate::store::ReaderBackground::White => 0xFFFFFF,
        crate::store::ReaderBackground::Automatic => auto_bg.unwrap_or(theme_bg),
    }
}

fn reader_fg_color(bg: crate::store::ReaderBackground, theme_fg: u32, auto_bg: Option<u32>) -> u32 {
    match bg {
        crate::store::ReaderBackground::Theme => theme_fg,
        crate::store::ReaderBackground::White => 0x1A1B1E,
        crate::store::ReaderBackground::Black | crate::store::ReaderBackground::Gray => 0xE6E7EB,
        crate::store::ReaderBackground::Automatic => match auto_bg {
            Some(c) if images::is_light_rgb(c) => 0x1A1B1E,
            Some(_) => 0xE6E7EB,
            None => theme_fg,
        },
    }
}

/// Returns `(compact_columns, card_width_units)` for the reader settings dialog.
fn settings_dialog_layout(vw: f32, vh: f32, unit: f32) -> (usize, f32) {
    let avail_u = vw / unit.max(0.1);
    let landscape = vw > vh;
    if !landscape || avail_u < 560. {
        (1, 460.)
    } else if avail_u >= 740. {
        (3, 680.)
    } else {
        (2, 520.)
    }
}

fn format_page_position(page: usize, last_shown: usize, len: usize) -> String {
    if len == 0 {
        return String::new();
    }
    let w = len.to_string().len();
    if last_shown > page {
        format!("p.{:>w$}–{:>w$} / {len}", page + 1, last_shown + 1)
    } else {
        format!("p.{:>w$} / {len}", page + 1)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TapAction {
    Prev,
    Next,
    Menu,
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct TapRect {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    action: TapAction,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ResizeEdge {
    Move,
    N,
    S,
    W,
    E,
    NW,
    NE,
    SW,
    SE,
}

#[derive(Clone, Copy)]
enum TapDrag {
    Create {
        ax: f32,
        ay: f32,
        cx: f32,
        cy: f32,
        action: TapAction,
    },
    Adjust {
        index: usize,
        edge: ResizeEdge,
        ax: f32,
        ay: f32,
        orig: TapRect,
        moved: bool,
    },
}

struct TapEditor {
    rects: Vec<TapRect>,
    selected: Option<usize>,
    brush: TapAction,
    drag: Option<TapDrag>,
    bar_bounds: Rc<Cell<Bounds<Pixels>>>,
}

const MIN_TAP_RECT: f32 = 0.04;

const RIGHT_AND_LEFT_RECTS: &[TapRect] = &[
    TapRect {
        left: 0.0,
        top: 0.0,
        right: 0.25,
        bottom: 1.0,
        action: TapAction::Prev,
    },
    TapRect {
        left: 0.75,
        top: 0.0,
        right: 1.0,
        bottom: 1.0,
        action: TapAction::Next,
    },
];

const EDGE_RECTS: &[TapRect] = &[
    TapRect {
        left: 0.0,
        top: 0.0,
        right: 0.25,
        bottom: 1.0,
        action: TapAction::Next,
    },
    TapRect {
        left: 0.75,
        top: 0.0,
        right: 1.0,
        bottom: 1.0,
        action: TapAction::Next,
    },
    TapRect {
        left: 0.25,
        top: 0.66,
        right: 0.75,
        bottom: 1.0,
        action: TapAction::Prev,
    },
];

const L_SHAPED_RECTS: &[TapRect] = &[
    TapRect {
        left: 0.0,
        top: 0.0,
        right: 1.0,
        bottom: 0.33,
        action: TapAction::Prev,
    },
    TapRect {
        left: 0.0,
        top: 0.33,
        right: 0.25,
        bottom: 0.66,
        action: TapAction::Prev,
    },
    TapRect {
        left: 0.75,
        top: 0.33,
        right: 1.0,
        bottom: 0.66,
        action: TapAction::Next,
    },
    TapRect {
        left: 0.0,
        top: 0.66,
        right: 1.0,
        bottom: 1.0,
        action: TapAction::Next,
    },
];

const KINDLE_RECTS: &[TapRect] = &[
    TapRect {
        left: 0.0,
        top: 0.33,
        right: 0.33,
        bottom: 1.0,
        action: TapAction::Prev,
    },
    TapRect {
        left: 0.33,
        top: 0.33,
        right: 1.0,
        bottom: 1.0,
        action: TapAction::Next,
    },
];

fn default_custom_rects() -> Vec<TapRect> {
    vec![
        TapRect {
            left: 0.0,
            top: 0.0,
            right: 1. / 3.,
            bottom: 1.0,
            action: TapAction::Prev,
        },
        TapRect {
            left: 2. / 3.,
            top: 0.0,
            right: 1.0,
            bottom: 1.0,
            action: TapAction::Next,
        },
    ]
}

fn serialize_custom_tap_rects(rects: &[TapRect]) -> String {
    let mut out = String::from("r:");
    for (i, r) in rects.iter().enumerate() {
        if i > 0 {
            out.push(';');
        }
        let kind = match r.action {
            TapAction::Prev => 'p',
            TapAction::Next => 'n',
            TapAction::Menu => 'm',
        };
        let (l, r_x) = (r.left.clamp(0., 1.), r.right.clamp(0., 1.));
        let (t, b) = (r.top.clamp(0., 1.), r.bottom.clamp(0., 1.));
        out.push_str(&format!("{kind}:{l:.3},{t:.3},{r_x:.3},{b:.3}"));
    }
    out
}

fn grid_to_rects(grid: &[TapAction; 9]) -> Vec<TapRect> {
    let mut rects: Vec<TapRect> = Vec::new();
    for row in 0..3 {
        let mut col = 0;
        while col < 3 {
            let action = grid[row * 3 + col];
            if action == TapAction::Menu {
                col += 1;
                continue;
            }
            let start = col;
            while col + 1 < 3 && grid[row * 3 + col + 1] == action {
                col += 1;
            }
            let r = TapRect {
                left: start as f32 / 3.,
                top: row as f32 / 3.,
                right: (col + 1) as f32 / 3.,
                bottom: (row + 1) as f32 / 3.,
                action,
            };
            if let Some(prev) = rects.iter_mut().find(|p| {
                p.action == r.action
                    && (p.left - r.left).abs() < 1e-4
                    && (p.right - r.right).abs() < 1e-4
                    && (p.bottom - r.top).abs() < 1e-4
            }) {
                prev.bottom = r.bottom;
            } else {
                rects.push(r);
            }
            col += 1;
        }
    }
    rects
}

fn parse_custom_tap_rects(s: &str) -> Vec<TapRect> {
    if let Some(rest) = s.strip_prefix("r:") {
        if rest.is_empty() {
            return Vec::new();
        }
        let parsed: Vec<TapRect> = rest
            .split(';')
            .filter_map(|part| {
                let (kind, coords) = part.split_once(':')?;
                let action = match kind {
                    "p" => TapAction::Prev,
                    "n" => TapAction::Next,
                    "m" => TapAction::Menu,
                    _ => return None,
                };
                let mut nums = coords.split(',').filter_map(|v| {
                    v.parse::<f32>()
                        .ok()
                        .filter(|n| n.is_finite())
                        .map(|n| n.clamp(0., 1.))
                });
                let (a, b, c, d) = (nums.next()?, nums.next()?, nums.next()?, nums.next()?);
                if nums.next().is_some() {
                    return None;
                }
                let (left, right) = if a <= c { (a, c) } else { (c, a) };
                let (top, bottom) = if b <= d { (b, d) } else { (d, b) };
                (right - left >= 0.01 && bottom - top >= 0.01).then_some(TapRect {
                    left,
                    top,
                    right,
                    bottom,
                    action,
                })
            })
            .collect();
        return if parsed.is_empty() {
            default_custom_rects()
        } else {
            parsed
        };
    }
    if s.len() == 9 {
        let cells: Vec<TapAction> = s
            .chars()
            .filter_map(|c| match c {
                'p' => Some(TapAction::Prev),
                'n' => Some(TapAction::Next),
                'm' => Some(TapAction::Menu),
                _ => None,
            })
            .collect();
        if let Ok(grid) = <[TapAction; 9]>::try_from(cells) {
            return grid_to_rects(&grid);
        }
    }
    default_custom_rects()
}

fn tap_norm(pos: Point<Pixels>, bounds: Bounds<Pixels>) -> (f32, f32) {
    let w = f32::from(bounds.size.width).max(1.);
    let h = f32::from(bounds.size.height).max(1.);
    (
        (f32::from(pos.x - bounds.origin.x) / w).clamp(0., 1.),
        (f32::from(pos.y - bounds.origin.y) / h).clamp(0., 1.),
    )
}

fn hit_test_tap_rect(r: TapRect, nx: f32, ny: f32, tol_x: f32, tol_y: f32) -> Option<ResizeEdge> {
    let outer_x = tol_x * 0.6;
    let outer_y = tol_y * 0.6;
    if nx < r.left - outer_x
        || nx > r.right + outer_x
        || ny < r.top - outer_y
        || ny > r.bottom + outer_y
    {
        return None;
    }
    let in_x = tol_x.min((r.right - r.left) * 0.3);
    let in_y = tol_y.min((r.bottom - r.top) * 0.3);
    let near_w = nx <= r.left + in_x;
    let near_e = nx >= r.right - in_x;
    let near_n = ny <= r.top + in_y;
    let near_s = ny >= r.bottom - in_y;
    Some(match (near_n, near_s, near_w, near_e) {
        (true, false, true, false) => ResizeEdge::NW,
        (true, false, false, true) => ResizeEdge::NE,
        (false, true, true, false) => ResizeEdge::SW,
        (false, true, false, true) => ResizeEdge::SE,
        (true, false, _, _) => ResizeEdge::N,
        (false, true, _, _) => ResizeEdge::S,
        (_, _, true, false) => ResizeEdge::W,
        (_, _, false, true) => ResizeEdge::E,
        _ => ResizeEdge::Move,
    })
}

fn pick_tap_rect(
    rects: &[TapRect],
    selected: Option<usize>,
    nx: f32,
    ny: f32,
    tol_x: f32,
    tol_y: f32,
) -> Option<(usize, ResizeEdge)> {
    if let Some(sel) = selected
        && let Some(r) = rects.get(sel)
        && let Some(edge) = hit_test_tap_rect(*r, nx, ny, tol_x, tol_y)
    {
        return Some((sel, edge));
    }
    for i in (0..rects.len()).rev() {
        if Some(i) == selected {
            continue;
        }
        if let Some(edge) = hit_test_tap_rect(rects[i], nx, ny, tol_x, tol_y) {
            return Some((i, edge));
        }
    }
    None
}

fn apply_tap_adjust(orig: TapRect, edge: ResizeEdge, dx: f32, dy: f32) -> TapRect {
    let mut r = orig;
    if edge == ResizeEdge::Move {
        let w = (orig.right - orig.left).clamp(0., 1.);
        let h = (orig.bottom - orig.top).clamp(0., 1.);
        r.left = (orig.left + dx).clamp(0., (1. - w).max(0.));
        r.top = (orig.top + dy).clamp(0., (1. - h).max(0.));
        r.right = (r.left + w).min(1.);
        r.bottom = (r.top + h).min(1.);
        return r;
    }
    if matches!(edge, ResizeEdge::W | ResizeEdge::NW | ResizeEdge::SW) {
        r.left = (orig.left + dx).clamp(0., (orig.right - MIN_TAP_RECT).max(0.));
    }
    if matches!(edge, ResizeEdge::E | ResizeEdge::NE | ResizeEdge::SE) {
        r.right = (orig.right + dx).clamp((orig.left + MIN_TAP_RECT).min(1.), 1.);
    }
    if matches!(edge, ResizeEdge::N | ResizeEdge::NW | ResizeEdge::NE) {
        r.top = (orig.top + dy).clamp(0., (orig.bottom - MIN_TAP_RECT).max(0.));
    }
    if matches!(edge, ResizeEdge::S | ResizeEdge::SW | ResizeEdge::SE) {
        r.bottom = (orig.bottom + dy).clamp((orig.top + MIN_TAP_RECT).min(1.), 1.);
    }
    r
}

fn rect_from_drag(ax: f32, ay: f32, cx: f32, cy: f32, action: TapAction) -> Option<TapRect> {
    let (ax, cx) = (ax.clamp(0., 1.), cx.clamp(0., 1.));
    let (ay, cy) = (ay.clamp(0., 1.), cy.clamp(0., 1.));
    let (left, right) = if ax <= cx { (ax, cx) } else { (cx, ax) };
    let (top, bottom) = if ay <= cy { (ay, cy) } else { (cy, ay) };
    (right - left >= MIN_TAP_RECT && bottom - top >= MIN_TAP_RECT).then_some(TapRect {
        left,
        top,
        right,
        bottom,
        action,
    })
}

fn screen_next_action(rtl: bool) -> TapAction {
    if rtl {
        TapAction::Prev
    } else {
        TapAction::Next
    }
}

fn screen_prev_action(rtl: bool) -> TapAction {
    if rtl {
        TapAction::Next
    } else {
        TapAction::Prev
    }
}

fn is_screen_next(action: TapAction, rtl: bool) -> bool {
    match action {
        TapAction::Next => !rtl,
        TapAction::Prev => rtl,
        TapAction::Menu => false,
    }
}

fn tap_zone_rects(preset: crate::store::TapZonePreset, grid: &str) -> Vec<TapRect> {
    let fixed: &[TapRect] = match preset {
        crate::store::TapZonePreset::RightAndLeft => RIGHT_AND_LEFT_RECTS,
        crate::store::TapZonePreset::Edge => EDGE_RECTS,
        crate::store::TapZonePreset::LShaped => L_SHAPED_RECTS,
        crate::store::TapZonePreset::Kindle => KINDLE_RECTS,
        crate::store::TapZonePreset::Disabled => &[],
        crate::store::TapZonePreset::Custom => return parse_custom_tap_rects(grid),
    };
    fixed.to_vec()
}

fn tap_zone_action(preset: crate::store::TapZonePreset, grid: &str, nx: f32, ny: f32) -> TapAction {
    for r in tap_zone_rects(preset, grid).into_iter().rev() {
        if nx >= r.left && nx <= r.right && ny >= r.top && ny <= r.bottom {
            return r.action;
        }
    }
    TapAction::Menu
}

/// Mirrors the normalized tap position per `invert`, then resolves the preset's action.
fn tap_action_for(
    preset: crate::store::TapZonePreset,
    invert: crate::store::TapInvert,
    grid: &str,
    nx: f32,
    ny: f32,
) -> TapAction {
    use crate::store::TapInvert;
    let nx = if matches!(invert, TapInvert::Horizontal | TapInvert::Both) {
        1. - nx
    } else {
        nx
    };
    let ny = if matches!(invert, TapInvert::Vertical | TapInvert::Both) {
        1. - ny
    } else {
        ny
    };
    tap_zone_action(preset, grid, nx, ny)
}

/// Maps `(ScrubberPosition, Mode)` to `(vertical, on_left)`.
fn scrubber_layout(pos: crate::store::ScrubberPosition, mode: Mode) -> (bool, bool) {
    match pos {
        crate::store::ScrubberPosition::Auto => (mode == Mode::Vertical, false),
        crate::store::ScrubberPosition::Bottom => (false, false),
        crate::store::ScrubberPosition::Left => (true, true),
        crate::store::ScrubberPosition::Right => (true, false),
    }
}

/// Effective `(width, height)` footprint in logical pixels used to keep HUD overlays clear of the toolbar.
fn effective_reader_bar_size(
    bar_pos: crate::store::ReaderBarPosition,
    bar_w: Option<f32>,
    bar_h: Option<f32>,
) -> (f32, f32) {
    let vertical = matches!(
        bar_pos,
        crate::store::ReaderBarPosition::Left | crate::store::ReaderBarPosition::Right
    );
    if vertical {
        (bar_w.unwrap_or(124.), bar_h.unwrap_or(0.))
    } else {
        (bar_w.unwrap_or(0.), bar_h.unwrap_or(46.))
    }
}

/// Computes `(horiz_scrubber_bottom, vert_scrubber_side, info_left, keys_right, toast_top)` so HUD elements stay clear of the toolbar.
fn reader_bar_offsets(
    bar_pos: crate::store::ReaderBarPosition,
    scrubber_vertical: bool,
    scrubber_on_left: bool,
    bar_w: Option<f32>,
    bar_h: Option<f32>,
) -> (f32, f32, f32, f32, f32) {
    use crate::store::ReaderBarPosition;
    let (eff_w, eff_h) = effective_reader_bar_size(bar_pos, bar_w, bar_h);
    let horiz_bottom = if bar_pos == ReaderBarPosition::Bottom {
        24. + eff_h + 14.
    } else {
        24.
    };
    let side_clearance = 16. + eff_w + 12.;
    let vert_side = if scrubber_vertical
        && ((bar_pos == ReaderBarPosition::Left && scrubber_on_left)
            || (bar_pos == ReaderBarPosition::Right && !scrubber_on_left))
    {
        side_clearance
    } else {
        16.
    };
    let info_left = 10.;
    let keys_right = if bar_pos == ReaderBarPosition::Right {
        side_clearance
    } else {
        28.
    };
    let toast_top = if bar_pos == ReaderBarPosition::Top {
        24. + eff_h + 10.
    } else {
        24.
    };
    (horiz_bottom, vert_side, info_left, keys_right, toast_top)
}

/// Pixel-affecting fields of `ReaderFilter`, used to avoid reloading decoded pages when only overlay layers change.
fn pixel_filter_key(
    f: crate::store::ReaderFilter,
) -> (bool, i8, bool, u8, u8, u8, u8, crate::store::ColorBlendMode) {
    let bright = if f.custom_brightness && f.brightness > 0 {
        f.brightness
    } else {
        0
    };
    let tint_active = f.enabled && f.a > 0 && f.blend_mode != crate::store::ColorBlendMode::Default;
    let rgba = if tint_active {
        (f.r, f.g, f.b, f.a, f.blend_mode)
    } else {
        (0, 0, 0, 0, crate::store::ColorBlendMode::Default)
    };
    (
        f.inverted,
        bright,
        tint_active,
        rgba.0,
        rgba.1,
        rgba.2,
        rgba.3,
        rgba.4,
    )
}

/// Returns `(dim_rgba, tint_rgba)` as `0xRRGGBBAA` overlays for negative brightness and `Default` blend mode.
fn filter_overlay_rgba(f: crate::store::ReaderFilter) -> (Option<u32>, Option<u32>) {
    let dim = (f.custom_brightness && f.brightness < 0)
        .then(|| ((-f.brightness).min(75) as u32 * 255) / 100);
    let tint = (f.enabled && f.a > 0 && f.blend_mode == crate::store::ColorBlendMode::Default)
        .then(|| ((f.r as u32) << 24) | ((f.g as u32) << 16) | ((f.b as u32) << 8) | (f.a as u32));
    (dim, tint)
}

/// Upcoming unread chapters (chapters are newest-first, so indices `< current` going down)
/// within the next `count` unread entries that aren't already on disk.
fn ahead_chapters(
    chapters: &[Value],
    current: usize,
    count: usize,
    read_flags: &[bool],
    downloaded: &crate::downloads::Downloaded,
) -> Vec<Value> {
    (0..current)
        .rev()
        .filter(|&i| !read_flags.get(i).copied().unwrap_or(false))
        .take(count)
        .filter(|&i| !crate::downloads::has_chapter(downloaded, &chapters[i]))
        .map(|i| chapters[i].clone())
        .collect()
}
