//! One series: details, then its chapters, in one scrolling list (some series have thousands).
//! Chapters can be searched and filtered by scanlator, which on multi-language sources means by language too.

use crate::covers::{Covers, Fetch, Folder, earliest_chapter, local_key};
use crate::images::ImageCache;
use crate::input::{InputEvent, TextInput, ime_hook};
use crate::store::{
    ChapterProgress, Store, default_visible, now_ms, scanlator_counts, visible_chapters,
};
use crate::u;
use crate::{Source, heading, pill};
use gpui::{
    Animation, AnimationExt, AnyElement, App, AppContext, Bounds, Context, Entity, EventEmitter,
    FocusHandle, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ListAlignment,
    ListState, ObjectFit, ParentElement, Point, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, StyledImage, Subscription, Window, canvas, div, img, list,
    point, prelude::FluentBuilder, px, relative, rgb,
};
use serde_json::{Value, json};
use std::sync::Arc;

const DATE_W: f32 = 96.;
/// Tags shown before the rest are folded away.
const TAGS_SHOWN: usize = 6;
/// A description longer than this is folded to DESC_FOLD_H until opened, and can be folded again.
const DESC_FOLD_CHARS: usize = 240;
const DESC_FOLD_H: f32 = 84.;
/// The series panel's width beside the grid.

const ZOOM_IN: std::time::Duration = std::time::Duration::from_millis(340);
const ZOOM_OUT: std::time::Duration = std::time::Duration::from_millis(280);

/// The cover opened large.
struct Zoom {
    image: Arc<gpui::RenderImage>,
    /// The large copy is loaded, and is ours to free.
    full: bool,
    closing: bool,
}

pub enum MangaEvent {
    Back,
    Read {
        chapters: Arc<Vec<Value>>,
        index: usize,
        page: usize,
    },
    Migrate,
}

#[derive(Clone, Copy)]
enum Item {
    Hero,
    Bar,
    Header,
    Row(usize),
    Empty,
}

pub struct MangaView {
    pub source: Source,
    cache: Entity<ImageCache>,
    store: Entity<Store>,
    covers: Covers,
    /// The cover and its blurred copy.
    backdrop: Option<(Arc<gpui::RenderImage>, Arc<gpui::RenderImage>)>,
    /// Set for a series opened from Downloaded, which can borrow its cover from disk
    folder: Option<Folder>,
    zoom: Option<Zoom>,
    /// Where the small cover is on screen.
    thumb_at: std::rc::Rc<std::cell::Cell<Bounds<gpui::Pixels>>>,
    pub manga: Value,
    chapters: Arc<Vec<Value>>,
    /// Shown from downloads alone, so only downloaded chapters list.
    local: bool,
    /// Hidden scanlators (all groups show until the user picks filters).
    hidden: Vec<String>,
    chosen: bool,
    tags_open: bool,
    desc_open: bool,
    /// Counts toggles so each one restarts the animation, and the text's full height once drawn.
    desc_moves: usize,
    desc_full: std::rc::Rc<std::cell::Cell<f32>>,
    /// `menu_closed` stops the click that closed the menu from reopening it.
    menu: bool,
    menu_closed: Option<std::time::Instant>,
    /// Chapters after the scanlator filter, and the rows left after the search.
    visible: Arc<Vec<Value>>,
    rows: Vec<usize>,
    search: Entity<TextInput>,
    list: ListState,
    info_scroll: ScrollHandle,
    /// The list caches row heights, so re-measure after a zoom change.
    zoom_seen: f32,
    items: Vec<Item>,
    status: SharedString,
    updating: bool,
    /// The last update didn't load, so the site may want a sign-in.
    failed: bool,
    /// Read state of each chapter in `visible`, and the bookmarked urls, from the saved record.
    read: Vec<bool>,
    partial: Vec<Option<ChapterProgress>>,
    bookmarks: std::collections::BTreeSet<String>,
    /// Folder names and sidecar URL index of the chapters on disk.
    downloaded: crate::downloads::Downloaded,
    /// The categories menu, and when it last closed so the click that closed it doesn't reopen it.
    cat_menu: bool,
    cat_closed: Option<std::time::Instant>,
    cat_scroll: ScrollHandle,
    scan_scroll: ScrollHandle,
    cat_focus: FocusHandle,
    cat_prev: Option<FocusHandle>,
    cat_typed: Entity<TextInput>,
    /// Forgets what was typed after a pause
    cat_forget: Option<gpui::Task<()>>,
    /// The chapter whose actions menu is open, and where.
    row_menu: Option<(usize, gpui::Point<gpui::Pixels>)>,
    /// Chapter selection mode, and the selected indexes into `visible`.
    selecting: bool,
    selected: std::collections::BTreeSet<usize>,
    /// The trackers drawer, over the panel while open.
    tracking: Option<Entity<crate::tracking::Tracking>>,
    /// The manual metadata editor modal while open.
    edit_info: Option<Entity<crate::edit_info::EditInfo>>,
    /// Cover right-click / long-press actions menu position.
    cover_menu: Option<Point<gpui::Pixels>>,
    /// Brief feedback toast (e.g. after saving a cover).
    toast: Option<SharedString>,
    toast_gen: u64,
    /// Bumped when the store, downloads, chapters, scanlator filter or search change. The chapter rows are only
    /// rebuilt then, since that copies every chapter.
    data_gen: u64,
    built: Option<u64>,
    /// The search text the rows are filtered by.
    query: String,
    groups: Vec<(String, usize)>,
    desc_blocks: Vec<crate::rich::Block>,
    dl_completed_gen: u64,
    had_active_downloads: bool,
    /// The download choices beside the chapter sort, and when they last closed
    dl_menu: bool,
    dl_closed: Option<std::time::Instant>,
    /// How far each tracker icon's colour has filled, for the ones that have been hovered
    link_fills: std::collections::HashMap<i64, Fill>,
    track_prompt: Option<f32>,
    two_pane_seen: bool,
    _subs: Vec<Subscription>,
}

impl EventEmitter<MangaEvent> for MangaView {}

impl MangaView {
    pub fn new(
        source: Source,
        cache: Entity<ImageCache>,
        store: Entity<Store>,
        manga: Value,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(source, cache, store, manga, None, cx)
    }

    /// A series shown from its downloads alone: no network, and only these chapters.
    pub fn local(
        source: Source,
        cache: Entity<ImageCache>,
        store: Entity<Store>,
        manga: Value,
        chapters: Vec<Value>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(source, cache, store, manga, Some(chapters), cx)
    }

    fn build(
        source: Source,
        cache: Entity<ImageCache>,
        store: Entity<Store>,
        manga: Value,
        local: Option<Vec<Value>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let is_local = local.is_some();
        // Saved series show their stored chapters straight away until the update below lands.
        let saved = store
            .read(cx)
            .get(&source.id, manga["url"].as_str().unwrap_or_default())
            .cloned();
        let mut manga = saved.as_ref().map(|s| s.manga.clone()).unwrap_or(manga);
        // It may be saved under an older address
        if let Some(s) = &saved {
            manga["url"] = s.url().into();
        }
        let dl_title = saved
            .as_ref()
            .map(|s| s.download_title().to_string())
            .unwrap_or_else(|| manga["title"].as_str().unwrap_or_default().to_string());
        let search = cx.new(|cx| TextInput::new("Search chapters…", cx));
        let downloads = crate::downloads::get(cx);
        let (dl_completed_gen, had_active_downloads) = {
            let dl = downloads.read(cx);
            (dl.completed_gen, dl.touches_series(&source.id, &dl_title))
        };
        let cat_focus = cx.focus_handle();
        let cat_typed = cx.new(|cx| TextInput::unseen(cat_focus.clone(), cx));
        let subs = vec![
            cx.observe(&cat_typed, Self::on_cat_typed),
            cx.on_release(|this, cx| {
                let backdrop = this.backdrop.take().map(|(_, blurred)| blurred);
                let large = this.zoom.take().filter(|z| z.full).map(|z| z.image);
                crate::drop_images(cx, None, backdrop.into_iter().chain(large).collect());
            }),
            cx.observe(&store, |this, _, cx| this.changed(cx)),
            cx.subscribe(&search, |_, _, _: &InputEvent, cx| cx.notify()),
            // The input only emits on Enter, and also notifies when just the cursor moves, so compare the text.
            cx.observe(&search, |this, search, cx| {
                let query = search.read(cx).text.trim().to_lowercase();
                if query != this.query {
                    this.query = query;
                    this.changed(cx);
                }
            }),
            cx.observe(&downloads, |this, downloads, cx| {
                this.on_downloads(downloads, cx)
            }),
        ];
        let hide_komga = store.read(cx).prefs().hide_komga_source_name;
        let status = if is_local {
            String::new()
        } else if !source.installed {
            format!(
                "{} isn't installed. Showing what was saved.",
                crate::sources::visible_name(&source.name, hide_komga)
            )
        } else {
            String::new()
        };
        let downloaded = crate::downloads::downloaded(&source, &dl_title);
        let chapters = local
            .map(Arc::new)
            .or_else(|| saved.as_ref().map(|s| s.chapters.clone()))
            .unwrap_or_default();
        let groups = scanlator_counts(&chapters);
        let desc_blocks = manga["description"]
            .as_str()
            .filter(|t| !t.trim().is_empty())
            .map(crate::rich::parse)
            .unwrap_or_default();
        let folder = is_local
            .then(|| crate::downloads::series_dir(&source, &dl_title))
            .flatten()
            .map(|dir| Folder {
                key: local_key(&dir),
                chapter: earliest_chapter(&chapters),
                dir,
            });
        let mut view = MangaView {
            source,
            cache,
            store,
            covers: Covers::default(),
            backdrop: None,
            folder,
            zoom: None,
            thumb_at: Default::default(),
            manga,
            chapters,
            hidden: if is_local {
                vec![]
            } else {
                saved
                    .as_ref()
                    .map(|s| s.hidden_scanlators.clone())
                    .unwrap_or_default()
            },
            chosen: is_local || saved.as_ref().is_some_and(|s| s.scanlators_chosen),
            tags_open: false,
            desc_open: false,
            desc_moves: 0,
            desc_full: Default::default(),
            local: is_local,
            // NANO_DEMO_MODE=series-menu opens with the scanlator menu shown (for testing).
            menu: crate::demo_mode() == "series-menu",
            menu_closed: None,
            visible: Arc::default(),
            rows: vec![],
            search,
            zoom_seen: 0.,
            list: ListState::new(0, ListAlignment::Top, u(800.)),
            info_scroll: ScrollHandle::new(),
            items: vec![],
            read: vec![],
            partial: vec![],
            bookmarks: Default::default(),
            row_menu: None,
            selecting: false,
            selected: std::collections::BTreeSet::new(),
            cat_menu: false,
            cat_closed: None,
            cat_scroll: ScrollHandle::new(),
            scan_scroll: ScrollHandle::new(),
            cat_focus,
            cat_prev: None,
            cat_typed,
            cat_forget: None,
            downloaded,
            tracking: None,
            edit_info: None,
            cover_menu: None,
            toast: None,
            toast_gen: 0,
            status: status.into(),
            data_gen: 0,
            built: None,
            query: String::new(),
            groups,
            desc_blocks,
            dl_completed_gen,
            had_active_downloads,
            dl_menu: false,
            dl_closed: None,
            link_fills: Default::default(),
            track_prompt: None,
            updating: false,
            failed: false,
            two_pane_seen: false,
            _subs: subs,
        };
        view.update(cx);
        view
    }

