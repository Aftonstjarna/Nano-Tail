//! Manual series overview editor, modeled after Animetail's EditMangaDialog:
//! overrides title, author, artist, status, description, tags, and custom links
//! without losing changes when refreshing from the source.

use crate::catalog::small_button;
use crate::input::{InputEvent, TextInput};
use crate::store::{CustomLink, CustomSeriesInfo, Store, default_link_label, normalize_custom_url, parse_genre_list};
use crate::u;
use gpui::{
    AppContext, Context, Entity, EventEmitter, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    ParentElement, Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::FluentBuilder, relative, rgb, rgba,
};
use serde_json::Value;

pub struct Close;

const STATUS_OPTIONS: [(Option<i64>, &str); 7] = [
    (None, "Default"),
    (Some(1), "Ongoing"),
    (Some(2), "Completed"),
    (Some(3), "Licensed"),
    (Some(4), "Publishing finished"),
    (Some(5), "Cancelled"),
    (Some(6), "On hiatus"),
];

pub fn status_name(status: i64) -> &'static str {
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

pub struct EditInfo {
    store: Entity<Store>,
    source_id: String,
    source_name: String,
    manga: Value,
    source_title: String,
    source_author: String,
    source_artist: String,
    source_description: String,
    source_genres: Vec<String>,
    source_status: i64,
    title: Entity<TextInput>,
    author: Entity<TextInput>,
    artist: Entity<TextInput>,
    description: Entity<TextInput>,
    status: Option<i64>,
    tags: Vec<String>,
    tag_input: Entity<TextInput>,
    links: Vec<CustomLink>,
    link_label: Entity<TextInput>,
    link_url: Entity<TextInput>,
    notice: SharedString,
    scroll: ScrollHandle,
    focus: gpui::FocusHandle,
    _subs: Vec<Subscription>,
}

impl EventEmitter<Close> for EditInfo {}

fn field_input(placeholder: &'static str, initial: String, multiline: bool, cx: &mut Context<EditInfo>) -> Entity<TextInput> {
    cx.new(|cx| {
        let mut input = TextInput::new(placeholder, cx);
        input.icon = false;
        input.clear_on_escape = false;
        input.multiline = multiline;
        input.set_text(initial, cx);
        input
    })
}

impl EditInfo {
    pub fn new(
        store: Entity<Store>,
        source_id: String,
        source_name: String,
        manga: Value,
        cx: &mut Context<Self>,
    ) -> Self {
        let url = manga["url"].as_str().unwrap_or_default().to_string();
        let saved = store.read(cx).get(&source_id, &url).cloned();

        let (source_title, source_author, source_artist, source_description, source_genres, source_status) = match &saved {
            Some(s) => (
                s.source_title(),
                s.source_author(),
                s.source_artist(),
                s.source_description(),
                s.source_genres(),
                s.source_status(),
            ),
            None => (
                manga["title"].as_str().unwrap_or_default().to_string(),
                manga["author"].as_str().unwrap_or_default().to_string(),
                manga["artist"].as_str().unwrap_or_default().to_string(),
                manga["description"].as_str().unwrap_or_default().to_string(),
                parse_genre_list(&manga["genre"]),
                manga["status"].as_i64().unwrap_or(0),
            ),
        };

        let active = saved.as_ref().map(|s| &s.manga).unwrap_or(&manga);
        let cur_title = active["title"].as_str().unwrap_or_default().to_string();
        let cur_author = active["author"].as_str().unwrap_or_default().to_string();
        let cur_artist = active["artist"].as_str().unwrap_or_default().to_string();
        let cur_desc = active["description"].as_str().unwrap_or_default().to_string();
        let cur_tags = parse_genre_list(&active["genre"]);

        let custom = saved.as_ref().and_then(|s| s.custom_info.as_ref());
        let cur_status = custom.and_then(|c| c.status);
        let cur_links = custom.map(|c| c.links.clone()).unwrap_or_default();

        let title = field_input("Title", cur_title, false, cx);
        let author = field_input("Author", cur_author, false, cx);
        let artist = field_input("Artist", cur_artist, false, cx);
        let description = field_input("Series description…", cur_desc, true, cx);
        let tag_input = field_input("Add tag(s), comma-separated", String::new(), false, cx);
        let link_label = field_input("Label (optional)", String::new(), false, cx);
        let link_url = field_input("https://…", String::new(), false, cx);

        let subs = vec![
            cx.subscribe(&tag_input, |this, _, _: &InputEvent, cx| this.add_tags_from_input(cx)),
            cx.subscribe(&link_label, |this, _, _: &InputEvent, cx| this.add_link_from_input(cx)),
            cx.subscribe(&link_url, |this, _, _: &InputEvent, cx| this.add_link_from_input(cx)),
        ];

        Self {
            store,
            source_id,
            source_name,
            manga,
            source_title,
            source_author,
            source_artist,
            source_description,
            source_genres,
            source_status,
            title,
            author,
            artist,
            description,
            status: cur_status,
            tags: cur_tags,
            tag_input,
            links: cur_links,
            link_label,
            link_url,
            notice: "".into(),
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            _subs: subs,
        }
    }

