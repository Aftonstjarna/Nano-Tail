// No terminal beside the window in Windows release builds
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod background;
mod bookmarks;
mod browse;
mod cache_db;
mod catalog;
mod challenge;
mod covers;
mod dial;
mod downloads;
mod edit_info;
mod ext_settings;
mod extensions;
mod filters;
mod fonts;
mod global;
mod history;
mod host;
mod images;
mod input;
mod instance;
mod library;
mod local;
mod logs;
mod manga;
mod menu;
mod migrate;
mod notify;
mod page_cache;
mod palette;
mod portable;
mod reader;
mod registry;
mod rich;
mod saved;
mod scrollbar;
mod segmented;
mod settings;
mod sidebar;
mod slider;
mod solver;
mod sources;
mod store;
mod sync;
mod thumbs;
mod titlebar;
mod track;
mod tracking;
mod tray;
mod update;
mod webviews;

use bookmarks::{Bookmarks, OpenBookmark};
use browse::{BackToSources, Browse, OpenManga};
use catalog::Catalog;
use gpui::{
    Animation, AnimationExt, AnyElement, App, AppContext, AsyncApp, Bounds, Context, Entity,
    FontWeight, InteractiveElement, IntoElement, ParentElement, Pixels, Render, RenderImage,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Window, WindowBounds,
    WindowOptions, div, point, prelude::FluentBuilder, px, rgb, size,
};
use history::History;
use host::{Host, HostError};
use images::ImageCache;
use library::{GoBrowse, Library, Resume};
use manga::{MangaEvent, MangaView};
use reader::{Reader, ReaderEvent};
use registry::Registry;
use serde_json::Value;
use sources::{OpenExtensions, OpenGlobalSearch, OpenSource, Sources};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use store::Store;

/// mimalloc hands freed decode buffers back to macOS. The system allocator sat on 341 MB.
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

mod theme;
pub use theme::{Theme, theme, with_alpha};
mod torrserver;
pub const APP_ID: &str = "io.github.aftonstjarna.NanoTail";

/// Base UI zoom chosen by the user. Every UI size goes through `u` using `ui_scale() * density_scale_for(density())`.
/// Reader pages use real pixels and don't zoom.
static ZOOM: AtomicU32 = AtomicU32::new(1f32.to_bits());

pub fn ui_scale() -> f32 {
    f32::from_bits(ZOOM.load(Ordering::Relaxed))
}

pub fn set_ui_scale(z: f32) {
    ZOOM.store(
        ((z * 10.).round() / 10.).clamp(0.7, 2.0).to_bits(),
        Ordering::Relaxed,
    );
}

pub fn density_scale_for(d: crate::store::Density) -> f32 {
    match d {
        crate::store::Density::Touch7 => 1.2,
        crate::store::Density::Touch | crate::store::Density::Classic => 1.0,
    }
}

pub fn zoom() -> f32 {
    ui_scale() * density_scale_for(density())
}

pub fn u(v: f32) -> gpui::Pixels {
    px(v * zoom())
}

static DENSITY: AtomicU8 = AtomicU8::new(0);

pub fn density() -> crate::store::Density {
    match DENSITY.load(Ordering::Relaxed) {
        1 => crate::store::Density::Classic,
        2 => crate::store::Density::Touch7,
        _ => crate::store::Density::Touch,
    }
}

pub fn set_density(d: crate::store::Density) {
    let raw = match d {
        crate::store::Density::Touch => 0,
        crate::store::Density::Classic => 1,
        crate::store::Density::Touch7 => 2,
    };
    DENSITY.store(raw, Ordering::Relaxed);
}

pub fn page_pad() -> f32 {
    match density() {
        crate::store::Density::Touch => 24.,
        crate::store::Density::Touch7 => 12.,
        crate::store::Density::Classic => 40.,
    }
}
pub fn panel_pad() -> f32 {
    match density() {
        crate::store::Density::Touch7 => 16.,
        crate::store::Density::Touch | crate::store::Density::Classic => 24.,
    }
}
pub fn library_gap() -> f32 {
    match density() {
        crate::store::Density::Touch => 12.,
        crate::store::Density::Touch7 => 10.,
        crate::store::Density::Classic => 20.,
    }
}
pub fn catalog_gap() -> f32 {
    match density() {
        crate::store::Density::Touch => 12.,
        crate::store::Density::Touch7 => 10.,
        crate::store::Density::Classic => 16.,
    }
}
pub fn grid_gap() -> f32 {
    match density() {
        crate::store::Density::Touch => 16.,
        crate::store::Density::Touch7 => 10.,
        crate::store::Density::Classic => 24.,
    }
}
pub fn dial_pad() -> f32 {
    match density() {
        crate::store::Density::Touch => 10.,
        crate::store::Density::Touch7 => 8.,
        crate::store::Density::Classic => 6.,
    }
}
pub fn sidebar_wide() -> f32 {
    match density() {
        crate::store::Density::Touch7 => 204.,
        crate::store::Density::Touch | crate::store::Density::Classic => 232.,
    }
}
pub fn sidebar_narrow() -> f32 {
    match density() {
        crate::store::Density::Touch => 96.,
        crate::store::Density::Touch7 => 76.,
        crate::store::Density::Classic => 64.,
    }
}
pub fn series_panel_width() -> f32 {
    match density() {
        crate::store::Density::Touch => 450.,
        crate::store::Density::Touch7 => 360.,
        crate::store::Density::Classic => 440.,
    }
}
pub fn chip_height_for(d: crate::store::Density) -> f32 {
    match d {
        crate::store::Density::Touch => 40.,
        crate::store::Density::Touch7 => 38.,
        crate::store::Density::Classic => 32.,
    }
}
pub fn chip_height() -> f32 {
    chip_height_for(density())
}
pub fn touch_target() -> f32 {
    match density() {
        crate::store::Density::Touch => 48.,
        crate::store::Density::Touch7 => 44.,
        crate::store::Density::Classic => 32.,
    }
}

static SIDEBAR: AtomicU32 = AtomicU32::new(232f32.to_bits());

pub(crate) fn set_sidebar_width(w: f32) {
    SIDEBAR.store(w.to_bits(), Ordering::Relaxed);
}

/// The series panel's width right now, which changes while it slides.
static PANEL: AtomicU32 = AtomicU32::new(0);

static EXT_BANNER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn ext_banner_visible() -> bool {
    EXT_BANNER.load(Ordering::Relaxed)
}

/// The window's width minus the sidebar and the series panel, as they are this frame, for sizing grids.
pub fn content_width(window: &Window) -> f32 {
    let taken = f32::from_bits(SIDEBAR.load(Ordering::Relaxed))
        + f32::from_bits(PANEL.load(Ordering::Relaxed));
    f32::from(titlebar::viewport(window).width) - taken * zoom()
}

/// How long the sidebar and series panel take to slide.
pub const SLIDE: std::time::Duration = std::time::Duration::from_millis(240);

struct Assets;

const ICONS: [(&str, &[u8]); 51] = [
    (
        "icons/arrow-down.svg",
        include_bytes!("../assets/icons/arrow-down.svg"),
    ),
    ("icons/grid.svg", include_bytes!("../assets/icons/grid.svg")),
    ("icons/rows.svg", include_bytes!("../assets/icons/rows.svg")),
    (
        "icons/archive.svg",
        include_bytes!("../assets/icons/archive.svg"),
    ),
    (
        "icons/minus.svg",
        include_bytes!("../assets/icons/minus.svg"),
    ),
    (
        "icons/pause.svg",
        include_bytes!("../assets/icons/pause.svg"),
    ),
    ("icons/plus.svg", include_bytes!("../assets/icons/plus.svg")),
    (
        "icons/upload.svg",
        include_bytes!("../assets/icons/upload.svg"),
    ),
    ("icons/eye.svg", include_bytes!("../assets/icons/eye.svg")),
    (
        "icons/eye-off.svg",
        include_bytes!("../assets/icons/eye-off.svg"),
    ),
    ("icons/logo.png", include_bytes!("../assets/icons/logo.png")),
    (
        "icons/nav-library.svg",
        include_bytes!("../assets/icons/nav-library.svg"),
    ),
    (
        "icons/nav-updates.svg",
        include_bytes!("../assets/icons/nav-updates.svg"),
    ),
    (
        "icons/nav-history.svg",
        include_bytes!("../assets/icons/nav-history.svg"),
    ),
    (
        "icons/nav-downloaded.svg",
        include_bytes!("../assets/icons/nav-downloaded.svg"),
    ),
    (
        "icons/nav-sources.svg",
        include_bytes!("../assets/icons/nav-sources.svg"),
    ),
    (
        "icons/nav-downloads.svg",
        include_bytes!("../assets/icons/nav-downloads.svg"),
    ),
    (
        "icons/nav-extensions.svg",
        include_bytes!("../assets/icons/nav-extensions.svg"),
    ),
    (
        "icons/nav-settings.svg",
        include_bytes!("../assets/icons/nav-settings.svg"),
    ),
    (
        "icons/spy-hat.svg",
        include_bytes!("../assets/icons/spy-hat.svg"),
    ),
    (
        "icons/spy-glasses.svg",
        include_bytes!("../assets/icons/spy-glasses.svg"),
    ),
    (
        "icons/spy-lenses.svg",
        include_bytes!("../assets/icons/spy-lenses.svg"),
    ),
    ("icons/sync.svg", include_bytes!("../assets/icons/sync.svg")),
    (
        "icons/sync-done.svg",
        include_bytes!("../assets/icons/sync-done.svg"),
    ),
    (
        "icons/sync-error.svg",
        include_bytes!("../assets/icons/sync-error.svg"),
    ),
    (
        "icons/tracker-anilist-color.svg",
        include_bytes!("../assets/icons/tracker-anilist-color.svg"),
    ),
    (
        "icons/tracker-kitsu-color.svg",
        include_bytes!("../assets/icons/tracker-kitsu-color.svg"),
    ),
    (
        "icons/tracker-mangabaka-color.png",
        include_bytes!("../assets/icons/tracker-mangabaka-color.png"),
    ),
    (
        "icons/tracker-mangaupdates-color.svg",
        include_bytes!("../assets/icons/tracker-mangaupdates-color.svg"),
    ),
    (
        "icons/tracker-myanimelist-color.svg",
        include_bytes!("../assets/icons/tracker-myanimelist-color.svg"),
    ),
    (
        "icons/tracker-anilist.svg",
        include_bytes!("../assets/icons/tracker-anilist.svg"),
    ),
    (
        "icons/tracker-kitsu.svg",
        include_bytes!("../assets/icons/tracker-kitsu.svg"),
    ),
    (
        "icons/tracker-mangabaka.png",
        include_bytes!("../assets/icons/tracker-mangabaka.png"),
    ),
    (
        "icons/tracker-mangaupdates.svg",
        include_bytes!("../assets/icons/tracker-mangaupdates.svg"),
    ),
    (
        "icons/tracker-myanimelist.svg",
        include_bytes!("../assets/icons/tracker-myanimelist.svg"),
    ),
    ("icons/pin.svg", include_bytes!("../assets/icons/pin.svg")),
    ("icons/edit.svg", include_bytes!("../assets/icons/edit.svg")),
    (
        "icons/refresh.svg",
        include_bytes!("../assets/icons/refresh.svg"),
    ),
    (
        "icons/search.svg",
        include_bytes!("../assets/icons/search.svg"),
    ),
    (
        "icons/chevron.svg",
        include_bytes!("../assets/icons/chevron.svg"),
    ),
    (
        "icons/arrow-up.svg",
        include_bytes!("../assets/icons/arrow-up.svg"),
    ),
    (
        "icons/bookmark.svg",
        include_bytes!("../assets/icons/bookmark.svg"),
    ),
    (
        "icons/downloaded.svg",
        include_bytes!("../assets/icons/downloaded.svg"),
    ),
    (
        "icons/check.svg",
        include_bytes!("../assets/icons/check.svg"),
    ),
    (
        "icons/sidebar.svg",
        include_bytes!("../assets/icons/sidebar.svg"),
    ),
    (
        "icons/download.svg",
        include_bytes!("../assets/icons/download.svg"),
    ),
    (
        "icons/warning.svg",
        include_bytes!("../assets/icons/warning.svg"),
    ),
    (
        "icons/win-min.svg",
        include_bytes!("../assets/icons/win-min.svg"),
    ),
    (
        "icons/win-max.svg",
        include_bytes!("../assets/icons/win-max.svg"),
    ),
    (
        "icons/win-restore.svg",
        include_bytes!("../assets/icons/win-restore.svg"),
    ),
    (
        "icons/win-close.svg",
        include_bytes!("../assets/icons/win-close.svg"),
    ),
];