    fn update(&mut self, cx: &mut Context<Self>) {
        if self.updating || self.local || !self.source.installed {
            return; // extension's gone, so show what was saved
        }
        let saved = self
            .store
            .read(cx)
            .get(&self.source.id, self.url())
            .map(|s| {
                let mut m = s.manga.clone();
                if let Some(ci) = &s.custom_info {
                    ci.restore_source(&mut m);
                }
                m
            });
        // The saved id may be missing or wrong
        let request = match saved
            .as_ref()
            .and_then(|s| crate::store::with_found_id(s, &self.manga))
        {
            Some(manga) => json!({ "manga": manga, "chapters": [] }),
            None => {
                json!({ "manga": saved.as_ref().unwrap_or(&self.manga), "chapters": &*self.chapters })
            }
        };
        let source = self.source.clone();
        self.updating = true;
        self.failed = false;
        self.status = if self.chapters.is_empty() {
            "loading chapters…".into()
        } else {
            "".into()
        };
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = source.call(cx, "update", request).await;
            let _ = this.update(cx, |this, cx| {
                this.updating = false;
                match result {
                    Ok(v) => {
                        let fresh = v["manga"].clone();
                        this.manga = fresh.clone();
                        this.chapters =
                            Arc::new(v["chapters"].as_array().cloned().unwrap_or_default());
                        let (source, url, site, chapters) = (
                            this.source.id.clone(),
                            this.url().to_string(),
                            v["siteUrl"].as_str(),
                            this.chapters.clone(),
                        );
                        if this.store.update(cx, |s, cx| {
                            s.follow_rename(&source, &url, site, &chapters, cx)
                        }) {
                            this.manga["siteUrl"] = v["siteUrl"].clone();
                        }
                        this.groups = scanlator_counts(&this.chapters);
                        this.save(cx, move |s| s.apply_source_manga(fresh));
                        this.changed(cx);
                        this.status = "".into();
                        if crate::demo().is_some()
                            && !this.chapters.is_empty()
                            && !crate::demo_mode().starts_with("series")
                        {
                            let last = this.chapters.len() - 1;
                            let url = this.chapters[last]["url"].as_str().unwrap_or_default();
                            let page = this
                                .store
                                .read(cx)
                                .get(&this.source.id, this.url())
                                .map_or(0, |s| s.resume_page(url));
                            cx.emit(MangaEvent::Read {
                                chapters: this.chapters.clone(),
                                index: last,
                                page,
                            });
                        }
                    }
                    Err(e) => {
                        this.status = e.into();
                        this.failed = true;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Opens the source's site in the app to sign in, then loads the series again.
    fn open_site(&mut self, cx: &mut Context<Self>) {
        let closed = crate::challenge::browse(cx, &self.source);
        cx.spawn(async move |this, cx| {
            if closed.await.is_ok() {
                let _ = this.update(cx, |this, cx| this.update(cx));
            }
        })
        .detach();
    }

    /// Saves details, chapters and the filter to the series' record. `force` creates the record.
    fn save(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut crate::store::Series)) {
        let (source, manga, chapters, hidden, chosen, local) = (
            self.source.clone(),
            self.manga.clone(),
            self.chapters.clone(),
            self.hidden.clone(),
            self.chosen,
            self.local,
        );
        let effective = self.store.update(cx, |store, cx| {
            if store
                .get(&source.id, manga["url"].as_str().unwrap_or_default())
                .is_some()
            {
                Some(store.update(&source.id, &source.name, &manga, cx, |s| {
                    if let Some(ci) = &s.custom_info {
                        s.manga = manga.clone();
                        ci.apply_to(&mut s.manga);
                    } else {
                        s.manga = manga.clone();
                    }
                    if !local || s.chapters.is_empty() {
                        s.chapters = chapters;
                        s.hidden_scanlators = hidden;
                        s.scanlators_chosen = chosen;
                    }
                    f(s);
                    s.manga.clone()
                }))
            } else {
                None
            }
        });
        if let Some(effective) = effective {
            self.manga = effective;
        }
        self.desc_blocks = self.manga["description"]
            .as_str()
            .filter(|t| !t.trim().is_empty())
            .map(crate::rich::parse)
            .unwrap_or_default();
    }

    fn toggle_library(&mut self, cx: &mut Context<Self>) {
        let (source, manga) = (self.source.clone(), self.manga.clone());
        if self
            .store
            .read(cx)
            .get(&self.source.id, self.url())
            .is_some_and(|s| s.in_library)
        {
            self.save(cx, |_| {});
            let url = self.url().to_string();
            return self.store.update(cx, |store, cx| {
                store.remove_from_library(&[(source.id.clone(), url)], cx)
            });
        }
        self.store.update(cx, |store, cx| {
            store.update(&source.id, &source.name, &manga, cx, |s| {
                s.in_library = true
            })
        });
        self.save(cx, |s| {
            s.in_library = true;
            s.added_at = now_ms();
        });
        let url = self.url().to_string();
        self.store
            .update(cx, |s, cx| s.auto_track(&source.id, &url, cx));
    }

    /// `None` toggles all of them: shows every one, or hides them all if they're already shown.
    fn toggle_scanlator(&mut self, name: Option<String>, cx: &mut Context<Self>) {
        match name {
            None if self.chosen && self.hidden.is_empty() => {
                self.hidden = scanlator_counts(&self.chapters)
                    .into_iter()
                    .map(|(g, _)| g)
                    .collect()
            }
            None => self.hidden.clear(),
            Some(name) => match self.hidden.iter().position(|h| *h == name) {
                Some(i) => _ = self.hidden.remove(i),
                None => self.hidden.push(name),
            },
        }
        self.chosen = true;
        self.save(cx, |_| {});
        self.changed(cx);
    }

    fn title(&self) -> String {
        self.manga["title"].as_str().unwrap_or_default().to_string()
    }

    fn download_title(&self, cx: &App) -> String {
        self.store
            .read(cx)
            .get(&self.source.id, self.url())
            .map(|s| s.download_title().to_string())
            .unwrap_or_else(|| self.title())
    }

    /// Opens the series' page on the source's site in the default browser. The extension builds the link.
    fn open_in_browser(&mut self, cx: &mut Context<Self>) {
        let (source, manga) = (self.source.clone(), self.manga.clone());
        cx.spawn(async move |this, cx| {
            let result = source.call(cx, "mangaUrl", json!({ "manga": manga })).await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(v) if v.as_str().is_some_and(|u| u.starts_with("http")) => {
                    cx.open_url(v.as_str().unwrap_or_default())
                }
                Ok(_) => {
                    this.status = "The source didn't give a link for this series".into();
                    cx.notify();
                }
                Err(e) => {
                    this.status = e.into();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn refresh_downloaded(&mut self, cx: &mut Context<Self>) {
        self.downloaded = crate::downloads::downloaded(&self.source, &self.download_title(cx));
        self.changed(cx);
    }

    fn on_downloads(
        &mut self,
        downloads: Entity<crate::downloads::Downloads>,
        cx: &mut Context<Self>,
    ) {
        let title = self.download_title(cx);
        let (completed_gen, last_completed, touches) = {
            let dl = downloads.read(cx);
            (
                dl.completed_gen,
                dl.last_completed.clone(),
                dl.touches_series(&self.source.id, &title),
            )
        };
        let mut notify = false;
        if completed_gen != self.dl_completed_gen {
            self.dl_completed_gen = completed_gen;
            if let Some((sid, t, ch_name)) = last_completed
                && sid == self.source.id
                && t == title
            {
                self.downloaded.insert(ch_name);
                if self.local {
                    self.data_gen += 1;
                }
                notify = true;
            }
        }
        if touches || self.had_active_downloads {
            self.had_active_downloads = touches;
            notify = true;
        }
        if notify {
            cx.notify();
        }
    }

    /// Something the chapter rows are built from changed.
    fn changed(&mut self, cx: &mut Context<Self>) {
        if let Some(saved) = self.store.read(cx).get(&self.source.id, self.url())
            && saved.manga != self.manga
        {
            self.manga = saved.manga.clone();
            self.desc_blocks = self.manga["description"]
                .as_str()
                .filter(|t| !t.trim().is_empty())
                .map(crate::rich::parse)
                .unwrap_or_default();
        }
        self.data_gen += 1;
        cx.notify();
    }

    fn job(&self, i: usize, cx: &App) -> crate::downloads::Job {
        crate::downloads::Job {
            source: self.source.clone(),
            title: self.download_title(cx),
            manga: self.manga.clone(),
            chapter: self.visible[i].clone(),
        }
    }

    fn is_downloaded(&self, i: usize) -> bool {
        crate::downloads::has_chapter(&self.downloaded, &self.visible[i])
    }

    fn download(&mut self, rows: Vec<usize>, cx: &mut Context<Self>) {
        let jobs = rows.into_iter().map(|i| self.job(i, cx)).collect();
        crate::downloads::get(cx).update(cx, |d, cx| d.enqueue(jobs, cx));
        self.row_menu = None;
        cx.notify();
    }

    fn toggle_selected(&mut self, i: usize, cx: &mut Context<Self>) {
        if !self.selected.remove(&i) {
            self.selected.insert(i);
        }
        cx.notify();
    }

    /// Long-press or the Select button: start selecting with this chapter already chosen.
    fn start_selecting(&mut self, i: usize, cx: &mut Context<Self>) {
        self.selecting = true;
        self.selected.insert(i);
        self.row_menu = None;
        cx.notify();
    }

    fn end_selection(&mut self, cx: &mut Context<Self>) {
        self.selecting = false;
        self.selected.clear();
        cx.notify();
    }

    fn mark_selected(&mut self, read: bool, cx: &mut Context<Self>) {
        let urls: Vec<String> = self.selected.iter().map(|&i| self.url_of(i)).collect();
        self.mark_chapters(urls, read, cx);
        self.end_selection(cx);
    }

    /// Marks chapters read or unread, removing their downloads and updating/prompting trackers as configured.
    fn mark_chapters(&mut self, urls: Vec<String>, read: bool, cx: &mut Context<Self>) {
        self.edit(cx, |s| s.mark(&urls, read));
        if !read {
            self.track_prompt = None;
            return;
        }
        {
            let store = self.store.read(cx);
            for chapter in self.visible.iter() {
                if urls.contains(&chapter["url"].as_str().unwrap_or_default().to_string()) {
                    crate::downloads::remove_after_read(&self.source, &self.manga, chapter, &store);
                }
            }
        }
        let (source_id, url) = (self.source.id.clone(), self.url().to_string());
        let mode = self.store.read(cx).prefs().auto_update_track_on_mark_read;
        match mode {
            crate::store::AutoTrackOnMarkRead::Always => {
                self.track_prompt = None;
                self.store
                    .update(cx, move |s, cx| s.sync_tracks_now(&source_id, &url, cx));
            }
            crate::store::AutoTrackOnMarkRead::Ask => {
                self.track_prompt = self.store.read(cx).needs_track_update(&source_id, &url);
                cx.notify();
            }
            crate::store::AutoTrackOnMarkRead::Never => {
                self.track_prompt = None;
            }
        }
    }

    fn bookmark_selected(&mut self, bookmark: bool, cx: &mut Context<Self>) {
        let urls: Vec<String> = self.selected.iter().map(|&i| self.url_of(i)).collect();
        self.edit(cx, |s| {
            for url in &urls {
                if bookmark {
                    s.bookmarks.insert(url.clone());
                } else {
                    s.bookmarks.remove(url);
                }
            }
        });
        self.end_selection(cx);
    }

    fn download_selected(&mut self, cx: &mut Context<Self>) {
        let rows: Vec<usize> = self
            .selected
            .iter()
            .copied()
            .filter(|&i| !self.is_downloaded(i))
            .collect();
        self.download(rows, cx);
        self.end_selection(cx);
    }

    fn delete_selected_downloads(&mut self, cx: &mut Context<Self>) {
        for &i in &self.selected {
            if self.is_downloaded(i) {
                let job = self.job(i, cx);
                crate::downloads::delete(&job.source, &job.title, &job.chapter);
            }
        }
        self.refresh_downloaded(cx);
        self.end_selection(cx);
    }

    /// Changes the saved record, creating it if needed.
    fn edit(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut crate::store::Series)) {
        let (source, manga) = (self.source.clone(), self.manga.clone());
        self.store.update(cx, |store, cx| {
            store.update(&source.id, &source.name, &manga, cx, |_| {})
        });
        self.save(cx, f);
        self.row_menu = None;
        crate::sync::run(self.store.clone(), cx);
        cx.notify();
    }

    fn open_tracking(&mut self, cx: &mut Context<Self>) {
        let key = (self.source.id.clone(), self.url().to_string());
        let (store, cache, title) = (self.store.clone(), self.cache.clone(), self.title());
        let view = cx.new(|cx| crate::tracking::Tracking::new(store, cache, key, title, cx));
        self._subs.push(
            cx.subscribe(&view, |this, _, _: &crate::tracking::Close, cx| {
                this.tracking = None;
                cx.notify();
            }),
        );
        self.tracking = Some(view);
        cx.notify();
    }

    fn open_edit_info(&mut self, cx: &mut Context<Self>) {
        let (source, cache, store, manga) = (
            self.source.clone(),
            self.cache.clone(),
            self.store.clone(),
            self.manga.clone(),
        );
        let view = cx.new(|cx| crate::edit_info::EditInfo::new(source, cache, store, manga, cx));
        self._subs.push(
            cx.subscribe(&view, |this, _, _: &crate::edit_info::Close, cx| {
                this.edit_info = None;
                this.covers.reset();
                cx.notify();
            }),
        );
        self.edit_info = Some(view);
        cx.notify();
    }

    fn show_toast(&mut self, msg: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.toast = Some(msg.into());
        self.toast_gen = self.toast_gen.wrapping_add(1);
        let stamp = self.toast_gen;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(3))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.toast_gen == stamp {
                    this.toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn save_cover(&mut self, cx: &mut Context<Self>) {
        self.cover_menu = None;
        cx.notify();
        let Some(url) = crate::covers::cover_url_for(&self.source.id, &self.manga) else {
            self.show_toast("This series has no cover image", cx);
            return;
        };
        let (folder_per_manga, export_dir) = {
            let p = self.store.read(cx).prefs();
            (p.folder_per_manga, p.export_dir.clone())
        };
        let series_title = {
            let raw = self.title();
            if raw.trim().is_empty() {
                "Series".to_string()
            } else {
                raw
            }
        };
        let base_dir = crate::store::resolve_export_dir(&export_dir);
        let dir = crate::reader::export_target_dir(&base_dir, &series_title, folder_per_manga);
        let source = self.source.clone();
        cx.spawn(async move |this, cx| {
            let result = match crate::covers::load_cover_bytes(&source, cx, &url).await {
                Ok(bytes) => {
                    cx.background_executor()
                        .spawn(async move {
                            std::fs::create_dir_all(&dir)
                                .map_err(|e| format!("Save cover failed: {e}"))?;
                            let ext = crate::reader::image_ext(&bytes);
                            let filename = crate::reader::cover_export_filename(&series_title, ext);
                            let path = crate::reader::unique_export_path(&dir, &filename);
                            std::fs::write(&path, &bytes)
                                .map_err(|e| format!("Save cover failed: {e}"))?;
                            Ok::<String, String>(path.display().to_string())
                        })
                        .await
                }
                Err(e) => Err(format!("Save cover failed: {e}")),
            };
            let _ = this.update(cx, |this, cx| {
                let msg = match result {
                    Ok(path) => format!("Saved cover to {path}"),
                    Err(e) => e,
                };
                this.show_toast(msg, cx);
            });
        })
        .detach();
    }

    fn cover_menu(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let at = self.cover_menu?;
        let menu = div()
            .id("cover-actions")
            .occlude()
            .w(u(185.))
            .p(u(5.))
            .rounded(u(10.))
            .border_1()
            .border_color(rgb(crate::theme().outline))
            .bg(rgb(crate::theme().surface_container_high))
            .shadow_lg()
            .child(
                div()
                    .id("save-cover")
                    .px(u(12.))
                    .py(u(7.))
                    .rounded(u(6.))
                    .text_size(u(13.))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(crate::theme().surface_container_highest)))
                    .child("Save cover")
                    .on_click(cx.listener(|this, _, _, cx| this.save_cover(cx))),
            )
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.cover_menu = None;
                cx.notify();
            }));
        Some(
            gpui::deferred(
                gpui::anchored()
                    .position(at)
                    .snap_to_window_with_margin(u(8.))
                    .child(menu),
            )
            .with_priority(5)
            .into_any_element(),
        )
    }

    pub fn close_overlay(&mut self, cx: &mut Context<Self>) -> bool {
        if self.cover_menu.take().is_some() {
            cx.notify();
            return true;
        }
        if self.zoom.is_some() {
            self.close_cover(cx);
            return true;
        }
        if self.edit_info.take().is_some() {
            cx.notify();
            return true;
        }
        if self.tracking.take().is_some() {
            cx.notify();
            return true;
        }
        if self.dl_menu {
            self.dl_menu = false;
            cx.notify();
            return true;
        }
        if self.menu {
            self.menu = false;
            cx.notify();
            return true;
        }
        if self.row_menu.take().is_some() {
            cx.notify();
            return true;
        }
        false
    }

    fn url_of(&self, i: usize) -> String {
        self.visible[i]["url"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    }

    fn open_cats(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cat_menu = true;
        self.cat_prev = window.focused(cx);
        self.cat_typed.update(cx, |t, cx| t.clear(cx));
        self.cat_scroll.set_offset(Point::default());
        window.focus(&self.cat_focus, cx);
        cx.notify();
    }

    fn close_cats(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.cat_menu {
            return;
        }
        self.cat_menu = false;
        match self.cat_prev.take() {
            Some(prev) => window.focus(&prev, cx),
            None => window.blur(cx),
        }
        cx.notify();
    }

    fn on_cat_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let erase = k.key == "backspace"
            && !(k.modifiers.platform || k.modifiers.control || k.modifiers.alt);
        if erase || self.cat_typed.read(cx).is_composing() {
            self.cat_typed.update(cx, |t, cx| t.on_key(ev, window, cx));
        } else if k.key == "escape" {
            self.close_cats(window, cx);
            cx.stop_propagation();
        }
    }

    /// Scrolls to the category being typed
    fn on_cat_typed(&mut self, typed: Entity<TextInput>, cx: &mut Context<Self>) {
        let needle = typed.read(cx).text.to_lowercase();
        self.cat_forget = None;
        cx.notify();
        if needle.is_empty() {
            return;
        }
        let at = if "default".starts_with(&needle) {
            Some(0)
        } else {
            self.store
                .read(cx)
                .categories()
                .iter()
                .position(|c| c.name.to_lowercase().starts_with(&needle))
                .map(|i| i + 1)
        };
        if let Some(i) = at {
            self.cat_scroll.scroll_to_top_of_item(i);
        }
        self.cat_forget = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(1500))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.cat_typed.update(cx, |t, cx| t.clear(cx));
                this.cat_forget = None;
            });
        }));
    }

    /// An icon per tracker, opening the linked entry, or else a search for the title
    fn tracker_links(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tracks = self
            .store
            .read(cx)
            .get(&self.source.id, self.url())
            .map(|s| s.tracks.clone())
            .unwrap_or_default();
        let title = self.title();
        div()
            .w_full()
            .flex()
            .justify_center()
            .gap(u(18.))
            .children(crate::track::TRACKERS.map(|tracker| {
                // Synced entries can come from elsewhere, so only web addresses are opened
                let entry = tracks
                    .iter()
                    .find(|t| {
                        t.tracker == tracker
                            && (t.url.starts_with("https://") || t.url.starts_with("http://"))
                    })
                    .map(|t| t.url.clone());
                let linked = entry.is_some();
                let url = entry.unwrap_or_else(|| crate::track::search_url(tracker, &title));
                let tip = format!(
                    "{} {}",
                    if linked { "Open on" } else { "Search" },
                    crate::track::name(tracker)
                );
                let (plain, colour) = crate::track::icons(tracker);
                let fill = self.link_fills.get(&tracker).copied();
                let layer = div().absolute().top_0().left_0().size_full();
                let colour = match fill {
                    None => layer.into_any_element(),
                    Some(f) if f.since.elapsed() >= FILL => layer
                        .when(f.over, |d| d.child(ink(colour, 1.)))
                        .into_any_element(),
                    Some(f) => layer
                        .with_animation(
                            ("tracker-fill", tracker as usize * 100_000 + f.moves),
                            gpui::Animation::new(FILL).with_easing(gpui::ease_in_out),
                            move |d, t| d.child(ink(colour, f.from + (f.target() - f.from) * t)),
                        )
                        .into_any_element(),
                };
                div()
                    .id(("tracker-link", tracker as usize))
                    .relative()
                    .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                        let last = this.link_fills.get(&tracker).copied();
                        let next = Fill {
                            over: *over,
                            moves: last.map_or(0, |f| f.moves + 1),
                            from: last.map_or(0., |f| f.now()),
                            since: std::time::Instant::now(),
                        };
                        this.link_fills.insert(tracker, next);
                        cx.notify();
                    }))
                    .flex_none()
                    .size(u(28.))
                    .rounded(u(8.))
                    .bg(rgb(crate::theme().tracker_muted))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .child(if plain.ends_with(".svg") {
                        gpui::svg()
                            .path(plain)
                            .size(u(24.))
                            .text_color(rgb(crate::theme().background))
                            .into_any_element()
                    } else {
                        img(plain).size(u(28.)).rounded(u(8.)).into_any_element()
                    })
                    .child(colour)
                    .when(linked, |d| {
                        d.child(
                            div()
                                .absolute()
                                .bottom(u(-3.))
                                .right(u(-3.))
                                .size(u(10.))
                                .rounded(u(5.))
                                .border_2()
                                .border_color(rgb(crate::theme().surface_container))
                                .bg(rgb(crate::theme().primary)),
                        )
                    })
                    .tooltip(move |_, cx| cx.new(|_| crate::Tip(tip.clone().into())).into())
                    .on_click(move |_, _, cx| cx.open_url(&url))
            }))
    }

    fn custom_links(&self, cx: &App) -> Option<AnyElement> {
        let links = self
            .store
            .read(cx)
            .get(&self.source.id, self.url())
            .and_then(|s| s.custom_info.as_ref())
            .map(|c| c.links.clone())
            .unwrap_or_default();
        if links.is_empty() {
            return None;
        }
        Some(
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .justify_center()
                .gap(u(8.))
                .children(links.into_iter().enumerate().map(|(ix, link)| {
                    let url = link.url.clone();
                    let tip = link.url.clone();
                    div()
                        .id(("custom-link", ix))
                        .px(u(11.))
                        .py(u(5.))
                        .rounded(u(14.))
                        .border_1()
                        .border_color(rgb(crate::theme().outline))
                        .bg(rgb(crate::theme().surface_container_high))
                        .text_size(u(12.))
                        .text_color(rgb(crate::theme().primary_text))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(crate::theme().surface_container_highest)))
                        .child(format!("{} ↗", link.label))
                        .tooltip(move |_, cx| cx.new(|_| crate::Tip(tip.clone().into())).into())
                        .on_click(move |_, _, cx| cx.open_url(&url))
                }))
                .into_any_element(),
        )
    }

    fn categories_button(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let all = self.store.read(cx).categories();
        let mine = self
            .store
            .read(cx)
            .get(&self.source.id, self.url())
            .map(|s| s.categories.clone())
            .unwrap_or_default();
        let names: Vec<String> = all
            .iter()
            .filter(|c| mine.contains(&c.order))
            .map(|c| c.name.clone())
            .collect();
        let label = match names.len() {
            0 => "Default".to_string(),
            1 => names[0].clone(),
            n => format!("{} + {}", names[0], n - 1),
        };
        let button =
            pill("categories", label, false).on_click(cx.listener(|this, _, window, cx| {
                let just_closed = this
                    .cat_closed
                    .is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(300));
                if !this.cat_menu && !just_closed {
                    this.open_cats(window, cx);
                } else {
                    this.close_cats(window, cx);
                }
            }));
        let default_on = mine.is_empty();
        let default_row = div()
            .id("category-default")
            .px(u(12.))
            .py(u(8.))
            .flex()
            .items_center()
            .gap(u(10.))
            .rounded(u(6.))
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
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(u(13.))
                    .child("Default"),
            )
            .on_click(cx.listener(|this, _, _, cx| this.edit(cx, |s| s.categories.clear())))
            .into_any_element();
        let empty = all.is_empty();
        let rows = std::iter::once(default_row).chain(all.into_iter().map(|c| {
            let on = mine.contains(&c.order);
            let order = c.order;
            div()
                .id(("category", order as usize))
                .px(u(12.))
                .py(u(8.))
                .flex()
                .items_center()
                .gap(u(10.))
                .rounded(u(6.))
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
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(u(13.))
                        .child(c.name),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.edit(cx, |s| {
                        if let Some(i) = s.categories.iter().position(|o| *o == order) {
                            s.categories.remove(i);
                        } else {
                            s.categories.push(order);
                        }
                    })
                }))
                .into_any_element()
        }));
        let bar = crate::scrollbar::vertical(
            "manga-cat-menu",
            crate::scrollbar::ScrollTarget::Handle(self.cat_scroll.clone()),
            px(0.),
        );
        let panel = div()
            .id("categories-menu")
            .relative()
            .track_focus(&self.cat_focus)
            .on_key_down(cx.listener(Self::on_cat_key))
            .occlude()
            .w(u(240.))
            .rounded(u(10.))
            .border_1()
            .border_color(rgb(crate::theme().outline))
            .bg(rgb(crate::theme().surface_container_high))
            .shadow_lg()
            .child(ime_hook(self.cat_typed.clone()))
            .child(
                div()
                    .id("categories-scroll")
                    .track_scroll(&self.cat_scroll)
                    .max_h(u(360.))
                    .overflow_y_scroll()
                    .p(u(5.))
                    .children(rows)
                    .when(empty, |d| {
                        d.child(
                            div()
                                .px(u(12.))
                                .py(u(8.))
                                .text_size(u(12.))
                                .text_color(rgb(crate::theme().on_surface_faint))
                                .child("Add more categories in Settings."),
                        )
                    }),
            )
            .child(bar)
            .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                this.cat_closed = Some(std::time::Instant::now());
                this.close_cats(window, cx);
            }));
        div()
            .relative()
            .max_w_full()
            .child(button)
            .when(self.cat_menu, |d| {
                d.child(gpui::deferred(panel.absolute().top(u(50.)).left_0()).with_priority(2))
            })
            .into_any_element()
    }

    /// Chapters that aren't on disk or in the queue, oldest first so they finish in reading order
    fn not_downloaded(&self, unread_only: bool, cx: &App) -> Vec<usize> {
        let states = &crate::downloads::get(cx).read(cx).states;
        (0..self.visible.len())
            .rev()
            .filter(|&i| {
                !(unread_only && self.read.get(i).copied().unwrap_or(false))
                    && !self.is_downloaded(i)
                    && !states.contains_key(self.visible[i]["url"].as_str().unwrap_or_default())
            })
            .collect()
    }

    fn download_menu(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let button = div()
            .id("download-chapters")
            .size(u(40.))
            .rounded(u(20.))
            .border_1()
            .border_color(rgb(crate::theme().outline))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|s| s.bg(rgb(crate::theme().surface_container_high)))
            .child(
                gpui::svg()
                    .path("icons/download.svg")
                    .size(u(15.))
                    .text_color(rgb(crate::theme().on_surface)),
            )
            .tooltip(|_, cx| cx.new(|_| crate::Tip("Download".into())).into())
            .on_click(cx.listener(|this, _, _, cx| {
                let just_closed = this
                    .dl_closed
                    .is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(300));
                this.dl_menu = !this.dl_menu && !just_closed;
                cx.notify();
            }));
        let panel = self.dl_menu.then(|| {
            let choices: Vec<AnyElement> = [
                ("download-unread", "Download unread", true),
                ("download-all", "Download all", false),
            ]
            .into_iter()
            .filter_map(|(id, label, unread_only)| {
                let count = self.not_downloaded(unread_only, cx).len();
                (count > 0).then(|| {
                    div()
                        .id(id)
                        .px(u(12.))
                        .py(u(7.))
                        .flex()
                        .justify_between()
                        .gap(u(12.))
                        .rounded(u(6.))
                        .text_size(u(13.))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(crate::theme().surface_container_highest)))
                        .child(label)
                        .child(
                            mono(div())
                                .text_color(rgb(crate::theme().on_surface_faint))
                                .child(count.to_string()),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.dl_menu = false;
                            let rows = this.not_downloaded(unread_only, cx);
                            this.download(rows, cx)
                        }))
                        .into_any_element()
                })
            })
            .collect();
            let nothing = choices.is_empty();
            let own = {
                let store = self.store.read(cx);
                store
                    .get(&self.source.id, self.url())
                    .filter(|s| s.in_library)
                    .map(|s| (s.auto_download, store.prefs().auto_downloads(&s.categories)))
            };
            let auto = own.map(|(own, follows)| {
                let options = [
                    ("auto-follow", "Follow Settings", None),
                    ("auto-always", "Always download", Some(true)),
                    ("auto-never", "Never download", Some(false)),
                ]
                .map(|(id, label, value)| {
                    let on = own == value;
                    div()
                        .id(id)
                        .px(u(12.))
                        .py(u(7.))
                        .flex()
                        .justify_between()
                        .gap(u(12.))
                        .rounded(u(6.))
                        .text_size(u(13.))
                        .cursor_pointer()
                        .when(on, |d| {
                            d.bg(rgb(crate::theme().surface_container_highest))
                                .text_color(rgb(crate::theme().primary_text))
                        })
                        .hover(|s| s.bg(rgb(crate::theme().surface_container_highest)))
                        .child(label)
                        .when(value.is_none(), |d| {
                            d.child(
                                mono(div())
                                    .text_color(rgb(crate::theme().on_surface_faint))
                                    .child(if follows { "on" } else { "off" }),
                            )
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let (source, url) = (this.source.id.clone(), this.url().to_string());
                            this.store
                                .update(cx, |s, cx| s.set_auto_download(&source, &url, value, cx));
                            cx.notify();
                        }))
                });
                div()
                    .flex()
                    .flex_col()
                    .gap(u(2.))
                    .child(div().h(px(1.)).my(u(5.)).bg(rgb(crate::theme().outline)))
                    .child(
                        div()
                            .px(u(12.))
                            .pt(u(3.))
                            .pb(u(2.))
                            .text_size(u(12.))
                            .text_color(rgb(crate::theme().on_surface_variant))
                            .child("When a new chapter comes out"),
                    )
                    .children(options)
            });
            let panel = div()
                .id("download-choices")
                .occlude()
                .w(u(240.))
                .p(u(5.))
                .rounded(u(10.))
                .border_1()
                .border_color(rgb(crate::theme().outline))
                .bg(rgb(crate::theme().surface_container_high))
                .shadow_lg()
                .children(choices)
                .when(nothing, |d| {
                    d.child(
                        div()
                            .px(u(12.))
                            .py(u(7.))
                            .text_size(u(13.))
                            .text_color(rgb(crate::theme().on_surface_variant))
                            .child("Nothing left to download"),
                    )
                })
                .children(auto)
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.dl_menu = false;
                    this.dl_closed = Some(std::time::Instant::now());
                    cx.notify();
                }));
            below_button(panel, 1)
        });
        div()
            .flex_none()
            .relative()
            .child(button)
            .children(panel)
            .into_any_element()
    }

    fn download_badge(&self, i: usize, cx: &App) -> Option<AnyElement> {
        use crate::downloads::State;
        let state = crate::downloads::get(cx)
            .read(cx)
            .states
            .get(&self.url_of(i))
            .cloned();
        let text = |t: String, color: u32| {
            mono(div())
                .flex_none()
                .text_size(u(11.))
                .text_color(rgb(color))
                .child(t)
                .into_any_element()
        };
        match state {
            Some(State::Running(done, total)) => {
                Some(text(format!("{done}/{total}"), crate::theme().primary_text))
            }
            Some(State::Queued) => Some(text("queued".into(), crate::theme().on_surface_faint)),
            Some(State::Failed(_)) => Some(text("failed".into(), crate::theme().primary_text)),
            None if self.is_downloaded(i) => Some(
                gpui::svg()
                    .path("icons/downloaded.svg")
                    .flex_none()
                    .size(u(13.))
                    .text_color(rgb(crate::theme().on_surface_faint))
                    .into_any_element(),
            ),
            None => None,
        }
    }

    fn row_menu(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (i, at) = self.row_menu?;
        let read = self.read.get(i).copied().unwrap_or(false);
        let has_partial = self
            .partial
            .get(i)
            .copied()
            .flatten()
            .is_some_and(|p| p.partial());
        let bookmarked = self.bookmarks.contains(&self.url_of(i));
        let older = self.visible.len().saturating_sub(i + 1);
        let older_unread =
            (i + 1..self.visible.len()).any(|j| !self.read.get(j).copied().unwrap_or(false));
        let older_read = (i + 1..self.visible.len()).any(|j| {
            self.read.get(j).copied().unwrap_or(false)
                || self
                    .partial
                    .get(j)
                    .copied()
                    .flatten()
                    .is_some_and(|p| p.partial())
        });
        let item = |id: &'static str, label: String| {
            div()
                .id(id)
                .px(u(12.))
                .py(u(7.))
                .rounded(u(6.))
                .text_size(u(13.))
                .cursor_pointer()
                .hover(|s| s.bg(rgb(crate::theme().surface_container_highest)))
                .child(label)
        };
        let menu =
            div()
                .id("chapter-actions")
                .occlude()
                .w(u(250.))
                .p(u(5.))
                .rounded(u(10.))
                .border_1()
                .border_color(rgb(crate::theme().outline))
                .bg(rgb(crate::theme().surface_container_high))
                .shadow_lg()
                .when(!read, |d| {
                    d.child(
                        item("mark-read", "Mark as read".into()).on_click(cx.listener(
                            move |this, _, _, cx| {
                                let url = this.url_of(i);
                                this.mark_chapters(vec![url], true, cx);
                            },
                        )),
                    )
                })
                .when(read || has_partial, |d| {
                    d.child(
                        item("mark-unread", "Mark as unread".into()).on_click(cx.listener(
                            move |this, _, _, cx| {
                                let url = this.url_of(i);
                                this.mark_chapters(vec![url], false, cx);
                            },
                        )),
                    )
                })
                .when(older > 0 && older_unread, |d| {
                    d.child(
                        item(
                            "mark-older-read",
                            format!("Mark the {older} before it as read"),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let urls: Vec<String> = (i + 1..this.visible.len())
                                .map(|j| this.url_of(j))
                                .collect();
                            this.mark_chapters(urls, true, cx);
                        })),
                    )
                })
                .when(older > 0 && older_read, |d| {
                    d.child(
                        item(
                            "mark-older-unread",
                            format!("Mark the {older} before it as unread"),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let urls: Vec<String> = (i + 1..this.visible.len())
                                .map(|j| this.url_of(j))
                                .collect();
                            this.mark_chapters(urls, false, cx);
                        })),
                    )
                })
                .child(
                    item(
                        "bookmark",
                        if bookmarked {
                            "Remove bookmark".into()
                        } else {
                            "Bookmark".into()
                        },
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let url = this.url_of(i);
                        this.edit(cx, |s| s.toggle_bookmark(&url));
                    })),
                )
                .map(|d| {
                    let url = self.url_of(i);
                    if crate::downloads::get(cx).read(cx).states.contains_key(&url) {
                        d.child(item("cancel-download", "Cancel download".into()).on_click(
                            cx.listener(move |this, _, _, cx| {
                                let url = this.url_of(i);
                                crate::downloads::get(cx).update(cx, |d, cx| d.cancel(&url, cx));
                                this.row_menu = None;
                            }),
                        ))
                    } else if self.is_downloaded(i) {
                        d.child(item("delete-download", "Delete download".into()).on_click(
                            cx.listener(move |this, _, _, cx| {
                                let job = this.job(i, cx);
                                crate::downloads::delete(&job.source, &job.title, &job.chapter);
                                this.row_menu = None;
                                this.refresh_downloaded(cx);
                            }),
                        ))
                    } else if self.source.installed && self.source.id != crate::local::ID {
                        d.child(item("download", "Download".into()).on_click(
                            cx.listener(move |this, _, _, cx| this.download(vec![i], cx)),
                        ))
                    } else {
                        d
                    }
                })
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.row_menu = None;
                    cx.notify();
                }));
        Some(
            gpui::deferred(
                gpui::anchored()
                    .position(at)
                    .snap_to_window_with_margin(u(8.))
                    .child(menu),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }

    fn read(&mut self, index: usize, page: usize, cx: &mut Context<Self>) {
        let url = self
            .visible
            .get(index)
            .and_then(|c| c["url"].as_str())
            .unwrap_or_default()
            .to_string();
        let page = if page > 0 {
            page
        } else {
            self.store
                .read(cx)
                .get(&self.source.id, self.url())
                .map_or(0, |s| s.resume_page(&url))
        };
        if !self.store.read(cx).prefs().skip_filtered
            && let Some(full_ix) = self
                .chapters
                .iter()
                .position(|c| c["url"].as_str().unwrap_or_default() == url)
        {
            cx.emit(MangaEvent::Read {
                chapters: self.chapters.clone(),
                index: full_ix,
                page,
            });
            return;
        }
        cx.emit(MangaEvent::Read {
            chapters: self.visible.clone(),
            index,
            page,
        });
    }

    fn url(&self) -> &str {
        self.manga["url"].as_str().unwrap_or_default()
    }

    fn text(&self, key: &str) -> Option<SharedString> {
        self.manga[key]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string().into())
    }

    fn item(&mut self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        match self.items.get(ix).copied() {
            Some(Item::Hero) => self.hero(crate::theme().background, cx),
            Some(Item::Bar) => self.bar(false, cx),
            Some(Item::Header) => div()
                .w_full()
                .px(u(crate::panel_pad()))
                .pt(u(14.))
                .child(
                    mono(div())
                        .w_full()
                        .text_size(u(11.))
                        .text_color(rgb(crate::theme().on_surface_faint))
                        .flex()
                        .py_2()
                        .px(u(4.))
                        .gap_3()
                        .border_b_1()
                        .border_color(rgb(crate::theme().outline))
                        .child(div().flex_1().child("CHAPTER"))
                        .child(div().w(u(DATE_W)).child("DATE"))
                        .child(div().w(u(24.))),
                )
                .into_any_element(),
            Some(Item::Row(r)) => {
                let i = self.rows[r];
                let ch = &self.visible[i];
                let name: SharedString =
                    ch["name"].as_str().unwrap_or("Chapter").to_string().into();
                let date = ch["dateUpload"]
                    .as_i64()
                    .filter(|ms| *ms > 0)
                    .map(ymd)
                    .unwrap_or_default();
                let group = ch["scanlator"].as_str().unwrap_or("").to_string();
                let read = self.read.get(i).copied().unwrap_or(false);
                let partial = self
                    .partial
                    .get(i)
                    .copied()
                    .flatten()
                    .filter(|p| !read && p.partial());
                let bookmarked = ch["url"]
                    .as_str()
                    .is_some_and(|u| self.bookmarks.contains(u));
                let open = self.row_menu.is_some_and(|(m, _)| m == i);
                let selecting = self.selecting;
                let sel = self.selected.contains(&i);
                div()
                    .w_full()
                    .px(u(crate::panel_pad()))
                    .child(
                        div()
                            .id(("chapter", i))
                            .relative()
                            .group("chapter-row")
                            .when(open, |d| d.bg(rgb(crate::theme().surface_container_high)))
                            .w_full()
                            .flex()
                            .items_center()
                            .py(u(9.))
                            .px(u(4.))
                            .border_b_1()
                            .border_color(rgb(crate::theme().outline_variant))
                            .hover(|s| s.bg(rgb(crate::theme().surface_container_high)))
                            .cursor_pointer()
                            .gap_3()
                            .when(selecting, |d| {
                                d.child(
                                    div()
                                        .flex_none()
                                        .size(u(20.))
                                        .rounded(u(5.))
                                        .border_1()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .when(sel, |b| {
                                            b.bg(rgb(crate::theme().primary))
                                                .border_color(rgb(crate::theme().primary))
                                                .child(crate::check(14., crate::theme().background))
                                        })
                                        .when(!sel, |b| {
                                            b.border_color(rgb(crate::theme().outline))
                                        }),
                                )
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(u(6.))
                                            .when(bookmarked, |d| {
                                                d.child(
                                                    gpui::svg()
                                                        .path("icons/bookmark.svg")
                                                        .flex_none()
                                                        .size(u(12.))
                                                        .text_color(rgb(crate::theme().primary)),
                                                )
                                            })
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .truncate()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(rgb(if read {
                                                        crate::theme().on_surface_faint
                                                    } else {
                                                        crate::theme().on_surface
                                                    }))
                                                    .child(name),
                                            ),
                                    )
                                    .when(!group.is_empty(), |d| {
                                        d.child(
                                            div()
                                                .truncate()
                                                .text_size(u(12.))
                                                .text_color(rgb(crate::theme().on_surface_faint))
                                                .child(group),
                                        )
                                    })
                                    .when_some(partial, |d, p| {
                                        let pct =
                                            ((p.fraction() * 100.).round() as usize).clamp(1, 99);
                                        d.child(
                                            mono(div())
                                                .mt(u(2.))
                                                .text_size(u(11.))
                                                .text_color(rgb(crate::theme().on_surface_faint))
                                                .flex()
                                                .items_center()
                                                .gap(u(4.))
                                                .child(format!(
                                                    "Page {} of {} ·",
                                                    p.page + 1,
                                                    p.pages
                                                ))
                                                .child(
                                                    div()
                                                        .text_color(
                                                            rgb(crate::theme().primary_text),
                                                        )
                                                        .child(format!("{pct}%")),
                                                ),
                                        )
                                    }),
                            )
                            .when(!selecting, |d| d.children(self.download_badge(i, cx)))
                            .child(
                                mono(div())
                                    .flex_none()
                                    .w(u(DATE_W))
                                    .text_color(rgb(if read {
                                        crate::theme().on_surface_faint
                                    } else {
                                        crate::theme().on_surface_variant
                                    }))
                                    .child(date),
                            )
                            .when(!selecting, |d| {
                                let touch = crate::density().is_touch();
                                d.child(
                                    div()
                                        .id(("more", i))
                                        .flex_none()
                                        .when(touch, |d| d.size(u(36.)).rounded_full())
                                        .when(!touch, |d| d.w(u(24.)).h(u(24.)).rounded(u(6.)))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_color(rgb(crate::theme().on_surface_variant))
                                        .invisible()
                                        .when(open, |d| d.visible())
                                        .group_hover("chapter-row", |s| s.visible())
                                        .hover(|s| {
                                            s.bg(rgb(crate::theme().surface_container_highest))
                                                .text_color(rgb(crate::theme().on_surface))
                                        })
                                        .child("⋯")
                                        .on_click(cx.listener(
                                            move |this, ev: &gpui::ClickEvent, _, cx| {
                                                cx.stop_propagation();
                                                this.row_menu =
                                                    if this.row_menu.is_some_and(|(m, _)| m == i) {
                                                        None
                                                    } else {
                                                        Some((i, ev.position()))
                                                    };
                                                cx.notify();
                                            },
                                        )),
                                )
                            })
                            .on_mouse_down(
                                gpui::MouseButton::Right,
                                cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                                    if this.selecting {
                                        this.toggle_selected(i, cx);
                                    } else {
                                        this.row_menu = Some((i, ev.position));
                                        cx.notify();
                                    }
                                }),
                            )
                            .child(crate::long_press_target(cx.listener(
                                move |this, _ev: &gpui::LongPressEvent, _, cx| {
                                    if this.selecting {
                                        this.toggle_selected(i, cx);
                                    } else {
                                        this.start_selecting(i, cx);
                                    }
                                },
                            )))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.selecting {
                                    this.toggle_selected(i, cx);
                                } else {
                                    this.read(i, 0, cx);
                                }
                            })),
                    )
                    .into_any_element()
            }
            Some(Item::Empty) => div()
                .px(u(crate::panel_pad()))
                .py_6()
                .text_color(rgb(crate::theme().on_surface_variant))
                .child(if self.status.is_empty() {
                    "No chapters match."
                } else {
                    ""
                })
                .into_any_element(),
            None => div().into_any_element(),
        }
    }

    fn bar(&mut self, single_row: bool, cx: &mut Context<Self>) -> AnyElement {
        if self.selecting {
            let n = self.selected.len();
            let small = crate::catalog::small_button;
            let any_unread = self
                .selected
                .iter()
                .any(|&i| !self.read.get(i).copied().unwrap_or(false));
            let any_read = self.selected.iter().any(|&i| {
                self.read.get(i).copied().unwrap_or(false)
                    || self.partial.get(i).copied().flatten().is_some()
            });
            let any_downloaded = self.selected.iter().any(|&i| self.is_downloaded(i));
            let any_unbookmarked = self
                .selected
                .iter()
                .any(|&i| !self.bookmarks.contains(&self.url_of(i)));
            let can_download = self.source.installed
                && self.source.id != crate::local::ID
                && self.selected.iter().any(|&i| !self.is_downloaded(i));
            let mut buttons: Vec<AnyElement> = vec![
                small("sel-all", "All", false)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.selected = this.rows.iter().copied().collect();
                        cx.notify();
                    }))
                    .into_any_element(),
                small("sel-none", "None", false)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.selected.clear();
                        cx.notify();
                    }))
                    .into_any_element(),
                small("sel-invert", "Invert", false)
                    .on_click(cx.listener(|this, _, _, cx| {
                        for &i in &this.rows {
                            if !this.selected.remove(&i) {
                                this.selected.insert(i);
                            }
                        }
                        cx.notify();
                    }))
                    .into_any_element(),
            ];
            if any_unread {
                buttons.push(
                    small("sel-read", "Mark read", false)
                        .on_click(cx.listener(|this, _, _, cx| this.mark_selected(true, cx)))
                        .into_any_element(),
                );
            }
            if any_read {
                buttons.push(
                    small("sel-unread", "Mark unread", false)
                        .on_click(cx.listener(|this, _, _, cx| this.mark_selected(false, cx)))
                        .into_any_element(),
                );
            }
            if self.selected.len() == 1 {
                let i = *self.selected.iter().next().unwrap();
                let older = self.visible.len().saturating_sub(i + 1);
                let older_unread = (i + 1..self.visible.len())
                    .any(|j| !self.read.get(j).copied().unwrap_or(false));
                let older_read = (i + 1..self.visible.len()).any(|j| {
                    self.read.get(j).copied().unwrap_or(false)
                        || self
                            .partial
                            .get(j)
                            .copied()
                            .flatten()
                            .is_some_and(|p| p.partial())
                });
                if older > 0 && older_unread {
                    buttons.push(
                        small("sel-prev-read", "Mark previous as read", false)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let urls: Vec<String> = (i + 1..this.visible.len())
                                    .map(|j| this.url_of(j))
                                    .collect();
                                this.mark_chapters(urls, true, cx);
                                this.end_selection(cx);
                            }))
                            .into_any_element(),
                    );
                }
                if older > 0 && older_read {
                    buttons.push(
                        small("sel-prev-unread", "Mark previous as unread", false)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let urls: Vec<String> = (i + 1..this.visible.len())
                                    .map(|j| this.url_of(j))
                                    .collect();
                                this.mark_chapters(urls, false, cx);
                                this.end_selection(cx);
                            }))
                            .into_any_element(),
                    );
                }
            }
            buttons.push(
                small(
                    "sel-bookmark",
                    if any_unbookmarked {
                        "Bookmark"
                    } else {
                        "Remove bookmark"
                    },
                    false,
                )
                .on_click(
                    cx.listener(move |this, _, _, cx| this.bookmark_selected(any_unbookmarked, cx)),
                )
                .into_any_element(),
            );
            if can_download {
                buttons.push(
                    small("sel-download", "Download", false)
                        .on_click(cx.listener(|this, _, _, cx| this.download_selected(cx)))
                        .into_any_element(),
                );
            }
            if any_downloaded {
                buttons.push(
                    small("sel-delete", "Delete download", false)
                        .on_click(cx.listener(|this, _, _, cx| this.delete_selected_downloads(cx)))
                        .into_any_element(),
                );
            }
            buttons.push(
                small("sel-done", "Done", true)
                    .on_click(cx.listener(|this, _, _, cx| this.end_selection(cx)))
                    .into_any_element(),
            );
            return div()
                .flex_none()
                .w_full()
                .px(u(crate::panel_pad()))
                .when(single_row, |d| {
                    d.pt(u(14.))
                        .pb(u(12.))
                        .border_b_1()
                        .border_color(rgb(crate::theme().outline_variant))
                        .bg(rgb(crate::theme().background))
                })
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(u(6.))
                        .child(
                            div()
                                .flex_none()
                                .text_size(u(13.))
                                .text_color(rgb(crate::theme().on_surface_variant))
                                .child(format!("{n} selected")),
                        )
                        .children(buttons),
                )
                .into_any_element();
        }
        let note = if self.visible.len() == self.chapters.len() {
            format!("{}", self.chapters.len())
        } else {
            format!("{} of {}", self.visible.len(), self.chapters.len())
        };
        let picker = (self.groups.len() > 1).then(|| self.scanlator_menu(&self.groups.clone(), cx));
        let download = (self.source.installed
            && !self.local
            && self.source.id != crate::local::ID
            && !self.visible.is_empty())
        .then(|| self.download_menu(cx));
        let oldest_first = self.store.read(cx).prefs().chapters_oldest_first;
        let select = crate::catalog::small_button("select-chapters", "Select", false).on_click(
            cx.listener(|this, _, _, cx| {
                this.selecting = true;
                this.selected.clear();
                cx.notify();
            }),
        );
        let sort = div()
            .id("sort-chapters")
            .flex_none()
            .h(u(40.))
            .px(u(16.))
            .rounded(u(20.))
            .border_1()
            .border_color(rgb(crate::theme().outline))
            .flex()
            .items_center()
            .whitespace_nowrap()
            .text_size(u(13.))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(crate::theme().surface_container_high)))
            .child(if oldest_first {
                "Oldest first"
            } else {
                "Newest first"
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.store.update(cx, |s, cx| {
                    s.edit_prefs(cx, |p| p.chapters_oldest_first = !oldest_first)
                });
                this.list.remeasure();
            }));
        if single_row {
            div()
                .flex_none()
                .w_full()
                .px(u(crate::panel_pad()))
                .pt(u(18.))
                .pb(u(12.))
                .border_b_1()
                .border_color(rgb(crate::theme().outline_variant))
                .bg(rgb(crate::theme().background))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(u(10.))
                        .child(div().flex_none().child(heading("Chapters", note)))
                        .child(div().flex_1().min_w(u(120.)).child(self.search.clone()))
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(u(8.))
                                .children(picker)
                                .children(download)
                                .child(sort)
                                .child(select),
                        ),
                )
                .into_any_element()
        } else {
            div()
                .w_full()
                .px(u(crate::panel_pad()))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_end()
                                .gap_4()
                                .child(div().flex_1().min_w_0().child(heading("Chapters", note)))
                                .child(
                                    div()
                                        .flex()
                                        .items_end()
                                        .gap(u(8.))
                                        .children(download)
                                        .child(sort)
                                        .child(select),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .gap(u(8.))
                                .child(div().flex_1().min_w_0().child(self.search.clone()))
                                .children(picker),
                        ),
                )
                .into_any_element()
        }
    }

    fn scanlator_menu(&mut self, groups: &[(String, usize)], cx: &mut Context<Self>) -> AnyElement {
        let shown: Vec<&String> = groups
            .iter()
            .map(|(g, _)| g)
            .filter(|g| !self.hidden.contains(g))
            .collect();
        let label = match shown.len() {
            n if self.chosen && n == groups.len() => "All scanlators".to_string(),
            0 => "No scanlators".to_string(),
            1 => shown[0].clone(),
            n => format!("{} + {}", shown[0], n - 1),
        };
        let button = div()
            .id("scanlators")
            .flex_none()
            .h(u(40.))
            .max_w(u(200.))
            .px(u(16.))
            .rounded(u(20.))
            .border_1()
            .border_color(rgb(crate::theme().outline))
            .flex()
            .items_center()
            .gap(u(8.))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(crate::theme().surface_container_high)))
            .child(div().min_w_0().truncate().text_size(u(13.)).child(label))
            .child(
                div()
                    .flex_none()
                    .text_size(u(10.))
                    .text_color(rgb(crate::theme().on_surface_faint))
                    .child("▼"),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                let just_closed = this
                    .menu_closed
                    .is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(300));
                this.menu = !this.menu && !just_closed;
                cx.notify();
            }));
        let row = |id: SharedString, on: bool, name: String, count: Option<usize>| {
            div()
                .id(id)
                .px(u(14.))
                .py(u(8.))
                .flex()
                .items_center()
                .gap(u(10.))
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
                        .text_size(u(11.))
                        .when(on, |d| {
                            d.bg(rgb(crate::theme().primary))
                                .border_color(rgb(crate::theme().primary))
                                .child(crate::check(12., crate::theme().background))
                        })
                        .when(!on, |d| d.border_color(rgb(crate::theme().outline))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(u(13.))
                        .child(name),
                )
                .children(count.map(|n| {
                    mono(div())
                        .text_color(rgb(crate::theme().on_surface_faint))
                        .child(n.to_string())
                }))
        };
        let all = self.chosen && groups.len() == shown.len();
        let mut items = vec![
            row("sc-all".into(), all, "All scanlators".into(), None)
                .on_click(cx.listener(|this, _, _, cx| this.toggle_scanlator(None, cx)))
                .into_any_element(),
        ];
        for (i, (g, n)) in groups.iter().enumerate() {
            let name = g.clone();
            items.push(
                row(
                    format!("sc-{i}").into(),
                    !self.hidden.contains(g),
                    g.clone(),
                    Some(*n),
                )
                .on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.toggle_scanlator(Some(name.clone()), cx)
                    }),
                )
                .into_any_element(),
            );
        }
        let panel = div()
            .id("scanlator-list")
            .track_scroll(&self.scan_scroll)
            .w(u(280.))
            .max_h(u(360.))
            .overflow_y_scroll()
            .py(u(6.))
            .rounded(u(10.))
            .border_1()
            .border_color(rgb(crate::theme().outline))
            .bg(rgb(crate::theme().surface_container_high))
            .shadow_lg()
            .occlude()
            .children(items)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.menu = false;
                this.menu_closed = Some(std::time::Instant::now());
                cx.notify();
            }));
        div()
            .flex_none()
            .relative()
            .child(button)
            .when(self.menu, |d| {
                d.child(below_button(
                    div()
                        .relative()
                        .child(panel)
                        .child(crate::scrollbar::vertical(
                            "manga-scanlator-menu",
                            crate::scrollbar::ScrollTarget::Handle(self.scan_scroll.clone()),
                            px(0.),
                        )),
                    0,
                ))
            })
            .into_any_element()
    }

    fn blurred_cover(
        &mut self,
        cover: Arc<gpui::RenderImage>,
        cx: &mut Context<Self>,
    ) -> Option<Arc<gpui::RenderImage>> {
        if !self
            .backdrop
            .as_ref()
            .is_some_and(|(from, _)| Arc::ptr_eq(from, &cover))
        {
            let blurred = crate::images::blurred(&cover)?;
            if let Some((_, old)) = self.backdrop.replace((cover, blurred)) {
                // Deferred so this window frees it too.
                cx.defer(|cx| crate::drop_images(cx, None, vec![old]));
            }
        }
        self.backdrop.as_ref().map(|(_, blurred)| blurred.clone())
    }

    fn open_cover(&mut self, thumb: Arc<gpui::RenderImage>, cx: &mut Context<Self>) {
        if self.cover_menu.is_some() {
            return;
        }
        let url = crate::covers::cover_url_for(&self.source.id, &self.manga);
        let custom = self
            .store
            .read(cx)
            .get(&self.source.id, self.url())
            .and_then(|s| s.custom_cover.clone());
        cx.spawn(async move |this, cx| {
            let picture = crate::covers::load_full(cx, url.as_deref(), custom).await;
            let _ = this.update(cx, |this, cx| {
                let large = picture.and_then(|p| p.first().cloned());
                let full = large.is_some();
                this.zoom = Some(Zoom {
                    image: large.unwrap_or(thumb),
                    full,
                    closing: false,
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn close_cover(&mut self, cx: &mut Context<Self>) {
        let Some(zoom) = self.zoom.as_mut().filter(|z| !z.closing) else {
            return;
        };
        zoom.closing = true;
        self.cover_menu = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(ZOOM_OUT).await;
            let _ = this.update(cx, |this, cx| {
                if let Some(zoom) = this.zoom.take() {
                    if zoom.full {
                        crate::drop_images(cx, None, vec![zoom.image]);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The large cover, growing out of the small one.
    fn cover_overlay(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let zoom = self.zoom.as_ref()?;
        let view = crate::titlebar::viewport(window);
        let (vw, vh) = (f32::from(view.width), f32::from(view.height));
        let bottom_room = f32::from(u(68.));
        let size = zoom.image.size(0);
        let aspect = u32::from(size.width) as f32 / u32::from(size.height).max(1) as f32;
        let h = ((vh - bottom_room).max(120.) * 0.88).min(vw * 0.9 / aspect);
        let w = h * aspect;
        let (image, closing, thumb) = (zoom.image.clone(), zoom.closing, self.thumb_at.clone());
        let (name, time) = if closing {
            ("cover-out", ZOOM_OUT)
        } else {
            ("cover-in", ZOOM_IN)
        };
        let overlay = div()
            .id("cover-zoom")
            .relative()
            .w(view.width)
            .h(view.height)
            .occlude()
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| this.close_cover(cx)))
            .when(!closing, |d| {
                d.on_mouse_down(
                    gpui::MouseButton::Right,
                    cx.listener(|this, ev: &gpui::MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.cover_menu = Some(ev.position);
                        cx.notify();
                    }),
                )
            })
            .with_animation(name, Animation::new(time), move |d, t| {
                // 0 is the small cover and 1 is fully open.
                let open = if closing {
                    1. - gpui::ease_in_out(t)
                } else {
                    gpui::ease_in_out(t)
                };
                let from = thumb.get();
                let lerp = |a: f32, b: f32, p: f32| a + (b - a) * p;
                let cw = lerp(f32::from(from.size.width), w, open);
                let ch = lerp(f32::from(from.size.height), h, open);
                let x = lerp(f32::from(from.center().x), vw / 2., open) - cw / 2.;
                let y = lerp(f32::from(from.center().y), (vh - bottom_room) / 2., open) - ch / 2.;
                d.bg(gpui::rgba((open * 225.) as u32)).child(
                    div()
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .w(px(cw))
                        .h(px(ch))
                        .child(
                            img(image.clone())
                                .size_full()
                                .rounded(px(lerp(4., 10., open)))
                                .object_fit(ObjectFit::Cover),
                        ),
                )
            });
        let save_btn = (!closing).then(|| {
            let touch = crate::density().is_touch();
            div()
                .id("cover-zoom-save-wrap")
                .absolute()
                .bottom(u(16.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .id("cover-zoom-save")
                        .occlude()
                        .h(u(if touch { 44. } else { 36. }))
                        .px(u(if touch { 18. } else { 14. }))
                        .rounded_full()
                        .border_1()
                        .border_color(rgb(crate::theme().outline))
                        .bg(crate::with_alpha(
                            crate::theme().surface_container_high,
                            0xE6,
                        ))
                        .shadow_lg()
                        .flex()
                        .items_center()
                        .gap(u(8.))
                        .text_size(u(if touch { 14. } else { 13. }))
                        .text_color(rgb(crate::theme().on_surface))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(crate::theme().surface_container_highest)))
                        .child(
                            gpui::svg()
                                .path("icons/download.svg")
                                .size(u(if touch { 17. } else { 15. }))
                                .text_color(rgb(crate::theme().on_surface)),
                        )
                        .child("Save cover")
                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.save_cover(cx);
                        }))
                        .with_animation("cover-save-in", Animation::new(ZOOM_IN), |d, t| {
                            d.opacity(t)
                        }),
                )
        });
        let wrap = div()
            .relative()
            .w(view.width)
            .h(view.height)
            .child(overlay)
            .children(save_btn);
        Some(
            gpui::deferred(gpui::anchored().position(point(px(0.), px(0.))).child(wrap))
                .with_priority(4)
                .into_any_element(),
        )
    }

    fn hero(&mut self, fade_bg: u32, cx: &mut Context<Self>) -> AnyElement {
        let url = crate::covers::cover_url_for(&self.source.id, &self.manga);
        let fetch = self
            .source
            .installed
            .then(|| Fetch::Cover(self.source.clone()));
        let custom = self
            .store
            .read(cx)
            .get(&self.source.id, self.url())
            .and_then(|s| s.custom_cover.clone());
        let cover = self.covers.get_custom(
            &self.cache,
            custom.as_deref(),
            fetch,
            url.as_deref(),
            self.folder.as_ref(),
            |m: &mut MangaView| &mut m.covers,
            cx,
        );
        let (has_saved, in_library, tracked, resume) = {
            let store = self.store.read(cx);
            match store.get(&self.source.id, self.url()) {
                Some(s) => {
                    let resume = s.progress.as_ref().and_then(|p| {
                        Some((
                            self.visible
                                .iter()
                                .position(|c| c["url"] == p.chapter_url.as_str())?,
                            p.page,
                            p.chapter_name.clone(),
                        ))
                    });
                    (true, s.in_library, !s.tracks.is_empty(), resume)
                }
                None => (false, false, false, None),
            }
        };
        let installed = self.source.installed || self.local;
        let status = match self.manga["status"].as_i64() {
            Some(1) => "ongoing",
            Some(2) => "completed",
            Some(3) => "licensed",
            Some(4) => "publishing finished",
            Some(5) => "cancelled",
            Some(6) => "on hiatus",
            _ => "",
        };
        let updating = self.updating;
        let hide_komga = self.store.read(cx).prefs().hide_komga_source_name;
        let source_label = crate::sources::visible_name(&self.source.name, hide_komga);
        let kicker = [source_label, status, &self.status]
            .iter()
            .filter(|s| !s.is_empty())
            .map(|s| s.to_uppercase())
            .collect::<Vec<_>>()
            .join(" · ");
        let people: SharedString = [self.text("author"), self.text("artist")]
            .into_iter()
            .flatten()
            .map(|s| s.to_string())
            .fold(Vec::<String>::new(), |mut v, s| {
                if !v.contains(&s) {
                    v.push(s)
                }
                v
            })
            .join(", ")
            .into();
        let tags: Vec<SharedString> = self
            .text("genre")
            .map(|g| {
                g.split(',')
                    .map(|t| t.trim().to_string().into())
                    .filter(|t: &SharedString| !t.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let shown = if self.tags_open {
            tags.len()
        } else {
            tags.len().min(TAGS_SHOWN)
        };
        let more = tags.len() - shown;
        let tags_open = self.tags_open;
        let title = self.text("title").unwrap_or_default();
        let has_chapters = !self.visible.is_empty();
        let backdrop = cover
            .clone()
            .filter(|_| !self.store.read(cx).prefs().hide_cover_hero)
            .and_then(|c| self.blurred_cover(c, cx));

        div()
            .relative()
            .w_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap(u(14.))
            .px(u(crate::panel_pad()))
            .pt(u(22.))
            .pb(u(28.))
            .when_some(backdrop, |d, image| {
                let fade = gpui::linear_gradient(
                    180.,
                    gpui::linear_color_stop(gpui::rgba(fade_bg << 8 | 0xD6), 0.),
                    gpui::linear_color_stop(rgb(fade_bg), 1.),
                );
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .w_full()
                        .h(u(420.))
                        .overflow_hidden()
                        .child(img(image).size_full().object_fit(ObjectFit::Cover))
                        .child(div().absolute().top_0().left_0().size_full().bg(fade)),
                )
            })
            .when(updating, |d| {
                let bar = div()
                    .absolute()
                    .top_0()
                    .h_full()
                    .w(relative(0.3))
                    .bg(rgb(crate::theme().primary))
                    .with_animation(
                        "update-sweep",
                        Animation::new(std::time::Duration::from_millis(1100)).repeat(),
                        |d, t| d.left(relative(t * 1.3 - 0.3)),
                    );
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .w_full()
                        .h(u(2.))
                        .overflow_hidden()
                        .child(bar),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        mono(div())
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(u(11.))
                            .text_color(rgb(crate::theme().primary_text))
                            .child(kicker),
                    )
                    .child({
                        let touch = crate::density().is_touch();
                        div()
                            .id("edit-info-header")
                            .group("edit-info-header")
                            .flex_none()
                            .size(u(if touch { 40. } else { 30. }))
                            .when(touch, |d| d.rounded_full())
                            .when(!touch, |d| d.rounded(u(15.)))
                            .border_1()
                            .border_color(rgb(crate::theme().outline))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|s| s.bg(rgb(crate::theme().surface_container_high)))
                            .child(
                                gpui::svg()
                                    .path("icons/edit.svg")
                                    .size(u(if touch { 17. } else { 14. }))
                                    .text_color(rgb(crate::theme().on_surface_variant))
                                    .group_hover("edit-info-header", |s| {
                                        s.text_color(rgb(crate::theme().on_surface))
                                    }),
                            )
                            .tooltip(move |_, cx| cx.new(|_| crate::Tip("Edit info".into())).into())
                            .on_click(cx.listener(|this, _, _, cx| this.open_edit_info(cx)))
                    })
                    .when(self.source.installed && !self.local, |d| {
                        let touch = crate::density().is_touch();
                        let icon = gpui::svg()
                            .path("icons/refresh.svg")
                            .size(u(if touch { 18. } else { 15. }))
                            .text_color(rgb(crate::theme().on_surface_variant))
                            .group_hover("refresh", |s| {
                                s.text_color(rgb(crate::theme().on_surface))
                            });
                        let icon = if updating {
                            icon.with_animation(
                                "refresh-spin",
                                Animation::new(std::time::Duration::from_millis(900)).repeat(),
                                |s, t| {
                                    s.with_transformation(gpui::Transformation::rotate(
                                        gpui::radians(std::f32::consts::TAU * t),
                                    ))
                                },
                            )
                            .into_any_element()
                        } else {
                            icon.into_any_element()
                        };
                        d.child(
                            div()
                                .id("refresh")
                                .group("refresh")
                                .flex_none()
                                .size(u(if touch { 40. } else { 30. }))
                                .when(touch, |d| d.rounded_full())
                                .when(!touch, |d| d.rounded(u(15.)))
                                .border_1()
                                .border_color(rgb(crate::theme().outline))
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(!updating, |d| {
                                    d.cursor_pointer()
                                        .hover(|s| s.bg(rgb(crate::theme().surface_container_high)))
                                })
                                .child(icon)
                                .tooltip(move |_, cx| {
                                    cx.new(|_| {
                                        crate::Tip(
                                            if updating { "Refreshing…" } else { "Refresh" }.into(),
                                        )
                                    })
                                    .into()
                                })
                                .on_click(cx.listener(|this, _, _, cx| this.update(cx))),
                        )
                    })
                    .child(
                        div()
                            .id("close")
                            .flex_none()
                            .size(u(if crate::density().is_touch() {
                                40.
                            } else {
                                30.
                            }))
                            .when(crate::density().is_touch(), |d| {
                                d.rounded_full().text_size(u(16.))
                            })
                            .when(!crate::density().is_touch(), |d| d.rounded(u(15.)))
                            .border_1()
                            .border_color(rgb(crate::theme().outline))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(rgb(crate::theme().on_surface_variant))
                            .cursor_pointer()
                            .hover(|s| {
                                s.bg(rgb(crate::theme().surface_container_high))
                                    .text_color(rgb(crate::theme().on_surface))
                            })
                            .child("✕")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(MangaEvent::Back))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(u(16.))
                    .child(
                        div()
                            .id("manga-hero-cover")
                            .relative()
                            .flex_none()
                            .w(u(120.))
                            .h(u(180.))
                            .rounded(u(4.))
                            .overflow_hidden()
                            .bg(rgb(crate::theme().surface_container_high))
                            .when_some(cover, |d, image| {
                                let (big, at) = (image.clone(), self.thumb_at.clone());
                                d.cursor_pointer()
                                    .child(
                                        canvas(move |bounds, _, _| at.set(bounds), |_, _, _, _| {})
                                            .absolute()
                                            .size_full(),
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_cover(big.clone(), cx)
                                    }))
                                    .child(img(image).size_full().object_fit(ObjectFit::Cover))
                            })
                            .on_mouse_down(
                                gpui::MouseButton::Right,
                                cx.listener(|this, ev: &gpui::MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.cover_menu = Some(ev.position);
                                    cx.notify();
                                }),
                            )
                            .child(crate::long_press_target(cx.listener(
                                |this, ev: &gpui::LongPressEvent, _, cx| {
                                    this.cover_menu = Some(ev.start_position);
                                    cx.notify();
                                },
                            ))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(u(8.))
                            .child(
                                div()
                                    .font_family(crate::fonts::display())
                                    .font_weight(FontWeight::EXTRA_BOLD)
                                    .text_size(u(28.))
                                    .line_height(relative(1.))
                                    .line_clamp(4)
                                    .text_ellipsis()
                                    .child(title.to_uppercase()),
                            )
                            .when(!people.is_empty(), |d| {
                                d.child(
                                    div()
                                        .text_size(u(13.))
                                        .text_color(rgb(crate::theme().on_surface_variant))
                                        .child(people),
                                )
                            })
                            .when(!tags.is_empty(), |d| {
                                let toggle = (more > 0 || tags_open).then(|| {
                                    let label = if tags_open {
                                        "Show less".to_string()
                                    } else {
                                        format!("+{more} more")
                                    };
                                    div()
                                        .id("tags-toggle")
                                        .px(u(9.))
                                        .py(u(2.))
                                        .rounded(u(11.))
                                        .border_1()
                                        .border_color(rgb(crate::theme().outline))
                                        .text_size(u(12.))
                                        .text_color(rgb(crate::theme().on_surface_variant))
                                        .cursor_pointer()
                                        .hover(|s| {
                                            s.bg(rgb(crate::theme().surface_container_highest))
                                        })
                                        .child(label)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.tags_open = !this.tags_open;
                                            cx.notify();
                                        }))
                                });
                                d.child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .gap(u(6.))
                                        .mt_1()
                                        .children(tags.into_iter().take(shown).map(|t| {
                                            div()
                                                .px(u(9.))
                                                .py(u(2.))
                                                .rounded(u(11.))
                                                .border_1()
                                                .border_color(rgb(crate::theme().outline))
                                                .text_size(u(12.))
                                                .text_color(rgb(crate::theme().body))
                                                .child(t)
                                        }))
                                        .children(toggle),
                                )
                            }),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_wrap()
                    .gap(u(8.))
                    .when(!installed, |d| {
                        d.child(
                            pill("migrate", "Migrate to another source", true)
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(MangaEvent::Migrate))),
                        )
                    })
                    .when(installed, |d| {
                        d.map(|d| match resume {
                            Some((index, page, name)) => {
                                let label: SharedString = format!("Continue · {name}").into();
                                let tip = label.clone();
                                d.child(
                                    pill("continue", label, true)
                                        .max_w_full()
                                        .tooltip(move |_, cx| {
                                            cx.new(|_| crate::Tip(tip.clone())).into()
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.read(index, page, cx)
                                        })),
                                )
                            }
                            None if has_chapters => {
                                d.child(pill("first", "Start reading", true).on_click(cx.listener(
                                    |this, _, _, cx| {
                                        let last = this.visible.len() - 1;
                                        this.read(last, 0, cx)
                                    },
                                )))
                            }
                            None => d,
                        })
                    })
                    .when(installed && has_chapters, |d| {
                        d.child(
                            pill("newest", "Latest chapter", false)
                                .on_click(cx.listener(|this, _, _, cx| this.read(0, 0, cx))),
                        )
                    })
                    .child(
                        pill(
                            "library",
                            if in_library {
                                "In library"
                            } else {
                                "+ Add to library"
                            },
                            false,
                        )
                        .when(in_library, |d| {
                            d.gap_2()
                                .child(crate::check(16., crate::theme().on_surface))
                                .flex_row_reverse()
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_library(cx))),
                    )
                    .when(in_library, |d| d.child(self.categories_button(cx)))
                    .when(in_library, |d| {
                        d.child(
                            pill(
                                "tracking",
                                if tracked { "Tracked" } else { "Tracking" },
                                false,
                            )
                            .when(tracked, |d| {
                                d.gap_2()
                                    .child(crate::check(16., crate::theme().on_surface))
                                    .flex_row_reverse()
                            })
                            .on_click(cx.listener(|this, _, _, cx| this.open_tracking(cx))),
                        )
                    })
                    .when(installed && has_saved, |d| {
                        d.child(
                            pill("migrate", "Migrate", false)
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(MangaEvent::Migrate))),
                        )
                    })
                    .when(self.failed && !self.source.base_url.is_empty(), |d| {
                        d.child(
                            pill("open-site", "Open the site", false)
                                .on_click(cx.listener(|this, _, _, cx| this.open_site(cx))),
                        )
                    })
                    .when(self.source.installed && !self.local, |d| {
                        d.child(
                            pill("browser", "Open in browser", false)
                                .on_click(cx.listener(|this, _, _, cx| this.open_in_browser(cx))),
                        )
                    }),
            )
            .child(self.tracker_links(cx))
            .children(self.custom_links(cx))
            .when(!self.desc_blocks.is_empty(), |d| {
                // Judged by length, since the real height isn't known until it's drawn
                let long = self.manga["description"]
                    .as_str()
                    .is_some_and(|t| t.chars().count() > DESC_FOLD_CHARS || t.lines().count() > 4);
                let (open, moves, full) = (self.desc_open, self.desc_moves, self.desc_full.get());
                let text = div()
                    .relative()
                    .flex_none()
                    .w_full()
                    .text_size(u(14.))
                    .line_height(relative(1.55))
                    .text_color(rgb(crate::theme().body))
                    .child(crate::rich::render_blocks(&self.desc_blocks))
                    .child(measure(self.desc_full.clone()));
                if !long {
                    return d.child(text);
                }
                let fold = DESC_FOLD_H.min(if full > 0. { full } else { DESC_FOLD_H });
                let fade = || {
                    div().absolute().bottom_0().left_0().right_0().h(u(48.)).bg(
                        gpui::linear_gradient(
                            180.,
                            gpui::linear_color_stop(
                                gpui::rgba(crate::theme().surface_container << 8),
                                0.,
                            ),
                            gpui::linear_color_stop(rgb(crate::theme().surface_container), 1.),
                        ),
                    )
                };
                let ease = || {
                    Animation::new(std::time::Duration::from_millis(260))
                        .with_easing(gpui::ease_out_quint())
                };
                // Moves only once the full height is known, which it is by the first click
                let moving = moves > 0 && full > fold;
                let (from, to) = if open { (fold, full) } else { (full, fold) };
                let body = div().relative().w_full().overflow_hidden().child(text);
                let body = match (moving, open) {
                    (true, _) => body
                        .child(
                            fade().with_animation(("desc-fade", moves), ease(), move |d, t| {
                                d.opacity(if open { 1. - t } else { t })
                            }),
                        )
                        .with_animation(("desc-fold", moves), ease(), move |d, t| {
                            d.h(u(from + (to - from) * t))
                        })
                        .into_any_element(),
                    (false, true) => body.into_any_element(),
                    (false, false) => body.h(u(fold)).child(fade()).into_any_element(),
                };
                let arrow = gpui::svg()
                    .path("icons/chevron.svg")
                    .flex_none()
                    .size(u(14.))
                    .text_color(rgb(crate::theme().on_surface_faint));
                let arrow = if moving {
                    arrow
                        .with_animation(("desc-arrow", moves), ease(), move |s, t| {
                            let turn = if open { t } else { 1. - t };
                            s.with_transformation(gpui::Transformation::rotate(gpui::radians(
                                std::f32::consts::PI * turn,
                            )))
                        })
                        .into_any_element()
                } else if open {
                    arrow
                        .with_transformation(gpui::Transformation::rotate(gpui::radians(
                            std::f32::consts::PI,
                        )))
                        .into_any_element()
                } else {
                    arrow.into_any_element()
                };
                let toggle = div()
                    .id("desc-more")
                    .pt(u(4.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .cursor_pointer()
                    .text_color(rgb(crate::theme().on_surface_variant))
                    .hover(|s| s.text_color(rgb(crate::theme().on_surface)))
                    .child(div().text_size(u(12.)).child(if open {
                        "Show less"
                    } else {
                        "Show more"
                    }))
                    .child(arrow)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.desc_open = !this.desc_open;
                        this.desc_moves += 1;
                        cx.notify();
                    }));
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .child(div().w_full().child(body))
                        .child(toggle),
                )
            })
            .into_any_element()
    }
}