    fn add_tags_from_input(&mut self, cx: &mut Context<Self>) {
        let raw = self.tag_input.read(cx).text.clone();
        let mut added = false;
        for part in raw.split(',') {
            let trimmed = part.trim();
            if trimmed.is_empty() {
                continue;
            }
            if !self.tags.iter().any(|existing| existing.eq_ignore_ascii_case(trimmed)) {
                self.tags.push(trimmed.to_string());
                added = true;
            }
        }
        self.tag_input.update(cx, |i, cx| i.clear(cx));
        if added {
            self.notice = "".into();
        }
        cx.notify();
    }

    fn add_link_from_input(&mut self, cx: &mut Context<Self>) {
        let raw_url = self.link_url.read(cx).text.clone();
        let Some(url) = normalize_custom_url(&raw_url) else {
            self.notice = "Enter a valid http:// or https:// link (or domain).".into();
            cx.notify();
            return;
        };
        let raw_label = self.link_label.read(cx).text.trim().to_string();
        let label = if raw_label.is_empty() {
            default_link_label(&url)
        } else {
            raw_label
        };
        if !self.links.iter().any(|l| l.url == url) {
            self.links.push(CustomLink { label, url });
        }
        self.link_label.update(cx, |i, cx| i.clear(cx));
        self.link_url.update(cx, |i, cx| i.clear(cx));
        self.notice = "".into();
        cx.notify();
    }

    fn reset_tags(&mut self, cx: &mut Context<Self>) {
        self.tags = self.source_genres.clone();
        self.notice = "".into();
        cx.notify();
    }

    fn reset_all(&mut self, cx: &mut Context<Self>) {
        let (t, a, ar, d) = (
            self.source_title.clone(),
            self.source_author.clone(),
            self.source_artist.clone(),
            self.source_description.clone(),
        );
        self.title.update(cx, |i, cx| i.set_text(t, cx));
        self.author.update(cx, |i, cx| i.set_text(a, cx));
        self.artist.update(cx, |i, cx| i.set_text(ar, cx));
        self.description.update(cx, |i, cx| i.set_text(d, cx));
        self.status = None;
        self.tags = self.source_genres.clone();
        self.links.clear();
        self.notice = "Reset to source defaults — click Save to apply.".into();
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if !self.tag_input.read(cx).text.trim().is_empty() {
            self.add_tags_from_input(cx);
        }
        if !self.link_url.read(cx).text.trim().is_empty() {
            let before = self.links.len();
            self.add_link_from_input(cx);
            if self.links.len() == before && !self.notice.is_empty() {
                return;
            }
        }
        let draft = CustomSeriesInfo {
            title: Some(self.title.read(cx).text.clone()),
            author: Some(self.author.read(cx).text.clone()),
            artist: Some(self.artist.read(cx).text.clone()),
            description: Some(self.description.read(cx).text.clone()),
            genre: Some(self.tags.clone()),
            status: self.status,
            links: self.links.clone(),
            ..Default::default()
        };
        let (source_id, source_name, manga) = (
            self.source_id.clone(),
            self.source_name.clone(),
            self.manga.clone(),
        );
        self.store.update(cx, |store, cx| {
            store.update(&source_id, &source_name, &manga, cx, |series| {
                series.set_custom_info(draft);
            });
        });
        cx.emit(Close);
    }