impl gpui::AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        Ok(ICONS
            .iter()
            .find(|(p, _)| *p == path)
            .map(|(_, b)| (*b).into()))
    }
    fn list(&self, _: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(vec![])
    }
}

pub fn search_icon() -> impl IntoElement {
    gpui::svg()
        .path("icons/search.svg")
        .flex_none()
        .size(u(16.))
        .text_color(rgb(crate::theme().on_surface_faint))
}

/// The ✓ glyph falls back to a font where it looks like √, so draw it.
pub fn check(size: f32, color: u32) -> impl IntoElement {
    gpui::svg()
        .path("icons/check.svg")
        .flex_none()
        .size(u(size))
        .text_color(rgb(color))
}

/// System font for the few Japanese labels, so no CJK font is bundled.
pub const CJK: &str = "Hiragino Sans";

fn load_fonts(cx: &App) {
    let fonts = [
        &include_bytes!("../fonts/BigShouldersDisplay-ExtraBold.ttf")[..],
        include_bytes!("../fonts/BigShouldersDisplay-Black.ttf"),
        include_bytes!("../fonts/IBMPlexSans-Regular.ttf"),
        include_bytes!("../fonts/IBMPlexSans-Medium.ttf"),
        include_bytes!("../fonts/IBMPlexSans-SemiBold.ttf"),
        include_bytes!("../fonts/IBMPlexMono-Regular.ttf"),
        include_bytes!("../fonts/IBMPlexMono-Medium.ttf"),
    ];
    if let Err(e) = cx
        .text_system()
        .add_fonts(fonts.into_iter().map(std::borrow::Cow::Borrowed).collect())
    {
        eprintln!("fonts: {e}");
    }
}

pub fn heading(title: &str, note: impl Into<SharedString>) -> impl IntoElement {
    div()
        .flex()
        .items_end()
        .gap_4()
        .min_w_0()
        .child(
            div()
                .flex_none()
                .font_family(crate::fonts::display())
                .font_weight(FontWeight::EXTRA_BOLD)
                .text_size(u(28.))
                .child(title.to_uppercase()),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .pb(u(5.))
                .font_family(crate::fonts::mono())
                .text_size(u(13.))
                .text_color(rgb(crate::theme().on_surface_faint))
                .child(note.into()),
        )
}

pub fn pill(
    id: &'static str,
    label: impl Into<SharedString>,
    primary: bool,
) -> gpui::Stateful<gpui::Div> {
    let d = div()
        .id(id)
        .min_w_0()
        .max_w_full()
        .overflow_hidden()
        .h(u(44.))
        .px(u(20.))
        .rounded(u(22.))
        .flex()
        .items_center()
        .gap_3()
        .cursor_pointer()
        .child(div().min_w_0().truncate().child(label.into()));
    if primary {
        d.bg(rgb(crate::theme().primary))
            .text_color(rgb(crate::theme().background))
            .font_weight(FontWeight::SEMIBOLD)
            .hover(|s| s.bg(rgb(crate::theme().primary_text)))
    } else {
        d.border_1()
            .border_color(rgb(crate::theme().outline))
            .hover(|s| s.bg(rgb(crate::theme().surface_container_highest)))
    }
}

pub(crate) struct Tip(pub SharedString);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(u(8.))
            .py(u(4.))
            .rounded(u(6.))
            .bg(rgb(crate::theme().surface_container_high))
            .border_1()
            .border_color(rgb(crate::theme().outline))
            .text_size(u(12.))
            .text_color(rgb(crate::theme().on_surface))
            .child(self.0.clone())
    }
}