/// Hangs a menu under a 40px header button, lined up with its right edge and kept inside the window
fn below_button(menu: impl IntoElement, priority: usize) -> impl IntoElement {
    let menu = gpui::anchored()
        .anchor(gpui::Anchor::TopRight)
        .snap_to_window_with_margin(u(8.))
        .child(menu);
    div()
        .absolute()
        .top(u(46.))
        .right_0()
        .child(gpui::deferred(menu).with_priority(priority))
}

const FILL: std::time::Duration = std::time::Duration::from_millis(550);

/// One icon's colour on its way up or back down
#[derive(Clone, Copy)]
struct Fill {
    over: bool,
    /// Counts hover changes, so each one starts its own animation
    moves: usize,
    from: f32,
    since: std::time::Instant,
}

impl Fill {
    fn target(self) -> f32 {
        if self.over { 1. } else { 0. }
    }

    /// Where the fill is, so turning back midway carries on from there
    fn now(self) -> f32 {
        let t = (self.since.elapsed().as_secs_f32() / FILL.as_secs_f32()).min(1.);
        self.from + (self.target() - self.from) * gpui::ease_in_out(t)
    }
}

/// The colour logo seeping in from all four edges, `fill` of the way to the middle, with a faint wet edge ahead
fn ink(logo: &'static str, fill: f32) -> impl IntoElement {
    const SIZE: f32 = 28.;
    let frame = |depth: f32, strength: f32| {
        let side = SIZE - 2. * depth;
        [
            (0., 0., SIZE, depth),
            (0., SIZE - depth, SIZE, depth),
            (0., depth, depth, side),
            (SIZE - depth, depth, depth, side),
        ]
        .map(|(x, y, w, h)| {
            // Each strip is a window onto the whole logo, so the strips line up
            div()
                .absolute()
                .left(u(x))
                .top(u(y))
                .w(u(w))
                .h(u(h.max(0.)))
                .overflow_hidden()
                .opacity(strength)
                .child(
                    img(logo)
                        .absolute()
                        .left(u(-x))
                        .top(u(-y))
                        .size(u(SIZE))
                        .rounded(u(8.)),
                )
        })
    };
    let depth = fill * SIZE / 2.;
    let wet = (depth + 3. * (fill * 4.).min(1.)).min(SIZE / 2.);
    div().size_full().relative().when(fill > 0., |d| {
        d.children(frame(wet, 0.35)).children(frame(depth, 1.))
    })
}