    fn section_label(text: &'static str) -> impl IntoElement {
        div()
            .text_size(u(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(crate::theme().on_surface_variant))
            .child(text)
    }
}

impl Render for EditInfo {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let src_status = self.source_status;
        let status_chips = STATUS_OPTIONS.iter().enumerate().map(|(ix, (val, label))| {
            let active = self.status == *val;
            let display: String = if val.is_none() && src_status != 0 {
                format!("{label} ({})", status_name(src_status))
            } else {
                (*label).to_string()
            };
            let picked = *val;
            div()
                .id(("edit-status", ix))
                .px(u(10.))
                .py(u(5.))
                .rounded(u(14.))
                .border_1()
                .border_color(rgb(if active { crate::theme().primary } else { crate::theme().outline }))
                .when(active, |d| d.bg(rgb(crate::theme().primary)))
                .text_size(u(12.))
                .text_color(rgb(if active { crate::theme().background } else { crate::theme().on_surface }))
                .cursor_pointer()
                .hover(|s| {
                    if active {
                        s
                    } else {
                        s.bg(rgb(crate::theme().surface_container_highest))
                    }
                })
                .child(display)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.status = picked;
                    cx.notify();
                }))
        });

        let tag_chips = self.tags.iter().enumerate().map(|(ix, tag)| {
            div()
                .id(("edit-tag", ix))
                .px(u(10.))
                .py(u(4.))
                .rounded(u(14.))
                .border_1()
                .border_color(rgb(crate::theme().outline))
                .bg(rgb(crate::theme().surface_container))
                .flex()
                .items_center()
                .gap(u(6.))
                .text_size(u(12.))
                .text_color(rgb(crate::theme().on_surface))
                .child(tag.clone())
                .child(
                    div()
                        .id(("edit-tag-rm", ix))
                        .text_size(u(12.))
                        .text_color(rgb(crate::theme().on_surface_variant))
                        .cursor_pointer()
                        .hover(|s| s.text_color(rgb(crate::theme().on_surface)))
                        .child("×")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if ix < this.tags.len() {
                                this.tags.remove(ix);
                                cx.notify();
                            }
                        })),
                )
        });

        let link_rows = self.links.iter().enumerate().map(|(ix, link)| {
            div()
                .id(("edit-link-row", ix))
                .w_full()
                .px(u(12.))
                .py(u(8.))
                .rounded(u(8.))
                .border_1()
                .border_color(rgb(crate::theme().outline_variant))
                .bg(rgb(crate::theme().surface_container))
                .flex()
                .items_center()
                .gap(u(10.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(u(2.))
                        .child(div().truncate().text_size(u(13.)).font_weight(FontWeight::MEDIUM).text_color(rgb(crate::theme().on_surface)).child(link.label.clone()))
                        .child(div().truncate().text_size(u(11.5)).text_color(rgb(crate::theme().on_surface_faint)).child(link.url.clone())),
                )
                .child(
                    div()
                        .id(("edit-link-rm", ix))
                        .flex_none()
                        .px(u(8.))
                        .py(u(4.))
                        .rounded(u(6.))
                        .text_size(u(13.))
                        .text_color(rgb(crate::theme().on_surface_variant))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(crate::theme().surface_container_highest)).text_color(rgb(crate::theme().on_surface)))
                        .child("×")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if ix < this.links.len() {
                                this.links.remove(ix);
                                cx.notify();
                            }
                        })),
                )
        });

        div()
            .id("edit-info-backdrop")
            .occlude()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|_, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" {
                    cx.stop_propagation();
                    cx.emit(Close);
                }
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.emit(Close)))
            .absolute()
            .top_0()
            .right_0()
            .bottom_0()
            .left_0()
            .bg(rgba(0x00000088))
            .flex()
            .items_center()
            .justify_center()
            .p(u(20.))
            .child(
                div()
                    .id("edit-info-modal")
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .w(u(640.))
                    .max_w(relative(0.92))
                    .max_h(relative(0.88))
                    .rounded(u(16.))
                    .border_1()
                    .border_color(rgb(crate::theme().outline))
                    .bg(rgb(crate::theme().surface_container_high))
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(
                        div()
                            .px(u(24.))
                            .pt(u(20.))
                            .pb(u(14.))
                            .border_b_1()
                            .border_color(rgb(crate::theme().outline_variant))
                            .flex()
                            .items_center()
                            .gap(u(10.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(u(17.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(crate::theme().on_surface))
                                    .child("Edit info"),
                            )
                            .child(small_button("edit-info-close", "✕", false).on_click(cx.listener(|_, _, _, cx| cx.emit(Close)))),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .child(
                                div()
                                    .id("edit-info-body")
                                    .size_full()
                                    .overflow_y_scroll()
                                    .track_scroll(&self.scroll)
                                    .px(u(24.))
                                    .py(u(16.))
                                    .pr(u(28.))
                                    .flex()
                                    .flex_col()
                                    .gap(u(14.))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(u(6.))
                                            .child(Self::section_label("Title"))
                                            .child(self.title.clone()),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_wrap()
                                            .gap(u(12.))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w(u(220.))
                                                    .flex()
                                                    .flex_col()
                                                    .gap(u(6.))
                                                    .child(Self::section_label("Author"))
                                                    .child(self.author.clone()),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w(u(220.))
                                                    .flex()
                                                    .flex_col()
                                                    .gap(u(6.))
                                                    .child(Self::section_label("Artist"))
                                                    .child(self.artist.clone()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(u(8.))
                                            .child(Self::section_label("Status"))
                                            .child(div().flex().flex_wrap().gap(u(6.)).children(status_chips)),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(u(6.))
                                            .child(Self::section_label("Description"))
                                            .child(self.description.clone()),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(u(8.))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .child(Self::section_label("Tags"))
                                                    .child(small_button("edit-reset-tags", "Reset tags", false).on_click(cx.listener(|this, _, _, cx| this.reset_tags(cx)))),
                                            )
                                            .when(!self.tags.is_empty(), |d| d.child(div().flex().flex_wrap().gap(u(6.)).children(tag_chips)))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(u(8.))
                                                    .child(div().flex_1().min_w_0().child(self.tag_input.clone()))
                                                    .child(small_button("edit-add-tag", "Add", false).on_click(cx.listener(|this, _, _, cx| this.add_tags_from_input(cx)))),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(u(8.))
                                            .child(Self::section_label("Links"))
                                            .when(!self.links.is_empty(), |d| d.child(div().flex().flex_col().gap(u(6.)).children(link_rows)))
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_wrap()
                                                    .items_center()
                                                    .gap(u(8.))
                                                    .child(div().w(u(170.)).flex_none().child(self.link_label.clone()))
                                                    .child(div().flex_1().min_w(u(200.)).child(self.link_url.clone()))
                                                    .child(small_button("edit-add-link", "Add link", false).on_click(cx.listener(|this, _, _, cx| this.add_link_from_input(cx)))),
                                            ),
                                    )
                                    .when(!self.notice.is_empty(), |d| {
                                        d.child(div().text_size(u(12.5)).text_color(rgb(crate::theme().primary_text)).child(self.notice.clone()))
                                    }),
                            )
                            .child(crate::scrollbar::vertical(
                                "edit-info-sb",
                                crate::scrollbar::ScrollTarget::Handle(self.scroll.clone()),
                                u(4.),
                            )),
                    )
                    .child(
                        div()
                            .px(u(24.))
                            .py(u(14.))
                            .border_t_1()
                            .border_color(rgb(crate::theme().outline_variant))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(u(10.))
                            .child(small_button("edit-info-reset", "Reset info", false).on_click(cx.listener(|this, _, _, cx| this.reset_all(cx))))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(u(8.))
                                    .child(small_button("edit-info-cancel", "Cancel", false).on_click(cx.listener(|_, _, _, cx| cx.emit(Close))))
                                    .child(small_button("edit-info-save", "Save", true).on_click(cx.listener(|this, _, _, cx| this.save(cx)))),
                            ),
                    ),
            )
    }
}