/// Hover-revealed button that clears a series' reading progress from History and Continue reading.
pub(crate) fn remove_history_button(
    id: impl Into<gpui::ElementId>,
    group: &'static str,
    overlay: bool,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .group("rm-btn")
        .flex_none()
        .size(u(24.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        // Over a cover it needs its own backing to show on bright art
        .when(overlay, |d| {
            d.absolute()
                .top(u(6.))
                .right(u(6.))
                .size(u(26.))
                .rounded(u(13.))
                .bg(gpui::rgba((crate::theme().background << 8) | 0xC8))
                .hover(|s| s.bg(rgb(crate::theme().background)))
        })
        .invisible()
        .group_hover(group, |s| s.visible())
        .tooltip(|_, cx| cx.new(|_| Tip("Remove from history".into())).into())
        .child(
            gpui::svg()
                .path("icons/win-close.svg")
                .flex_none()
                .size(u(12.))
                .text_color(rgb(if overlay {
                    crate::theme().on_surface
                } else {
                    crate::theme().on_surface_variant
                }))
                .group_hover("rm-btn", |s| {
                    s.size(u(15.)).text_color(rgb(crate::theme().on_surface))
                }),
        )
}

/// Listens for a touch long-press starting over the parent element's bounds.
/// Requires `.relative()` on the parent element; claiming via `prevent_default()` suppresses tap fallback and tooltips.
pub(crate) fn long_press_target(
    on_press: impl Fn(&gpui::LongPressEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let on_press = std::rc::Rc::new(on_press);
    gpui::canvas(
        |bounds, window, _| window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal),
        move |_, hitbox, window, _| {
            let on_press = on_press.clone();
            window.on_mouse_event(move |ev: &gpui::LongPressEvent, phase, window, cx| {
                if phase == gpui::DispatchPhase::Bubble
                    && !window.default_prevented()
                    && ev.phase == gpui::TouchPhase::Started
                    && hitbox.is_hovered(window)
                {
                    on_press(ev, window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }
            });
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// Shared banner offering Undo after removing items from History or Continue reading.
pub(crate) fn history_undo_banner(
    id_prefix: &'static str,
    store: Entity<Store>,
    count: usize,
) -> gpui::AnyElement {
    let message = if count == 1 {
        "Removed 1 series from history.".into()
    } else {
        format!("Cleared {count} series from history.")
    };
    let undo_store = store.clone();
    div()
        .px(u(14.))
        .py(u(10.))
        .rounded(u(10.))
        .border_1()
        .border_color(rgb(crate::theme().outline))
        .bg(rgb(crate::theme().surface_container_high))
        .flex()
        .items_center()
        .gap(u(12.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(u(13.))
                .text_color(rgb(crate::theme().body))
                .child(message),
        )
        .child(
            catalog::small_button(format!("{id_prefix}-undo"), "Undo", true).on_click(
                move |_, _, cx| {
                    undo_store.update(cx, |s, cx| s.undo_history(cx));
                },
            ),
        )
        .child(
            div()
                .id(format!("{id_prefix}-dismiss"))
                .flex_none()
                .size(u(24.))
                .rounded(u(12.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_color(rgb(crate::theme().on_surface_variant))
                .hover(|s| {
                    s.bg(rgb(crate::theme().surface_container_highest))
                        .text_color(rgb(crate::theme().on_surface))
                })
                .child(
                    gpui::svg()
                        .path("icons/win-close.svg")
                        .size(u(12.))
                        .text_color(rgb(crate::theme().on_surface_variant)),
                )
                .on_click(move |_, _, cx| {
                    store.update(cx, |s, cx| s.dismiss_history_undo(cx));
                }),
        )
        .into_any_element()
}

#[derive(Clone)]
pub struct Source {
    pub host: Arc<Host>,
    pub id: String,
    pub name: String,
    /// Empty when the extension was removed.
    pub lang: String,
    pub base_url: String,
    /// Extension package name, empty for saved-only stand-ins.
    pub pkg: String,
    /// False for a saved series whose extension was removed.
    pub installed: bool,
}

impl Source {
    pub async fn call(
        &self,
        cx: &mut AsyncApp,
        op: &str,
        mut params: Value,
    ) -> Result<Value, String> {
        if self.id == crate::local::ID {
            return crate::local::handle(op, params);
        }
        params["source"] = self.id.clone().into();
        call(&self.host, cx, op, params).await
    }

    pub async fn call_no_challenge(
        &self,
        cx: &mut AsyncApp,
        op: &str,
        mut params: Value,
    ) -> Result<Value, String> {
        if self.id == crate::local::ID {
            return crate::local::handle(op, params);
        }
        params["source"] = self.id.clone().into();
        call_no_challenge(&self.host, cx, op, params).await
    }
}

/// One Cloudflare solve at a time. Requests that hit the same check wait and reuse its cookie.
// One lock for all sites. Per-host locks if two sites often challenge at once.
static SOLVING: async_lock::Mutex<()> = async_lock::Mutex::new(());

/// Calls the host, and on a Cloudflare check solves it (with the user's solver if one is set) and retries once.
pub async fn call(
    host: &Arc<Host>,
    cx: &mut AsyncApp,
    op: &str,
    params: Value,
) -> Result<Value, String> {
    call_raw(host, cx, op, params)
        .await
        .map_err(|e| readable(&e))
}

/// Calls the host without invoking FlareSolverr or opening an interactive challenge window.
pub async fn call_no_challenge(
    host: &Arc<Host>,
    cx: &mut AsyncApp,
    op: &str,
    params: Value,
) -> Result<Value, String> {
    call_host_with_retry(host, cx, op, &params)
        .await
        .map_err(|e| readable(&e.to_string()))
}

/// Shown when a site wants a sign-in or its own check. Browse offers to open the site on this text.
pub const NEEDS_SITE: &str =
    "The site wants you signed in or checked first. Open it, finish there, then try again.";

/// Shown when the site check was closed before it passed.
pub const CHECK_CLOSED: &str = "Verification was cancelled";

/// Host errors arrive as Java exceptions with a stack trace. Keep the message.
fn readable(e: &str) -> String {
    let line = e.lines().next().unwrap_or("").trim();
    if line.contains("HTTP error 401") || line.contains("Open in WebView") {
        return NEEDS_SITE.into();
    }
    if line.contains("HTTP error 429") {
        return "The site is limiting requests right now. Wait a minute, then try again.".into();
    }
    match line.split_once(": ") {
        Some((class, msg)) if class.ends_with("Exception") && !class.contains(' ') => msg.into(),
        _ => line.into(),
    }
}

#[derive(Hash, PartialEq, Eq, Clone, Debug)]
struct UpdateKey {
    source: String,
    url: String,
    needs_details: bool,
    needs_chapters: bool,
    has_chapters: bool,
}

fn update_key(op: &str, params: &Value) -> Option<UpdateKey> {
    if op != "update" {
        return None;
    }
    Some(UpdateKey {
        source: params["source"].as_str()?.to_string(),
        url: params["manga"]["url"].as_str()?.to_string(),
        needs_details: params["needsDetails"].as_bool().unwrap_or(true),
        needs_chapters: params["needsChapters"].as_bool().unwrap_or(true),
        has_chapters: params["chapters"].as_array().is_some_and(|a| !a.is_empty()),
    })
}

type UpdateWaiters =
    HashMap<UpdateKey, Vec<futures::channel::oneshot::Sender<Result<Value, String>>>>;

static INFLIGHT_UPDATES: LazyLock<Mutex<UpdateWaiters>> = LazyLock::new(Mutex::default);

struct UpdateGuard(Option<UpdateKey>);

impl Drop for UpdateGuard {
    fn drop(&mut self) {
        if let Some(key) = self.0.take() {
            INFLIGHT_UPDATES.lock().unwrap().remove(&key);
        }
    }
}

async fn call_raw(
    host: &Arc<Host>,
    cx: &mut AsyncApp,
    op: &str,
    params: Value,
) -> Result<Value, String> {
    let Some(key) = update_key(op, &params) else {
        return call_raw_inner(host, cx, op, params).await;
    };
    loop {
        let rx = {
            let mut map = INFLIGHT_UPDATES.lock().unwrap();
            if let Some(waiters) = map.get_mut(&key) {
                let (tx, rx) = futures::channel::oneshot::channel();
                waiters.push(tx);
                Some(rx)
            } else {
                map.insert(key.clone(), Vec::new());
                None
            }
        };
        if let Some(rx) = rx {
            if let Ok(res) = rx.await {
                return res;
            }
            continue;
        }
        let mut guard = UpdateGuard(Some(key.clone()));
        let res = call_raw_inner(host, cx, op, params).await;
        guard.0 = None;
        if let Some(waiters) = INFLIGHT_UPDATES.lock().unwrap().remove(&key) {
            for tx in waiters {
                let _ = tx.send(res.clone());
            }
        }
        return res;
    }
}

async fn call_host_with_retry(
    host: &Arc<Host>,
    cx: &mut AsyncApp,
    op: &str,
    params: &Value,
) -> Result<Value, HostError> {
    let mut first = host.call(op, params.clone()).await;
    // Opening a series while the Library checks it would ask twice at once, which extensions refuse. Wait instead.
    for _ in 0..60 {
        match &first {
            Err(e) if e.to_string().contains("must not be called concurrently") => {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(500))
                    .await;
                first = host.call(op, params.clone()).await;
            }
            _ => break,
        }
    }
    first
}

async fn call_raw_inner(
    host: &Arc<Host>,
    cx: &mut AsyncApp,
    op: &str,
    params: Value,
) -> Result<Value, String> {
    let first = call_host_with_retry(host, cx, op, &params).await;
    match first {
        Err(HostError::Challenge { .. }) => {
            let _solving = SOLVING.lock().await;
            // Another request may have solved it while we waited.
            let (url, user_agent) = match host.call(op, params.clone()).await {
                Err(HostError::Challenge { url, user_agent }) => (url, user_agent),
                other => return other.map_err(|e| e.to_string()),
            };
            let attempt = match solver::url() {
                Some(base) => {
                    let url = url.clone();
                    cx.background_executor().spawn(async move { solver::running(&base).then(|| solver::solve(&base, &url)) }).await
                }
                None => None,
            };
            match attempt {
                Some(Ok(solved)) => {
                    let _ = host.set_cookies(&url, solved.cookies).await;
                    let _ = host
                        .call(
                            "setUserAgent",
                            serde_json::json!({ "url": url, "userAgent": solved.user_agent }),
                        )
                        .await;
                    match host.call(op, params.clone()).await {
                        Err(HostError::Challenge { .. }) => {
                            eprintln!("The solver's cookies didn't pass {url}, trying the webview");
                            logs::push(
                                logs::LogLevel::Warn,
                                "solver",
                                format!("Solver cookies did not pass {url}; trying webview"),
                            );
                        }
                        other => return other.map_err(|e| e.to_string()),
                    }
                }
                Some(Err(e)) => {
                    eprintln!("{e}, trying the webview");
                    logs::push(
                        logs::LogLevel::Warn,
                        "solver",
                        format!("{e}; trying webview"),
                    );
                }
                None => {}
            }
            let solved = cx.update(|cx| {
                challenge::solve(
                    cx,
                    host.clone(),
                    url.clone(),
                    challenge::browser_user_agent(user_agent),
                )
            });
            if solved.await.unwrap_or(false) {
                match host.call(op, params.clone()).await {
                    Err(HostError::Challenge { .. }) => {
                        let _ = host
                            .call("browserOnly", serde_json::json!({ "url": url }))
                            .await;
                        host.call(op, params).await.map_err(|e| e.to_string())
                    }
                    other => other.map_err(|e| e.to_string()),
                }
            } else {
                Err(CHECK_CLOSED.into())
            }
        }
        other => other.map_err(|e| e.to_string()),
    }
}

/// NANO_DEMO=<n> opens the nth popular series and pages through it (memory check).
#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn game_mode_is_known_by_what_gamescope_sets() {
        let with = |set: &'static [(&str, &str)]| {
            super::in_game_mode(|key| {
                set.iter()
                    .find(|(k, _)| *k == key)
                    .map(|(_, v)| v.to_string())
            })
        };
        assert!(with(&[("XDG_CURRENT_DESKTOP", "gamescope")]));
        assert!(with(&[("GAMESCOPE_WAYLAND_DISPLAY", "gamescope-0")]));
        assert!(!with(&[("XDG_CURRENT_DESKTOP", "KDE")]));
        assert!(!with(&[]));
    }

    #[test]
    fn errors_read_like_sentences() {
        assert_eq!(
            super::readable("eu.kanade.tachiyomi.network.HttpException: HTTP error 503\n\tat x"),
            "HTTP error 503"
        );
        assert!(
            super::readable("eu.kanade.tachiyomi.network.HttpException: HTTP error 429")
                .starts_with("The site is limiting")
        );
        assert_eq!(
            super::readable("Verification was cancelled"),
            "Verification was cancelled"
        );
    }

    #[test]
    fn update_key_matches_equivalent_requests_only() {
        let req = |details: Option<bool>, chs: Vec<&str>| {
            let mut v = json!({
                "source": "7537715367149829912",
                "manga": { "url": "/m/1" },
                "chapters": chs.into_iter().map(|u| json!({ "url": u })).collect::<Vec<_>>(),
            });
            if let Some(d) = details {
                v["needsDetails"] = json!(d);
            }
            v
        };
        assert!(super::update_key("pages", &req(None, vec![])).is_none());
        let a = super::update_key("update", &req(None, vec!["/c1"])).unwrap();
        let b = super::update_key("update", &req(Some(true), vec!["/c1", "/c2"])).unwrap();
        let c = super::update_key("update", &req(Some(false), vec!["/c1"])).unwrap();
        let d = super::update_key("update", &req(Some(true), vec![])).unwrap();
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_ne!(a, d);
    }

    #[test]
    fn should_sync_on_focus_respects_flags_checks_and_cooldown() {
        use super::{FOCUS_SYNC_COOLDOWN_MS, should_sync_on_focus};
        use crate::store::SyncStatus;

        let launched = 10_000;
        let ready = launched + FOCUS_SYNC_COOLDOWN_MS;
        let idle = SyncStatus::Idle;
        let failed = SyncStatus::Failed("timeout".into());
        let syncing = SyncStatus::Syncing("Syncing…");
        let recent_done = SyncStatus::Done(ready - 1_000);
        let old_done = SyncStatus::Done(ready - FOCUS_SYNC_COOLDOWN_MS);

        assert!(!should_sync_on_focus(
            false, false, true, false, &idle, launched, ready
        ));
        assert!(!should_sync_on_focus(
            true, true, true, false, &idle, launched, ready
        ));
        assert!(!should_sync_on_focus(
            true, true, false, false, &idle, launched, ready
        ));
        assert!(!should_sync_on_focus(
            true, false, true, true, &idle, launched, ready
        ));
        assert!(!should_sync_on_focus(
            true, false, true, false, &syncing, launched, ready
        ));
        assert!(!should_sync_on_focus(
            true,
            false,
            true,
            false,
            &idle,
            launched,
            ready - 1
        ));
        assert!(!should_sync_on_focus(
            true,
            false,
            true,
            false,
            &recent_done,
            launched,
            ready
        ));

        assert!(should_sync_on_focus(
            true, false, true, false, &idle, launched, ready
        ));
        assert!(should_sync_on_focus(
            true, false, true, false, &failed, launched, ready
        ));
        assert!(should_sync_on_focus(
            true, false, true, false, &old_done, launched, ready
        ));
    }

    #[test]
    fn should_keep_running_in_tray_requires_tray_pref_and_not_quitting() {
        use super::should_keep_running_in_tray;
        assert!(should_keep_running_in_tray(true, true, false));
        assert!(!should_keep_running_in_tray(false, true, false));
        assert!(!should_keep_running_in_tray(true, false, false));
        assert!(!should_keep_running_in_tray(true, true, true));
    }

    #[test]
    fn density_spacing_values() {
        use super::*;
        use crate::store::Density;

        set_density(Density::Classic);
        assert_eq!(page_pad(), 40.);
        assert_eq!(panel_pad(), 24.);
        assert_eq!(library_gap(), 20.);
        assert_eq!(catalog_gap(), 16.);
        assert_eq!(grid_gap(), 24.);
        assert_eq!(dial_pad(), 6.);
        assert_eq!(sidebar_wide(), 232.);
        assert_eq!(sidebar_narrow(), 64.);
        assert_eq!(series_panel_width(), 440.);
        assert_eq!(chip_height(), 32.);
        assert_eq!(touch_target(), 32.);

        set_density(Density::Touch);
        assert_eq!(page_pad(), 24.);
        assert_eq!(panel_pad(), 24.);
        assert_eq!(library_gap(), 12.);
        assert_eq!(catalog_gap(), 12.);
        assert_eq!(grid_gap(), 16.);
        assert_eq!(dial_pad(), 10.);
        assert_eq!(sidebar_wide(), 232.);
        assert_eq!(sidebar_narrow(), 96.);
        assert_eq!(series_panel_width(), 450.);
        assert_eq!(chip_height(), 40.);
        assert_eq!(touch_target(), 48.);
        assert_eq!(density_scale_for(Density::Touch), 1.0);

        set_density(Density::Touch7);
        assert_eq!(page_pad(), 12.);
        assert_eq!(panel_pad(), 16.);
        assert_eq!(library_gap(), 10.);
        assert_eq!(catalog_gap(), 10.);
        assert_eq!(grid_gap(), 10.);
        assert_eq!(dial_pad(), 8.);
        assert_eq!(sidebar_wide(), 204.);
        assert_eq!(sidebar_narrow(), 76.);
        assert_eq!(series_panel_width(), 360.);
        assert_eq!(chip_height(), 38.);
        assert_eq!(touch_target(), 44.);
        assert_eq!(density_scale_for(Density::Touch7), 1.2);
        set_ui_scale(1.0);
        assert!((zoom() - 1.2).abs() < 1e-6);
        set_ui_scale(1.1);
        assert!((zoom() - 1.32).abs() < 1e-5);

        set_density(Density::Touch);
        set_ui_scale(1.0);
    }
}

/// FNV-1a, for file names that must stay the same across Rust versions (DefaultHasher can change).
pub fn fnv(s: &str) -> u64 {
    s.bytes().fold(0xcbf29ce484222325u64, |h, b| {
        (h ^ b as u64).wrapping_mul(0x100000001b3)
    })
}

pub fn demo() -> Option<usize> {
    std::env::var("NANO_DEMO")
        .ok()
        .map(|v| v.parse().unwrap_or(0))
}

/// NANO_DEMO_MODE picks a screen state for testing, empty when unset.
pub fn demo_mode() -> String {
    std::env::var("NANO_DEMO_MODE").unwrap_or_default()
}

/// Frees the GPU copies. Pass the window if you're inside one, since GPUI can't reach it while it's borrowed.
pub fn drop_images(cx: &mut App, mut window: Option<&mut Window>, images: Vec<Arc<RenderImage>>) {
    for image in images {
        cx.drop_image(image, window.as_deref_mut());
    }
}

pub(crate) fn apply_host_network_config(host: Arc<Host>, prefs: crate::store::Prefs, cx: &mut App) {
    let ua = prefs.custom_user_agent.trim().to_string();
    let (doh_url, doh_bootstrap) = prefs
        .doh_provider
        .preset_config(&prefs.doh_custom_url, &prefs.doh_bootstrap);
    let verbose = prefs.verbose_logging;
    cx.spawn(async move |_| {
        let _ = host
            .set_network_config(&ua, &doh_url, &doh_bootstrap, verbose)
            .await;
    })
    .detach();
}

gpui::actions!(
    yomi,
    [
        Quit,
        ShowLibrary,
        ShowBrowse,
        ShowExtensions,
        ShowHistory,
        ShowBookmarks,
        ShowSettings,
        Search,
        ToggleSidebar,
        ToggleFullscreen,
        ZoomIn,
        ZoomOut,
        ZoomReset
    ]
);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tab {
    Library,
    Updates,
    Search,
    Downloads,
    Saved,
    Sources,
    Browse,
    Extensions,
    History,
    Bookmarks,
    Settings,
}

const FOCUS_SYNC_COOLDOWN_MS: i64 = 5_000;

fn should_sync_on_focus(
    enabled: bool,
    was_active: bool,
    now_active: bool,
    check_open: bool,
    status: &store::SyncStatus,
    launched_at: i64,
    now_ms: i64,
) -> bool {
    if !enabled || was_active || !now_active || check_open {
        return false;
    }
    if now_ms.saturating_sub(launched_at) < FOCUS_SYNC_COOLDOWN_MS {
        return false;
    }
    match status {
        store::SyncStatus::Syncing(_) => false,
        store::SyncStatus::Done(at) => now_ms.saturating_sub(*at) >= FOCUS_SYNC_COOLDOWN_MS,
        store::SyncStatus::Idle | store::SyncStatus::Failed(_) => true,
    }
}

fn should_keep_running_in_tray(tray_active: bool, close_to_tray: bool, quitting: bool) -> bool {
    tray_active && close_to_tray && !quitting
}

struct AppState {
    host: Arc<Host>,
    store: Entity<Store>,
    cache: Entity<ImageCache>,
    registry: Entity<Registry>,
    menu: Entity<menu::SeriesMenu>,
    banner: Entity<update::Banner>,
    last_tab: Tab,
    quitting: bool,
    tray_active: bool,
    _tray: Option<tray::TrayHandle>,
    _subs: Vec<Subscription>,
}

impl gpui::Global for AppState {}

fn startup_tab(prefs: &store::Prefs) -> Tab {
    let tab = match prefs.start_on.as_str() {
        _ if demo().is_some() => Tab::Browse,
        "updates" => Tab::Updates,
        "history" => Tab::History,
        "sources" => Tab::Sources,
        "bookmarks" => Tab::Bookmarks,
        _ => Tab::Library,
    };
    // NANO_TAB=library|sources|browse|extensions|history|bookmarks|settings|search starts on that tab (for testing).
    match std::env::var("NANO_TAB").as_deref() {
        Ok("library") => Tab::Library,
        Ok("sources") => Tab::Sources,
        Ok("browse") => Tab::Browse,
        Ok("extensions") => Tab::Extensions,
        Ok("history") => Tab::History,
        Ok("bookmarks") => Tab::Bookmarks,
        Ok("settings") => Tab::Settings,
        Ok("search") => Tab::Search,
        _ => tab,
    }
}

fn init_app_state(host: Arc<Host>, data_dir: PathBuf, first: Store, cx: &mut App) {
    let cache = cx.new(|_| ImageCache::new(images::BUDGET_BYTES));
    let store = cx.new(|_| first);
    set_ui_scale(store.read(cx).zoom());
    set_density(store.read(cx).prefs().density);
    downloads::apply(
        &store.read(cx).prefs().download_dir,
        store.read(cx).prefs().download_format,
    );
    let (
        speed,
        slots,
        hash,
        dl_sources,
        dl_pages,
        solver_enabled,
        solver_timeout,
        verbose_logging,
        untrusted_list,
    ) = {
        let p = store.read(cx).prefs();
        (
            p.download_speed_limit,
            p.download_slots,
            p.download_filename_hash,
            p.download_sources,
            p.download_pages,
            p.solver_enabled,
            p.solver_timeout_secs,
            p.verbose_logging,
            p.untrusted_extensions.clone(),
        )
    };
    downloads::set_speed(speed);
    downloads::set_hash(hash);
    if dl_sources.is_some() || dl_pages.is_some() {
        downloads::set_limits(dl_sources, dl_pages);
        downloads::get(cx).update(cx, |d, _| d.load_saved());
    } else {
        downloads::get(cx).update(cx, |d, cx| {
            d.load_saved();
            d.set_slots(slots, cx);
        });
    }
    page_cache::set_cap_mb(store.read(cx).page_cache_mb());
    solver::set_url(store.read(cx).solver_url());
    solver::set_enabled(solver_enabled);
    solver::set_timeout_secs(solver_timeout);
    logs::set_verbose(verbose_logging);
    let net_prefs = store.read(cx).prefs().clone();
    apply_host_network_config(host.clone(), net_prefs, cx);
    set_sidebar_width(if store.read(cx).prefs().sidebar_collapsed {
        sidebar_narrow()
    } else {
        sidebar_wide()
    });
    let untrusted: std::collections::HashSet<String> = untrusted_list.into_iter().collect();
    let host_for_state = host.clone();
    let registry = cx.new(|cx| Registry::new(host, data_dir.clone(), untrusted, cx));
    let repos = store.read(cx).enabled_repos();
    registry.update(cx, |r, cx| r.load_cached_index(repos, cx));
    let loaded: Vec<Source> = {
        let r = registry.read(cx);
        r.sources.iter().filter_map(|s| r.source(&s.id)).collect()
    };
    downloads::get(cx).update(cx, |d, cx| d.restore_for_sources(&loaded, cx));
    let menu = menu::init(store.clone(), cache.clone(), cx);
    let banner = cx.new(|cx| update::Banner::new(store.clone(), cx));
    let subs = vec![cx.observe(&registry, |registry, cx| {
        let loaded: Vec<Source> = {
            let r = registry.read(cx);
            r.sources.iter().filter_map(|s| r.source(&s.id)).collect()
        };
        downloads::get(cx).update(cx, |d, cx| d.restore_for_sources(&loaded, cx));
    })];
    sync::run(store.clone(), cx);
    cx.spawn({
        let store = store.clone();
        async move |cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(5))
                .await;
            cx.update(|cx| update::check(store, false, cx));
        }
    })
    .detach();
    let registry_bg = registry.clone();
    let store_bg = store.clone();
    cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(std::time::Duration::from_secs(5))
            .await;
        cx.update(|cx| {
            let (off, last, repos) = {
                let s = store_bg.read(cx);
                let p = s.prefs();
                (
                    p.ext_updates_off,
                    p.last_ext_update_check,
                    s.repos().to_vec(),
                )
            };
            let day_ms: i64 = 24 * 60 * 60 * 1000;
            let now_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            if off || now_ms - last < day_ms || repos.is_empty() {
                return;
            }
            registry_bg.update(cx, |r, cx| r.refresh_index_daily(store_bg.clone(), cx));
        });
    })
    .detach();
    let (tray_handle, tray_rx) = match tray::start() {
        Some((h, rx)) => (Some(h), Some(rx)),
        None => (None, None),
    };
    let tray_active = tray_handle.is_some();
    if let Some(mut rx) = tray_rx {
        cx.spawn(async move |cx| {
            use futures::StreamExt;
            while let Some(action) = rx.next().await {
                cx.update(|cx| handle_tray_action(action, cx));
            }
        })
        .detach();
    }
    let last_tab = startup_tab(store.read(cx).prefs());
    cx.set_global(AppState {
        host: host_for_state,
        store,
        cache,
        registry,
        menu,
        banner,
        last_tab,
        quitting: false,
        tray_active,
        _tray: tray_handle,
        _subs: subs,
    });
}

fn open_main_window(initial_tab: Option<Tab>, cx: &mut App) {
    let (window_rect, maximized) = {
        let store = cx.global::<AppState>().store.read(cx);
        let p = store.prefs();
        (p.window_rect, p.window_maximized)
    };
    let centered = Bounds::centered(None, size(px(1280.), px(860.)), cx);
    let bounds = saved_bounds(window_rect, cx).unwrap_or(centered);
    let window_bounds = if maximized {
        WindowBounds::Maximized(bounds)
    } else {
        WindowBounds::Windowed(bounds)
    };
    let (titlebar, decorations) = titlebar::options();
    cx.open_window(
        WindowOptions {
            window_bounds: Some(window_bounds),
            titlebar: Some(titlebar),
            window_decorations: decorations,
            app_id: Some(APP_ID.into()),
            ..Default::default()
        },
        move |window, cx| cx.new(|cx| Root::new(initial_tab, window, cx)),
    )
    .expect("open window");
    cx.activate(true);
}

fn handle_tray_action(action: tray::TrayAction, cx: &mut App) {
    match action {
        tray::TrayAction::Quit => {
            if cx.has_global::<AppState>() {
                cx.global_mut::<AppState>().quitting = true;
            }
            cx.quit();
        }
        tray::TrayAction::Open => {
            if let Some(handle) = cx.windows().into_iter().find_map(|w| w.downcast::<Root>()) {
                let _ = handle.update(cx, |_, window, _| window.activate_window());
                cx.activate(true);
            } else {
                open_main_window(None, cx);
            }
        }
        tray::TrayAction::Tab(tab) => {
            if let Some(handle) = cx.windows().into_iter().find_map(|w| w.downcast::<Root>()) {
                let _ = handle.update(cx, |root, window, cx| {
                    root.close_reader(window, cx);
                    root.show(tab, window, cx);
                    window.activate_window();
                });
                cx.activate(true);
            } else {
                open_main_window(Some(tab), cx);
            }
        }
    }
}

struct Root {
    cache: Entity<ImageCache>,
    store: Entity<Store>,
    host: Arc<Host>,
    registry: Entity<Registry>,
    tab: Tab,
    library: Entity<Library>,
    sources: Entity<Sources>,
    browse: Entity<Browse>,
    global: Entity<global::GlobalSearch>,
    catalog: Option<Entity<Catalog>>,
    history: Option<Entity<History>>,
    bookmarks: Option<Entity<Bookmarks>>,
    saved: Option<Entity<saved::Saved>>,
    settings: Option<Entity<settings::Settings>>,
    manga: Option<(Entity<MangaView>, Subscription)>,
    migrate: Option<(Entity<migrate::Migrate>, Subscription)>,
    reader: Option<(Entity<Reader>, Subscription)>,
    menu: Entity<menu::SeriesMenu>,
    palette: Option<palette::Palette>,
    /// A site check or sign-in shown over the window.
    check: Option<Entity<challenge::Check>>,
    check_sub: Option<Subscription>,
    /// An extension's own check view, shown over the window while it wants a tap.
    ext_check: Option<(i64, Entity<challenge::Check>, Subscription)>,
    banner: Entity<update::Banner>,
    ext_updates_dismissed: std::collections::HashSet<(String, String)>,
    /// The series panel that's sliding shut, kept until it's out of sight.
    closing: Option<Entity<MangaView>>,
    /// Bumped each time the panel opens or closes, or the sidebar folds, so their slides start over.
    panel_moves: usize,
    sidebar_moves: usize,
    /// The right-clicked source, its package, and where
    pin_menu: Option<(String, String, gpui::Point<gpui::Pixels>)>,
    side_scroll: gpui::ScrollHandle,
    pub(crate) updates_count: usize,
    window_active: bool,
    launched_at: i64,
    focus: gpui::FocusHandle,
    _subs: Vec<Subscription>,
}

impl Root {
    fn new(initial_tab: Option<Tab>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (host_for_root, store, cache, registry, menu, banner, last_tab) = {
            let state = cx.global::<AppState>();
            (
                state.host.clone(),
                state.store.clone(),
                state.cache.clone(),
                state.registry.clone(),
                state.menu.clone(),
                state.banner.clone(),
                state.last_tab,
            )
        };
        let updates_count = library::unread_updates_count(store.read(cx));
        theme::apply(&store.read(cx).prefs(), theme::system_dark(window));
        let library = cx.new(|cx| Library::new(store.clone(), registry.clone(), cache.clone(), cx));
        cx.set_global(crate::library::Shared(library.clone()));
        let sources = cx.new(|cx| Sources::new(registry.clone(), store.clone(), cache.clone(), cx));
        let browse = cx.new(|cx| Browse::new(registry.clone(), store.clone(), cache.clone(), cx));
        let global = cx.new(|cx| {
            global::GlobalSearch::new(registry.clone(), store.clone(), cache.clone(), cx)
        });
        let subs = vec![
            cx.observe(&store, |this, store, cx| {
                this.updates_count = library::unread_updates_count(store.read(cx));
                cx.notify();
            }),
            cx.observe_window_bounds(window, |this, window, cx| {
                // While fullscreen the window isn't maximized, so leave the saved state alone.
                if window.is_fullscreen() {
                    return;
                }
                let maximized = window.is_maximized();
                // A tiled window is still windowed here, so its half-screen geometry is what
                // gets saved; the compositor places it again where it likes on the next launch.
                let rect = (!maximized).then(|| {
                    let bounds = window.bounds();
                    [
                        f32::from(bounds.origin.x),
                        f32::from(bounds.origin.y),
                        f32::from(bounds.size.width),
                        f32::from(bounds.size.height),
                    ]
                });
                this.store
                    .update(cx, |store, cx| store.set_window_state(maximized, rect, cx));
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                let was_active = this.window_active;
                let now_active = window.is_window_active();
                this.window_active = now_active;
                let check_open = this.check.as_ref().is_some_and(|c| c.read(cx).is_open())
                    || this
                        .ext_check
                        .as_ref()
                        .is_some_and(|(_, c, _)| c.read(cx).is_open());
                let trigger = {
                    let s = this.store.read(cx);
                    should_sync_on_focus(
                        s.prefs().sync_on_focus,
                        was_active,
                        now_active,
                        check_open,
                        &s.sync_status,
                        this.launched_at,
                        store::now_ms(),
                    )
                };
                if trigger {
                    sync::run(this.store.clone(), cx);
                }
            }),
            cx.subscribe_in(&menu, window, |this, _, ev: &OpenManga, window, cx| {
                this.open_manga(ev, window, cx)
            }),
            cx.subscribe_in(
                &menu,
                window,
                |this, _, ev: &saved::OpenSaved, window, cx| this.open_saved(ev, window, cx),
            ),
            cx.subscribe_in(&menu, window, |this, _, ev: &Resume, window, cx| {
                this.resume(ev, window, cx)
            }),
            cx.observe(&registry, |this, _, cx| {
                this.sync_nsfw(cx);
                cx.notify();
            }),
            cx.subscribe(&menu, |this, _, ev: &menu::Select, cx| {
                this.library
                    .update(cx, |l, cx| l.pick_first((ev.0.clone(), ev.1.clone()), cx))
            }),
            cx.subscribe_in(&sources, window, |this, _, ev: &OpenSource, window, cx| {
                this.show(Tab::Browse, window, cx);
                this.browse.update(cx, |b, cx| {
                    if ev.latest {
                        b.select_latest(&ev.id, cx);
                    } else {
                        b.select(&ev.id, cx);
                    }
                });
            }),
            cx.subscribe_in(
                &sources,
                window,
                |this, _, _: &OpenGlobalSearch, window, cx| this.show(Tab::Search, window, cx),
            ),
            cx.subscribe_in(
                &sources,
                window,
                |this, _, _: &OpenExtensions, window, cx| this.show(Tab::Extensions, window, cx),
            ),
            cx.subscribe_in(&browse, window, |this, _, ev: &OpenManga, window, cx| {
                this.open_manga(ev, window, cx)
            }),
            cx.subscribe_in(&browse, window, |this, _, _: &BackToSources, window, cx| {
                this.show(Tab::Sources, window, cx)
            }),
            cx.subscribe_in(&global, window, |this, _, ev: &OpenManga, window, cx| {
                this.open_manga(ev, window, cx)
            }),
            cx.subscribe_in(
                &global,
                window,
                |this, _, ev: &global::SeeAll, window, cx| {
                    this.show(Tab::Browse, window, cx);
                    this.browse.update(cx, |b, cx| {
                        b.search_for(&ev.source_id, ev.query.clone(), cx)
                    });
                },
            ),
            cx.subscribe_in(&library, window, |this, _, ev: &OpenManga, window, cx| {
                this.open_manga(ev, window, cx)
            }),
            cx.subscribe_in(&library, window, |this, _, ev: &Resume, window, cx| {
                this.resume(ev, window, cx)
            }),
            cx.subscribe_in(&library, window, |this, _, _: &GoBrowse, window, cx| {
                this.show(Tab::Sources, window, cx)
            }),
            cx.subscribe_in(&library, window, |this, _, ev: &OpenSource, window, cx| {
                this.show(Tab::Browse, window, cx);
                this.browse.update(cx, |b, cx| b.select(&ev.id, cx));
            }),
            {
                let store = store.clone();
                window.observe_window_appearance(move |window, cx| {
                    theme::apply(&store.read(cx).prefs(), theme::system_dark(window));
                    window.refresh();
                })
            },
        ];
        let tab = initial_tab.unwrap_or(last_tab);
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut root = Root {
            cache,
            store,
            host: host_for_root,
            registry,
            tab,
            library,
            sources,
            browse,
            global,
            catalog: None,
            history: None,
            bookmarks: None,
            saved: None,
            settings: None,
            manga: None,
            migrate: None,
            reader: None,
            menu,
            palette: None,
            check: None,
            check_sub: None,
            ext_check: None,
            banner,
            ext_updates_dismissed: Default::default(),
            closing: None,
            panel_moves: 0,
            sidebar_moves: 0,
            pin_menu: None,
            side_scroll: Default::default(),
            updates_count,
            window_active: window.is_window_active(),
            launched_at: store::now_ms(),
            focus,
            _subs: subs,
        };
        // Initialize startup tabs via `show` so lazy tabs (History, Bookmarks, Settings, Extensions) register their subscriptions.
        root.show(tab, window, cx);
        root
    }

    /// Remembers which sources the repos flag as 18+, or as mixing 18+ in, so they can be hidden.
    fn sync_nsfw(&mut self, cx: &mut Context<Self>) {
        let (nsfw, mixed): (Vec<String>, Vec<String>) = {
            let Some(index) = self.registry.read(cx).index.clone() else {
                return;
            };
            // Only sources in use: installed ones, and ones a saved series came from.
            let mut used: std::collections::HashSet<String> = self
                .store
                .read(cx)
                .all_series()
                .iter()
                .map(|s| s.source.clone())
                .collect();
            used.extend(self.registry.read(cx).sources.iter().map(|s| s.id.clone()));
            let ids = |flag: fn(&extensions::Ext) -> bool| -> Vec<String> {
                index
                    .iter()
                    .filter(|e| flag(e))
                    .flat_map(|e| e.source_ids.iter())
                    .filter(|id| used.contains(*id))
                    .cloned()
                    .collect()
            };
            (ids(|e| e.nsfw), ids(|e| e.mixed))
        };
        let p = self.store.read(cx).prefs();
        if nsfw.iter().all(|id| p.nsfw_sources.contains(id))
            && mixed.iter().all(|id| p.mixed_sources.contains(id))
        {
            return;
        }
        self.store.update(cx, |s, cx| {
            s.edit_prefs(cx, |p| {
                for (known, new) in [(&mut p.nsfw_sources, nsfw), (&mut p.mixed_sources, mixed)] {
                    for id in new {
                        if !known.contains(&id) {
                            known.push(id);
                        }
                    }
                }
            })
        });
    }

    fn zoom_by(&mut self, delta: f32, cx: &mut Context<Self>) {
        set_ui_scale(ui_scale() + delta);
        let z = ui_scale();
        self.store.update(cx, |s, cx| s.set_zoom(z, cx));
        cx.refresh_windows();
    }

    fn show(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        self.tab = tab;
        if cx.has_global::<AppState>() {
            cx.global_mut::<AppState>().last_tab = tab;
        }
        self.menu.update(cx, |m, cx| m.close(cx));
        self.library.update(cx, |l, cx| {
            l.updates_page = tab == Tab::Updates;
            if tab == Tab::Library {
                l.refresh_downloads();
            }
            l.stop_picking(cx);
            l.close_menu(window, cx);
            cx.notify();
        });
        if let Some(bookmarks) = &self.bookmarks {
            bookmarks.update(cx, |b, cx| b.close_menu(window, cx));
        }
        self.close_manga(cx);
        self.migrate = None;
        match tab {
            Tab::Extensions if self.catalog.is_none() => {
                let registry = self.registry.clone();
                let (store, cache) = (self.store.clone(), self.cache.clone());
                self.catalog = Some(cx.new(|cx| Catalog::new(registry, store, cache, cx)));
            }
            Tab::History if self.history.is_none() => {
                let (store, registry, cache) = (
                    self.store.clone(),
                    self.registry.clone(),
                    self.cache.clone(),
                );
                let history = cx.new(|cx| History::new(store, registry, cache, cx));
                self._subs.push(cx.subscribe_in(
                    &history,
                    window,
                    |this, _, ev: &Resume, window, cx| this.resume(ev, window, cx),
                ));
                self._subs.push(cx.subscribe_in(
                    &history,
                    window,
                    |this, _, ev: &OpenManga, window, cx| this.open_manga(ev, window, cx),
                ));
                self.history = Some(history);
            }
            Tab::Bookmarks if self.bookmarks.is_none() => {
                let (store, registry, cache) = (
                    self.store.clone(),
                    self.registry.clone(),
                    self.cache.clone(),
                );
                let bookmarks = cx.new(|cx| Bookmarks::new(store, registry, cache, cx));
                self._subs.push(cx.subscribe_in(
                    &bookmarks,
                    window,
                    |this, _, ev: &OpenBookmark, window, cx| {
                        this.resume(&ev.resume, window, cx);
                        if let Some((reader, _)) = &this.reader {
                            let (page, top) = (ev.resume.page, ev.top);
                            reader.update(cx, |r, _| r.jump_to(page, top));
                        }
                    },
                ));
                self._subs.push(cx.subscribe_in(
                    &bookmarks,
                    window,
                    |this, _, ev: &OpenManga, window, cx| this.open_manga(ev, window, cx),
                ));
                self.bookmarks = Some(bookmarks);
            }
            Tab::Saved => {
                if let Some(saved) = &self.saved {
                    saved.update(cx, |s, cx| s.rescan(cx));
                } else {
                    let (store, registry, cache) = (
                        self.store.clone(),
                        self.registry.clone(),
                        self.cache.clone(),
                    );
                    let saved = cx.new(|cx| saved::Saved::new(store, registry, cache, cx));
                    self._subs.push(cx.subscribe_in(
                        &saved,
                        window,
                        |this, _, ev: &saved::OpenSaved, window, cx| {
                            this.open_saved(ev, window, cx)
                        },
                    ));
                    self.saved = Some(saved);
                }
            }
            Tab::Settings if self.settings.is_none() => {
                let (store, host) = (self.store.clone(), self.host.clone());
                self.settings = Some(cx.new(|cx| settings::Settings::new(store, host, cx)));
            }
            _ => {}
        }
        cx.notify();
    }

    fn open_manga(&mut self, ev: &OpenManga, window: &mut Window, cx: &mut Context<Self>) {
        let (source, manga, cache, store) = (
            ev.source.clone(),
            ev.manga.clone(),
            self.cache.clone(),
            self.store.clone(),
        );
        let view = cx.new(|cx| MangaView::new(source, cache, store, manga, cx));
        self.attach_manga(view, window, cx);
    }

    fn open_saved(&mut self, ev: &saved::OpenSaved, window: &mut Window, cx: &mut Context<Self>) {
        let (source, manga, chapters, cache, store) = (
            ev.source.clone(),
            ev.manga.clone(),
            ev.chapters.clone(),
            self.cache.clone(),
            self.store.clone(),
        );
        let view = cx.new(|cx| MangaView::local(source, cache, store, manga, chapters, cx));
        self.attach_manga(view, window, cx);
    }

    fn attach_manga(
        &mut self,
        view: Entity<MangaView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sub = cx.subscribe_in(
            &view,
            window,
            |this, view, ev: &MangaEvent, window, cx| match ev {
                MangaEvent::Back => this.close_manga(cx),
                MangaEvent::Read {
                    chapters,
                    index,
                    page,
                } => {
                    let (source, manga) = {
                        let v = view.read(cx);
                        (v.source.clone(), v.manga.clone())
                    };
                    this.open_reader(source, manga, chapters.clone(), *index, *page, window, cx);
                }
                MangaEvent::Migrate => {
                    let saved = {
                        let v = view.read(cx);
                        this.store
                            .read(cx)
                            .get(&v.source.id, v.manga["url"].as_str().unwrap_or_default())
                            .cloned()
                    };
                    if let Some(series) = saved {
                        this.open_migrate(series, window, cx);
                    }
                }
            },
        );
        if self.manga.is_none() {
            self.panel_moves += 1;
        }
        self.closing = None;
        self.manga = Some((view, sub));
        cx.notify();
    }

    fn close_manga(&mut self, cx: &mut Context<Self>) {
        let Some((view, _)) = self.manga.take() else {
            return;
        };
        if let Some(saved) = &self.saved {
            saved.update(cx, |s, cx| s.rescan(cx));
        }
        self.closing = Some(view);
        self.panel_moves += 1;
        let moves = self.panel_moves;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SLIDE).await;
            let _ = this.update(cx, |this, cx| {
                if this.panel_moves == moves {
                    this.closing = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn open_migrate(&mut self, series: store::Series, window: &mut Window, cx: &mut Context<Self>) {
        let (registry, store, cache) = (
            self.registry.clone(),
            self.store.clone(),
            self.cache.clone(),
        );
        let view = cx.new(|cx| migrate::Migrate::new(series, &registry, store, cache, cx));
        let sub = cx.subscribe_in(
            &view,
            window,
            |this, _, ev: &migrate::MigrateEvent, window, cx| {
                this.migrate = None;
                if let migrate::MigrateEvent::Done { source, manga } = ev {
                    this.open_manga(
                        &OpenManga {
                            source: source.clone(),
                            manga: manga.clone(),
                        },
                        window,
                        cx,
                    );
                }
                cx.notify();
            },
        );
        self.library.update(cx, |l, cx| l.stop_picking(cx));
        self.migrate = Some((view, sub));
        cx.notify();
    }

    fn resume(&mut self, ev: &Resume, window: &mut Window, cx: &mut Context<Self>) {
        self.open_reader(
            ev.source.clone(),
            ev.manga.clone(),
            ev.chapters.clone(),
            ev.index,
            ev.page,
            window,
            cx,
        );
    }

    fn close_reader(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((reader, _)) = self.reader.take() else {
            return;
        };
        reader.update(cx, |r, cx| {
            r.release_all(Some(window), cx);
            r.leave_fullscreen(window);
        });
        sync::run(self.store.clone(), cx);
        self.focus.focus(window, cx);
        cx.notify();
    }

    #[allow(clippy::too_many_arguments)]
    fn open_reader(
        &mut self,
        source: Source,
        manga: Value,
        chapters: Arc<Vec<Value>>,
        index: usize,
        page: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (cache, store) = (self.cache.clone(), self.store.clone());
        let reader = cx.new(|cx| {
            Reader::new(
                source, cache, store, manga, chapters, index, page, window, cx,
            )
        });
        let sub = cx.subscribe_in(&reader, window, |this, _, _: &ReaderEvent, window, cx| {
            this.close_reader(window, cx);
        });
        self.reader = Some((reader, sub));
        cx.notify();
    }

    fn sync_toast(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let s = self.store.read(cx);
        let toast = s.sync_toast.clone()?;
        let sync_run = s.sync_run;
        let check_open = self.check.as_ref().is_some_and(|c| c.read(cx).is_open());
        let banner_visible = !check_open && crate::update::pending(s).is_some();
        let bottom = if banner_visible { 24. + 52. } else { 24. };
        let (icon_path, icon_color, border_color) = match toast.kind {
            crate::store::SyncToastKind::Syncing => (
                "icons/sync.svg",
                crate::theme().warning,
                crate::theme().warning,
            ),
            crate::store::SyncToastKind::Done => (
                "icons/sync-done.svg",
                crate::theme().success,
                crate::theme().outline,
            ),
            crate::store::SyncToastKind::Error => (
                "icons/sync-error.svg",
                crate::theme().primary,
                crate::theme().primary,
            ),
        };
        let icon = gpui::svg()
            .path(icon_path)
            .size(u(15.))
            .flex_none()
            .text_color(rgb(icon_color));
        let icon = if toast.kind == crate::store::SyncToastKind::Syncing {
            icon.with_animation(
                ("toast-sync-spin", sync_run),
                Animation::new(std::time::Duration::from_millis(900)).repeat(),
                |svg, t| {
                    svg.with_transformation(gpui::Transformation::rotate(gpui::radians(
                        -std::f32::consts::TAU * t,
                    )))
                },
            )
            .into_any_element()
        } else {
            icon.into_any_element()
        };
        let store = self.store.clone();
        Some(
            div()
                .id("sync-toast")
                .occlude()
                .absolute()
                .bottom(u(bottom))
                .right(u(28.))
                .h(u(40.))
                .pl(u(14.))
                .pr(u(6.))
                .gap(u(10.))
                .flex()
                .items_center()
                .rounded(u(20.))
                .bg(rgb(crate::theme().surface_container_high))
                .border_1()
                .border_color(rgb(border_color))
                .text_size(u(13.))
                .text_color(rgb(crate::theme().on_surface))
                .child(icon)
                .child(div().max_w(u(360.)).truncate().child(toast.text))
                .child(
                    div()
                        .id("sync-toast-close")
                        .size(u(if density().is_touch() { 34. } else { 28. }))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .text_size(u(16.))
                        .text_color(rgb(crate::theme().on_surface_faint))
                        .cursor_pointer()
                        .hover(|st| st.text_color(rgb(crate::theme().on_surface)))
                        .child("×")
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            store.update(cx, |s, cx| s.dismiss_sync_toast(cx));
                        }),
                )
                .into_any_element(),
        )
    }
}

impl Render for Root {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = self.page(window, cx);
        titlebar::wrap(page, window)
    }
}

impl Root {
    fn checking(&self, cx: &App) -> bool {
        self.check
            .iter()
            .chain(self.ext_check.iter().map(|c| &c.1))
            .any(|c| c.read(cx).is_open())
    }

    fn extension_update_banner(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        EXT_BANNER.store(false, Ordering::Relaxed);
        if self.tab == Tab::Extensions
            || self.store.read(cx).prefs().ext_updates_off
            || self.migrate.is_some()
            || self.checking(cx)
            || update::pending(self.store.read(cx)).is_some()
        {
            return None;
        }
        let (todo, running) = self.registry.read(cx).updates();
        let failed = self.registry.read(cx).update_errors.len();
        if todo.is_empty() && running == 0 && failed == 0 {
            return None;
        }
        let updating = todo.is_empty() && running > 0;
        let show_error = failed > 0 && !updating;
        if !updating
            && !show_error
            && todo.iter().all(|e| {
                self.ext_updates_dismissed
                    .contains(&(e.pkg.clone(), e.version.clone()))
            })
        {
            return None;
        }
        let count = todo.len();
        let label = if show_error {
            if failed == 1 {
                "1 extension failed to update".to_string()
            } else {
                format!("{failed} extensions failed to update")
            }
        } else if updating {
            "Updating extensions…".to_string()
        } else if count == 1 {
            "1 extension update available".to_string()
        } else {
            format!("{count} extension updates available")
        };
        EXT_BANNER.store(true, Ordering::Relaxed);
        Some(
            div()
                .id("ext-update-banner")
                .absolute()
                .bottom(u(24. + library::bar_room()))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .occlude()
                        .flex()
                        .items_center()
                        .gap(u(18.))
                        .h(u(48.))
                        .pl(u(20.))
                        .pr(u(12.))
                        .when(updating, |d| d.pr(u(20.)))
                        .rounded(u(12.))
                        .bg(rgb(crate::theme().surface_container))
                        .border_1()
                        .border_color(rgb(crate::theme().outline))
                        .text_size(u(13.))
                        .child(
                            div()
                                .flex_none()
                                .size(u(8.))
                                .rounded_full()
                                .bg(rgb(crate::theme().primary)),
                        )
                        .child(
                            div()
                                .text_color(rgb(crate::theme().on_surface))
                                .whitespace_nowrap()
                                .child(label),
                        )
                        .when(!updating, |d| {
                            d.child(
                                div()
                                    .id("ext-update-dismiss")
                                    .px(u(8.))
                                    .py(u(4.))
                                    .rounded(u(8.))
                                    .cursor_pointer()
                                    .text_color(rgb(crate::theme().on_surface_variant))
                                    .hover(|s| {
                                        s.text_color(rgb(crate::theme().on_surface))
                                            .bg(rgb(crate::theme().surface_container_highest))
                                    })
                                    .child("Dismiss")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        let (todo, _) = this.registry.update(cx, |r, _| {
                                            r.update_errors.clear();
                                            r.updates()
                                        });
                                        this.ext_updates_dismissed
                                            .extend(todo.into_iter().map(|e| (e.pkg, e.version)));
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id("ext-update-all")
                                    .h(u(30.))
                                    .px(u(14.))
                                    .flex()
                                    .items_center()
                                    .rounded(u(8.))
                                    .cursor_pointer()
                                    .bg(rgb(crate::theme().primary))
                                    .text_color(rgb(crate::theme().background))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .hover(|s| s.bg(rgb(crate::theme().primary_text)))
                                    .child(if show_error {
                                        "View in Extensions"
                                    } else {
                                        "Update all"
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        if show_error {
                                            this.show(Tab::Extensions, window, cx);
                                        } else {
                                            let (todo, _) = this.registry.read(cx).updates();
                                            this.registry.update(cx, |r, cx| {
                                                for ext in todo {
                                                    r.install(ext, cx);
                                                }
                                            });
                                        }
                                    })),
                            )
                        }),
                )
                .into_any_element(),
        )
    }

    fn page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        window.set_rem_size(u(16.));
        let root = div()
            .relative()
            .size_full()
            .flex()
            .bg(rgb(crate::theme().background))
            .text_color(rgb(crate::theme().on_surface))
            .font_family(fonts::sans())
            .text_size(u(14.))
            .on_action(|_: &ToggleFullscreen, window, _| window.toggle_fullscreen());
        if let Some((reader, _)) = &self.reader {
            return root
                .child(reader.clone())
                .children(self.check.clone())
                .children(self.ext_check.as_ref().map(|c| c.1.clone()));
        }
        let screen: AnyElement = match self.tab {
            _ if self.migrate.is_some() => {
                self.migrate.as_ref().unwrap().0.clone().into_any_element()
            }
            Tab::Library | Tab::Updates => self.library.clone().into_any_element(),
            Tab::Sources => self.sources.clone().into_any_element(),
            Tab::Browse => self.browse.clone().into_any_element(),
            Tab::Search => self.global.clone().into_any_element(),
            Tab::Downloads => downloads::get(cx).into_any_element(),
            Tab::Saved => self
                .saved
                .clone()
                .map(IntoElement::into_any_element)
                .unwrap_or_else(|| div().into_any_element()),
            Tab::Extensions => self
                .catalog
                .clone()
                .map(IntoElement::into_any_element)
                .unwrap_or_else(|| div().into_any_element()),
            Tab::History => self
                .history
                .clone()
                .map(IntoElement::into_any_element)
                .unwrap_or_else(|| div().into_any_element()),
            Tab::Bookmarks => self
                .bookmarks
                .clone()
                .map(IntoElement::into_any_element)
                .unwrap_or_else(|| div().into_any_element()),
            Tab::Settings => self
                .settings
                .clone()
                .map(IntoElement::into_any_element)
                .unwrap_or_else(|| div().into_any_element()),
        };
        // In touch densities, open series take the full content area instead of Classic's slide-over panel.
        let full_area = density().is_touch();
        let open = self.manga.is_some();
        let active_manga = self
            .manga
            .as_ref()
            .map(|(m, _)| m.clone())
            .filter(|_| self.migrate.is_none());
        let screen: AnyElement = if full_area {
            if let Some(view) = active_manga {
                view.into_any_element()
            } else {
                screen
            }
        } else {
            screen
        };
        let view = if full_area {
            None
        } else {
            self.manga
                .as_ref()
                .map(|(m, _)| m.clone())
                .or_else(|| self.closing.clone())
                .filter(|_| self.migrate.is_none())
        };
        let panel = view.map(|view| {
            let panel_w = series_panel_width();
            let (from, to) = if open { (0., panel_w) } else { (panel_w, 0.) };
            div()
                .flex_none()
                .relative()
                .h_full()
                .overflow_hidden()
                .border_l_1()
                .border_color(rgb(crate::theme().outline_variant))
                .bg(rgb(crate::theme().surface_container))
                // A fixed width pinned to the right, so it slides in whole instead of rewrapping.
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .right_0()
                        .w(u(panel_w))
                        .child(view),
                )
                .with_animation(
                    ("panel", self.panel_moves),
                    Animation::new(SLIDE).with_easing(gpui::ease_out_quint()),
                    move |d, t| {
                        let w = from + (to - from) * t;
                        PANEL.store(w.to_bits(), Ordering::Relaxed);
                        d.w(u(w))
                    },
                )
        });
        if panel.is_none() {
            PANEL.store(0f32.to_bits(), Ordering::Relaxed);
        }
        root.track_focus(&self.focus)
            .on_action(
                cx.listener(|this, _: &ShowLibrary, window, cx| {
                    this.show(Tab::Library, window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &ShowBrowse, window, cx| this.show(Tab::Sources, window, cx)),
            )
            .on_action(cx.listener(|this, _: &ShowExtensions, window, cx| {
                this.show(Tab::Extensions, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &ShowHistory, window, cx| {
                    this.show(Tab::History, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &ShowBookmarks, window, cx| {
                this.show(Tab::Bookmarks, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ShowSettings, window, cx| {
                this.show(Tab::Settings, window, cx)
            }))
            .on_action(cx.listener(|this, _: &Search, window, cx| this.open_palette(window, cx)))
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| this.toggle_sidebar(cx)))
            .on_action(cx.listener(|this, _: &ZoomIn, _, cx| this.zoom_by(0.1, cx)))
            .on_action(cx.listener(|this, _: &ZoomOut, _, cx| this.zoom_by(-0.1, cx)))
            .on_action(cx.listener(|this, _: &ZoomReset, _, cx| this.zoom_by(1. - ui_scale(), cx)))
            .child(self.sidebar(cx))
            .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, window, cx| {
                if ev.keystroke.key != "escape" {
                    return;
                }
                if this.menu.read(cx).is_open() {
                    cx.stop_propagation();
                    this.menu.update(cx, |m, cx| m.close(cx));
                } else if let Some(manga) = this.manga.as_ref().map(|(m, _)| m.clone()) {
                    cx.stop_propagation(); // or macOS would leave full screen too
                    if !manga.update(cx, |m, cx| m.close_overlay(cx)) {
                        this.close_manga(cx);
                    }
                } else if this.library.update(cx, |l, cx| l.escape(window, cx)) {
                    cx.stop_propagation();
                } else if !cfg!(target_os = "macos") && window.is_fullscreen() && !this.checking(cx)
                {
                    // macOS does this by itself
                    cx.stop_propagation();
                    window.toggle_fullscreen();
                }
            }))
            .child(div().flex_1().min_w_0().h_full().child(screen))
            .children(panel)
            .child(self.menu.clone())
            .children(self.palette(cx))
            .children(self.check.clone())
            .children(self.ext_check.as_ref().map(|c| c.1.clone()))
            .children((!self.checking(cx)).then(|| self.banner.clone()))
            .children(self.sync_toast(cx))
            .children(self.extension_update_banner(cx))
    }
}

/// The saved window position and size, if it still starts on a connected display.
fn saved_bounds(rect: Option<[f32; 4]>, cx: &App) -> Option<Bounds<Pixels>> {
    let [x, y, width, height] = rect?;
    if ![x, y, width, height].iter().all(|v| v.is_finite()) || width < 320. || height < 240. {
        return None;
    }
    let on_a_display = cx.displays().iter().any(|display| {
        let bounds = display.bounds();
        let (left, top) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
        x >= left
            && x < left + f32::from(bounds.size.width)
            && y >= top
            && y < top + f32::from(bounds.size.height)
    });
    on_a_display.then(|| Bounds {
        origin: point(px(x), px(y)),
        size: size(px(width), px(height)),
    })
}

pub(crate) fn data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("NANO_DATA") {
        return dir.into();
    }
    if let Some(dir) = portable::data() {
        return dir;
    }
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/Nano Tail")
    } else if cfg!(windows) {
        PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("Nano Tail")
    } else {
        home.join(".local/share/nano-tail")
    }
}