fn measure(into: std::rc::Rc<std::cell::Cell<f32>>) -> impl IntoElement {
    canvas(
        move |bounds, _, _| into.set(f32::from(bounds.size.height) / crate::zoom()),
        |_, _, _, _| {},
    )
    .absolute()
    .size_full()
}

fn mono(d: gpui::Div) -> gpui::Div {
    d.font_family(crate::fonts::mono()).text_size(u(12.))
}

impl Render for MangaView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let zoom_changed = self.zoom_seen != crate::zoom();
        if zoom_changed {
            self.zoom_seen = crate::zoom();
        }
        if self.built != Some(self.data_gen) {
            let prev_visible = self.visible.clone();
            let mut visible = if self.chosen {
                visible_chapters(&self.chapters, &self.hidden)
            } else {
                let saved = self.store.read(cx).get(&self.source.id, self.url());
                let reading = saved
                    .and_then(|s| s.progress.as_ref())
                    .map(|p| p.chapter_url.as_str());
                let none = Default::default();
                let list =
                    default_visible(&self.chapters, reading, saved.map_or(&none, |s| &s.marks));
                // The menu ticks the groups that made the list
                let shown: std::collections::HashSet<&str> =
                    list.iter().map(crate::store::scanlator).collect();
                self.hidden = self
                    .groups
                    .iter()
                    .map(|(g, _)| g)
                    .filter(|g| !shown.contains(g.as_str()))
                    .cloned()
                    .collect();
                list
            };
            if self.local {
                visible.retain(|c| crate::downloads::has_chapter(&self.downloaded, c));
            }
            self.visible = Arc::new(visible);
            let saved = self.store.read(cx).get(&self.source.id, self.url());
            self.read = saved.map_or_else(
                || vec![false; self.visible.len()],
                |s| s.read_flags(&self.visible),
            );
            self.partial = saved.map_or_else(
                || vec![None; self.visible.len()],
                |s| {
                    self.visible
                        .iter()
                        .map(|c| {
                            s.chapter_progress
                                .get(c["url"].as_str().unwrap_or_default())
                                .copied()
                        })
                        .collect()
                },
            );
            self.bookmarks = saved.map(|s| s.bookmarks.clone()).unwrap_or_default();
            self.rows = (0..self.visible.len())
                .filter(|&i| {
                    self.query.is_empty()
                        || self.visible[i]["name"]
                            .as_str()
                            .unwrap_or("")
                            .to_lowercase()
                            .contains(&self.query)
                })
                .collect();
            if self.store.read(cx).prefs().chapters_oldest_first {
                self.rows.reverse();
            }
            self.selected =
                remap_selected_chapters(&prev_visible, &self.selected, &self.visible, &self.rows);
            self.built = Some(self.data_gen);
        }
        // Only desktop Touch uses the two-pane split; 7" Touch and Classic use a single scrolling column.
        let two_pane = crate::density() == crate::store::Density::Touch;
        let mut items = if two_pane {
            vec![Item::Header]
        } else {
            vec![Item::Hero, Item::Bar, Item::Header]
        };
        let prefix = items.len();
        if self.rows.is_empty() {
            items.push(Item::Empty);
        }
        items.extend((0..self.rows.len()).map(Item::Row));
        let old = self.list.item_count();
        if old == 0 || self.two_pane_seen != two_pane {
            self.two_pane_seen = two_pane;
            self.list.reset_with_uniform_height(items.len(), u(58.));
        } else if zoom_changed || items.len() != old {
            let top = self.list.logical_scroll_top();
            self.list.reset_with_uniform_height(items.len(), u(58.));
            if !items.is_empty() {
                let clamped_ix = top.item_ix.min(items.len() - 1);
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
        self.list.remeasure_items(0..prefix.min(items.len()));
        self.items = items;
        let menu = self.row_menu(cx);
        let cover_menu = self.cover_menu(cx);
        let big_cover = self.cover_overlay(window, cx);
        let tracking = self.tracking.clone();
        let edit_info = self.edit_info.clone();
        let toast = self.toast.clone().map(|msg| {
            gpui::deferred(
                div()
                    .id("manga-toast")
                    .occlude()
                    .absolute()
                    .bottom(u(20.))
                    .right(u(24.))
                    .max_w(u(460.))
                    .px(u(14.))
                    .py(u(9.))
                    .rounded(u(10.))
                    .border_1()
                    .border_color(rgb(crate::theme().outline))
                    .bg(rgb(crate::theme().surface_container_high))
                    .shadow_lg()
                    .text_size(u(12.5))
                    .text_color(rgb(crate::theme().on_surface))
                    .child(msg),
            )
            .with_priority(5)
        });
        let track_prompt = self.track_prompt.map(|ch| {
            let label = if (ch - ch.round()).abs() < 0.01 {
                format!("Update trackers to ch. {}?", ch.round() as i64)
            } else {
                format!("Update trackers to ch. {ch}?")
            };
            let (source_id, url) = (self.source.id.clone(), self.url().to_string());
            div()
                .id("track-prompt")
                .occlude()
                .absolute()
                .bottom(u(20.))
                .right(u(24.))
                .px(u(16.))
                .py(u(12.))
                .rounded(u(12.))
                .border_1()
                .border_color(rgb(crate::theme().outline))
                .bg(rgb(crate::theme().surface_container_high))
                .shadow_lg()
                .flex()
                .items_center()
                .gap(u(12.))
                .child(
                    div()
                        .text_size(u(13.5))
                        .text_color(rgb(crate::theme().on_surface))
                        .child(label),
                )
                .child(
                    pill("track-prompt-dismiss", "Dismiss", false).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.track_prompt = None;
                            cx.notify();
                        },
                    )),
                )
                .child(
                    pill("track-prompt-update", "Update", true).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.track_prompt = None;
                            let (source_id, url) = (source_id.clone(), url.clone());
                            this.store
                                .update(cx, move |s, cx| s.sync_tracks_now(&source_id, &url, cx));
                            cx.notify();
                        },
                    )),
                )
                .into_any_element()
        });
        if two_pane {
            let hero = self.hero(crate::theme().surface_container, cx);
            let bar = self.bar(true, cx);
            let this = cx.entity();
            div()
                .relative()
                .size_full()
                .flex()
                .flex_row()
                .child(
                    div()
                        .relative()
                        .flex_none()
                        .w(u(crate::series_panel_width()))
                        .max_w(gpui::relative(0.45))
                        .h_full()
                        .border_r_1()
                        .border_color(rgb(crate::theme().outline_variant))
                        .bg(rgb(crate::theme().surface_container))
                        .child(
                            div()
                                .id("manga-info-pane")
                                .size_full()
                                .overflow_y_scroll()
                                .track_scroll(&self.info_scroll)
                                .pb(u(24.))
                                .child(hero),
                        )
                        .child(crate::scrollbar::vertical(
                            "manga-info-sb",
                            crate::scrollbar::ScrollTarget::Handle(self.info_scroll.clone()),
                            px(0.),
                        )),
                )
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .flex()
                        .flex_col()
                        .child(bar)
                        .child(
                            div()
                                .relative()
                                .flex_1()
                                .min_h_0()
                                .w_full()
                                .pb(u(24.))
                                .child(
                                    list(self.list.clone(), move |ix, _, cx| {
                                        this.update(cx, |this, cx| this.item(ix, cx))
                                    })
                                    .size_full(),
                                )
                                .child(crate::scrollbar::vertical(
                                    "manga-chapters-sb",
                                    crate::scrollbar::ScrollTarget::List(self.list.clone()),
                                    px(0.),
                                )),
                        ),
                )
                .children(menu)
                .children(cover_menu)
                .children(tracking)
                .children(track_prompt)
                .children(edit_info)
                .children(toast)
                .children(big_cover)
        } else {
            let this = cx.entity();
            div()
                .relative()
                .size_full()
                .pb(u(24.))
                .child(
                    list(self.list.clone(), move |ix, _, cx| {
                        this.update(cx, |this, cx| this.item(ix, cx))
                    })
                    .size_full(),
                )
                .child(crate::scrollbar::vertical(
                    "manga-chapters-sb",
                    crate::scrollbar::ScrollTarget::List(self.list.clone()),
                    px(0.),
                ))
                .children(menu)
                .children(cover_menu)
                .children(tracking)
                .children(track_prompt)
                .children(edit_info)
                .children(toast)
                .children(big_cover)
        }
    }
}