#[cfg(target_os = "linux")]
fn webkit_flags() {
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some()
        && std::env::var("GDK_BACKEND").map_or(true, |b| !b.starts_with("x11"));
    if !wayland {
        return;
    }
    for key in [
        "WEBKIT_DISABLE_COMPOSITING_MODE",
        "WEBKIT_DISABLE_DMABUF_RENDERER",
    ] {
        if std::env::var_os(key).is_none() {
            unsafe { std::env::set_var(key, "1") };
        }
    }
}

fn maybe_run_cli(args: &[String], data_dir: PathBuf) -> Option<i32> {
    if args.iter().any(|a| a == "--background-update") {
        let force = args.iter().any(|a| a == "--force");
        return Some(background::run_update(data_dir, force));
    }
    if args.iter().any(|a| a == "--write-service") {
        return Some(match background::write_unit_files() {
            Ok(dir) => {
                println!(
                    "Wrote {} and {} to {}",
                    background::SERVICE_NAME,
                    background::TIMER_NAME,
                    dir.display()
                );
                println!("Enable with:\n  {}", background::ENABLE_CMD);
                0
            }
            Err(e) => {
                eprintln!("{e}");
                1
            }
        });
    }
    if args.iter().any(|a| a == "--remove-service") {
        return Some(match background::remove_unit_files() {
            Ok(()) => {
                println!(
                    "Removed {} and {}",
                    background::SERVICE_NAME,
                    background::TIMER_NAME
                );
                println!(
                    "If still active on host, disable with:\n  {}",
                    background::DISABLE_CMD
                );
                0
            }
            Err(e) => {
                eprintln!("{e}");
                1
            }
        });
    }
    if args.iter().any(|a| a == "--install-service") {
        return Some(match background::enable_native() {
            Ok(()) => {
                if background::is_flatpak() {
                    println!(
                        "Wrote systemd unit files. Enable on host with:\n  {}",
                        background::ENABLE_CMD
                    );
                } else {
                    println!("Enabled and started {}", background::TIMER_NAME);
                }
                0
            }
            Err(e) => {
                eprintln!("{e}");
                1
            }
        });
    }
    if args.iter().any(|a| a == "--uninstall-service") {
        return Some(match background::disable_native() {
            Ok(()) => {
                if background::is_flatpak() {
                    println!(
                        "Removed systemd unit files. Disable on host with:\n  {}",
                        background::DISABLE_CMD
                    );
                } else {
                    println!("Disabled and removed {}", background::TIMER_NAME);
                }
                0
            }
            Err(e) => {
                eprintln!("{e}");
                1
            }
        });
    }
    if args.iter().any(|a| a == "--service-status") {
        println!("units_present={}", background::unit_files_exist());
        if let Some(enabled) = background::is_timer_enabled_native() {
            println!("timer_enabled={enabled}");
        }
        if let Some(st) = background::read_status(&data_dir) {
            println!(
                "last_run_at={} checked={} updated={} downloaded={} failed={} note={}",
                st.last_run_at, st.checked, st.updated, st.downloaded, st.failed, st.note
            );
        }
        return Some(0);
    }
    None
}

/// Steam's Game mode, by what gamescope sets for the apps in it
#[cfg(any(target_os = "linux", test))]
fn in_game_mode(var: impl Fn(&str) -> Option<String>) -> bool {
    var("GAMESCOPE_WAYLAND_DISPLAY").is_some()
        || var("XDG_CURRENT_DESKTOP").is_some_and(|d| d.contains("gamescope"))
}

/// Game mode gives no scale, and GPUI guesses one twice too big
#[cfg(target_os = "linux")]
fn game_mode_scale() {
    let var = |key: &str| std::env::var(key).ok();
    if in_game_mode(var) && var("GPUI_X11_SCALE_FACTOR").is_none() {
        unsafe { std::env::set_var("GPUI_X11_SCALE_FACTOR", "1") };
    }
}

fn ask_to_update() {
    gpui_platform::application()
        .with_assets(Assets)
        .run(|cx: &mut App| {
            load_fonts(cx);
            cx.bind_keys([gpui::KeyBinding::new(
                if cfg!(target_os = "macos") {
                    "cmd-q"
                } else {
                    "ctrl-q"
                },
                Quit,
                None,
            )]);
            cx.on_action(|_: &Quit, cx| cx.quit());
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            let (titlebar, decorations) = titlebar::options();
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                        None,
                        size(px(520.), px(300.)),
                        cx,
                    ))),
                    titlebar: Some(titlebar),
                    window_decorations: decorations,
                    app_id: Some(APP_ID.into()),
                    ..Default::default()
                },
                |_, cx| cx.new(|_| update::TooOld),
            )
            .expect("open window");
            cx.activate(true);
        });
    torrserver::stop();
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    #[cfg(target_os = "linux")]
    game_mode_scale();
    portable::check();
    let data_dir = data_dir();
    std::fs::create_dir_all(&data_dir).expect("create data dir");
    if let Some(code) = maybe_run_cli(&args, data_dir.clone()) {
        std::process::exit(code);
    }
    // Before anything here is opened or written.
    if Store::too_new(&data_dir.join("library.json")) {
        return ask_to_update();
    }
    let instance::Acquire::Primary(instance_server) = instance::acquire(&data_dir) else {
        return;
    };
    let instance::InstanceServer {
        rx: instance_rx,
        guard: _instance_guard,
    } = instance_server;
    #[cfg(target_os = "linux")]
    webkit_flags();
    logs::install_panic_hook(data_dir.clone());
    covers::set_cache_dir(data_dir.join("covers"));
    covers::set_custom_dir(data_dir.join("custom_covers"));
    thumbs::set_dir(data_dir.join("bookmark_thumbs"));
    cache_db::open(&data_dir.join("cache.db"));
    page_cache::set_dir(data_dir.join("pages"));
    downloads::set_dir(data_dir.join("downloads"));
    downloads::set_queue_path(data_dir.join("download-queue.json"));
    local::set_dir(data_dir.join("local"));
    // Kagane serves JPEG XL, which `image` only decodes through this hook.
    jxl_oxide::integration::register_image_decoding_hook();
    fonts::set_dir(data_dir.join("fonts"));
    let first = Store::load(data_dir.join("library.json"));
    logs::set_verbose(first.prefs().verbose_logging);
    fonts::choose(&first.prefs().fonts);
    torrserver::configure(
        data_dir.join("torrserver"),
        first.prefs().torrserver_enabled,
        first.prefs().torrserver_port,
    );
    let heap_mb = first
        .prefs()
        .host_heap_mb
        .unwrap_or_else(host::auto_heap_mb);
    let _ = host::LAUNCH_HEAP_MB.set(heap_mb);
    let host = Host::spawn(&host::host_bin(), &data_dir.join("host"), heap_mb)
        .unwrap_or_else(|e| panic!("start extension host {}: {e}", host::host_bin().display()));

    gpui_platform::application()
        .with_assets(Assets)
        .with_quit_mode(gpui::QuitMode::Explicit)
        .run(move |cx: &mut App| {
        load_fonts(cx);
        fonts::load(cx);
        downloads::init(cx);
        webviews::start(cx, host.clone());
        cx.bind_keys([
            gpui::KeyBinding::new("cmd-1", ShowLibrary, None),
            gpui::KeyBinding::new("cmd-2", ShowBrowse, None),
            gpui::KeyBinding::new("cmd-3", ShowExtensions, None),
            gpui::KeyBinding::new("cmd-4", ShowHistory, None),
            gpui::KeyBinding::new("cmd-5", ShowSettings, None),
            gpui::KeyBinding::new("cmd-6", ShowBookmarks, None),
            gpui::KeyBinding::new("cmd-,", ShowSettings, None),
            gpui::KeyBinding::new(if cfg!(target_os = "macos") { "cmd-k" } else { "ctrl-k" }, Search, None),
            gpui::KeyBinding::new(if cfg!(target_os = "macos") { "cmd-\\" } else { "ctrl-\\" }, ToggleSidebar, None),
            gpui::KeyBinding::new("f11", ToggleFullscreen, None),
            gpui::KeyBinding::new(if cfg!(target_os = "macos") { "cmd-=" } else { "ctrl-=" }, ZoomIn, None),
            gpui::KeyBinding::new(if cfg!(target_os = "macos") { "cmd-+" } else { "ctrl-+" }, ZoomIn, None),
            gpui::KeyBinding::new(if cfg!(target_os = "macos") { "cmd--" } else { "ctrl--" }, ZoomOut, None),
            gpui::KeyBinding::new(if cfg!(target_os = "macos") { "cmd-0" } else { "ctrl-0" }, ZoomReset, None),
            gpui::KeyBinding::new(if cfg!(target_os = "macos") { "cmd-q" } else { "ctrl-q" }, Quit, None),
        ]);
        cx.on_action(|_: &Quit, cx| {
            if cx.has_global::<AppState>() {
                cx.global_mut::<AppState>().quitting = true;
            }
            cx.quit();
        });
        cx.set_menus(vec![gpui::Menu { name: "Nano-Tail".into(), items: vec![gpui::MenuItem::action("Quit Nano-Tail", Quit)], disabled: false }]);
        cx.on_window_closed(|cx, _| {
            // The hidden WebView window shouldn't keep the app open.
            if cx.windows().iter().all(|w| webviews::is_webview_window(cx, w.window_id())) {
                let keep_in_tray = cx.try_global::<AppState>().is_some_and(|state| {
                    let close_to_tray = state.store.read(cx).prefs().close_to_tray;
                    should_keep_running_in_tray(state.tray_active, close_to_tray, state.quitting)
                });
                if !keep_in_tray {
                    cx.quit();
                }
            }
        })
        .detach();

        // NANO_CHALLENGE_TEST=<url> opens the challenge window for a manual check.
        if let Ok(url) = std::env::var("NANO_CHALLENGE_TEST") {
            let host = host.clone();
            cx.spawn(async move |cx| {
                let ua = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Safari/605.1.15";
                let solved = cx.update(|cx| challenge::solve(cx, host, url, ua.into())).await;
                eprintln!("challenge solved: {solved:?}");
            })
            .detach();
        }

        init_app_state(host, data_dir, first, cx);
        cx.spawn(async move |cx| {
            use futures::StreamExt;
            let mut rx = instance_rx;
            while rx.next().await.is_some() {
                cx.update(|cx| handle_tray_action(tray::TrayAction::Open, cx));
            }
        })
        .detach();
        open_main_window(None, cx);
    });
    torrserver::stop();
}