/// Maps a chapter selection across a `visible`/`rows` rebuild by chapter URL, dropping only chapters no longer in `new_rows`.
fn remap_selected_chapters(
    old_visible: &[Value],
    old_selected: &std::collections::BTreeSet<usize>,
    new_visible: &[Value],
    new_rows: &[usize],
) -> std::collections::BTreeSet<usize> {
    if old_selected.is_empty() {
        return std::collections::BTreeSet::new();
    }
    let kept: std::collections::HashSet<&str> = old_selected
        .iter()
        .filter_map(|&i| {
            old_visible
                .get(i)
                .and_then(|c| c["url"].as_str())
                .filter(|u| !u.is_empty())
        })
        .collect();
    new_rows
        .iter()
        .copied()
        .filter(|&i| {
            new_visible
                .get(i)
                .and_then(|c| c["url"].as_str())
                .is_some_and(|u| kept.contains(u))
        })
        .collect()
}

/// Epoch milliseconds to YYYY-MM-DD (UTC) without a date library.
pub fn ymd(ms: i64) -> String {
    // Howard Hinnant's civil_from_days.
    let z = ms.div_euclid(86_400_000) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    #[test]
    fn formats_dates() {
        assert_eq!(super::ymd(0), "1970-01-01");
        assert_eq!(super::ymd(951_782_400_000), "2000-02-29");
        assert_eq!(super::ymd(1_763_337_600_000), "2025-11-17");
    }

    #[test]
    fn selection_survives_chapter_list_rebuilds_by_url() {
        use serde_json::json;
        use std::collections::BTreeSet;

        let old_vis = vec![
            json!({"url": "/c3", "name": "Ch. 3"}),
            json!({"url": "/c2", "name": "Ch. 2"}),
            json!({"url": "/c1", "name": "Ch. 1"}),
        ];
        let old_sel = BTreeSet::from([0usize, 2usize]); // /c3 and /c1

        // Identical rebuild preserves selection indices.
        assert_eq!(
            super::remap_selected_chapters(&old_vis, &old_sel, &old_vis, &[0, 1, 2]),
            old_sel
        );

        // Prepending a new chapter shifts indices to follow the same URLs.
        let prepended = vec![
            json!({"url": "/c4", "name": "Ch. 4"}),
            json!({"url": "/c3", "name": "Ch. 3"}),
            json!({"url": "/c2", "name": "Ch. 2"}),
            json!({"url": "/c1", "name": "Ch. 1"}),
        ];
        assert_eq!(
            super::remap_selected_chapters(&old_vis, &old_sel, &prepended, &[0, 1, 2, 3]),
            BTreeSet::from([1usize, 3usize])
        );

        // Filtering out /c3 via rows drops only /c3 while keeping /c1.
        assert_eq!(
            super::remap_selected_chapters(&old_vis, &old_sel, &prepended, &[0, 2, 3]),
            BTreeSet::from([3usize])
        );
    }
}
