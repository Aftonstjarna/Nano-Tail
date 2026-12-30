//! Dedicated Sources screen: pinned, enabled, and disabled sources with quick Latest, filter, pin, and reorder controls.

use crate::catalog::small_button;
use crate::covers::{Covers, Fetch};
use crate::heading;
use crate::images::ImageCache;
use crate::input::{InputEvent, TextInput};
use crate::registry::{Registry, SourceInfo};
use crate::store::Store;
use crate::{Tip, u};
use gpui::{
    AnyElement, AppContext, Context, Entity, EventEmitter, FontWeight, InteractiveElement,
    IntoElement, ObjectFit, ParentElement, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, StyledImage, Subscription, Window, div, img,
    prelude::FluentBuilder, rgb,
};
use std::collections::HashMap;
use std::sync::Arc;

pub struct OpenSource {
    pub id: String,
    pub latest: bool,
}

pub struct OpenGlobalSearch;

pub struct OpenExtensions;

/// The source being dragged, and whether it sits in the pinned section.
struct Dragged(String, bool);

impl EventEmitter<OpenSource> for Sources {}
impl EventEmitter<OpenGlobalSearch> for Sources {}
impl EventEmitter<OpenExtensions> for Sources {}

/// Collects extension icon URLs from loaded indices with installed jar fallbacks.
pub(crate) fn icon_urls(registry: &Registry) -> HashMap<String, String> {
    let mut urls: HashMap<String, String> = registry
        .index
        .iter()
        .flat_map(|i| i.iter())
        .map(|e| (e.pkg.clone(), e.icon_url.clone()))
        .collect();
    for (pkg, icon) in &registry.icons {
        urls.entry(pkg.clone()).or_insert_with(|| icon.clone());
    }
    urls
}

/// Returns whether `name` is a Komga source or split Komga instance name.
pub(crate) fn is_komga_name(name: &str) -> bool {
    name == "Komga" || (name.starts_with("Komga (") && name.ends_with(')'))
}

/// Strips the `"Komga (…)"` prefix when `hide_komga` is enabled and a non-empty,
/// non-numeric custom name is set inside the parentheses.
pub(crate) fn visible_name(raw: &str, hide_komga: bool) -> &str {
    if !hide_komga {
        return raw;
    }
    let Some(rest) = raw.strip_prefix("Komga (") else {
        return raw;
    };
    let Some(inner) = rest.strip_suffix(')') else {
        return raw;
    };
    let inner = inner.trim();
    if inner.is_empty() || inner.chars().all(|c| c.is_ascii_digit()) {
        return raw;
    }
    inner
}

/// Formats a source name with its language suffix when it is neither empty, "all", nor "en".
pub(crate) fn format_name_lang(name: &str, lang: &str, hide_komga: bool) -> String {
    let base = visible_name(name, hide_komga);
    if lang.is_empty() || lang == "all" || lang == "en" {
        base.to_string()
    } else {
        format!("{base} · {lang}")
    }
}

/// Formats a source info name with its language suffix when it is neither empty, "all", nor "en".
pub(crate) fn display_name(s: &SourceInfo, hide_komga: bool) -> String {
    format_name_lang(&s.name, &s.lang, hide_komga)
}

pub(crate) fn matches_filter(s: &SourceInfo, query: &str) -> bool {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return true;
    }
    s.name.to_lowercase().contains(&q) || s.lang.to_lowercase().contains(&q)
}

/// Moves `from_id` to `to_id`'s position within `order`.
pub(crate) fn reorder_source(order: &[String], from_id: &str, to_id: &str) -> Vec<String> {
    let mut ids = order.to_vec();
    let (Some(a), Some(b)) = (
        ids.iter().position(|i| i == from_id),
        ids.iter().position(|i| i == to_id),
    ) else {
        return ids;
    };
    if a == b {
        return ids;
    }
    let moved = ids.remove(a);
    ids.insert(b, moved);
    ids
}

/// Moves `id` one slot earlier (`delta < 0`) or later (`delta > 0`) within `group`,
/// then applies that slot change against `order`.
pub(crate) fn nudge_source(
    order: &[String],
    group: &[String],
    id: &str,
    delta: isize,
) -> Vec<String> {
    let Some(pos) = group.iter().position(|i| i == id) else {
        return order.to_vec();
    };
    let target = pos as isize + delta;
    if target < 0 || target >= group.len() as isize {
        return order.to_vec();
    }
    reorder_source(order, id, &group[target as usize])
}

pub struct Sources {
    registry: Entity<Registry>,
    store: Entity<Store>,
    cache: Entity<ImageCache>,
    search: Entity<TextInput>,
    scroll: ScrollHandle,
    icons: Covers,
    settings: Option<(Entity<crate::ext_settings::ExtSettings>, Subscription)>,
    _subs: Vec<Subscription>,
}

impl Sources {
    pub fn new(
        registry: Entity<Registry>,
        store: Entity<Store>,
        cache: Entity<ImageCache>,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| TextInput::new("Filter sources…", cx));
        let subs = vec![
            cx.observe(&registry, |_, _, cx| cx.notify()),
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.observe(&search, |_, _, cx| cx.notify()),
            cx.subscribe(&search, |_, _, _: &InputEvent, cx| cx.notify()),
        ];
        Sources {
            registry,
            store,
            cache,
            search,
            scroll: ScrollHandle::new(),
            icons: Covers::default(),
            settings: None,
            _subs: subs,
        }
    }

    fn open_settings(&mut self, pkg: &str, source_id: &str, cx: &mut Context<Self>) {
        let Some(view) = crate::ext_settings::ExtSettings::open(
            &self.registry,
            &self.store,
            pkg,
            None,
            Some(source_id),
            cx,
        ) else {
            return;
        };
        let sub = cx.subscribe(&view, |this, _, _: &crate::ext_settings::Close, cx| {
            this.settings = None;
            cx.notify();
        });
        self.settings = Some((view, sub));
        cx.notify();
    }

    fn source_icon(
        &self,
        name: &str,
        image: Option<Arc<gpui::RenderImage>>,
        size: f32,
    ) -> AnyElement {
        let initial = name
            .chars()
            .next()
            .unwrap_or('?')
            .to_uppercase()
            .to_string();
        div()
            .flex_none()
            .size(u(size))
            .rounded(u(size / 4.))
            .overflow_hidden()
            .bg(rgb(crate::theme().surface_container_high))
            .border_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .items_center()
            .justify_center()
            .text_size(u(size * 0.42))
            .font_weight(FontWeight::BOLD)
            .text_color(rgb(crate::theme().on_surface_variant))
            .map(|d| match image {
                Some(image) => d.child(img(image).size_full().object_fit(ObjectFit::Cover)),
                None => d.child(initial),
            })
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn enabled_row(
        &mut self,
        s: &SourceInfo,
        icon_url: Option<&str>,
        pinned: bool,
        can_reorder: bool,
        can_up: bool,
        can_down: bool,
        group_ids: &[String],
        all_order: &[String],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hide_komga = self.store.read(cx).prefs().hide_komga_source_name;
        let visible_title = visible_name(&s.name, hide_komga).to_string();
        let icon_dir = self.registry.read(cx).data_dir().to_path_buf();
        let image = self.icons.get(
            &self.cache,
            Some(Fetch::Icon(icon_dir)),
            icon_url,
            |this: &mut Sources| &mut this.icons,
            cx,
        );
        let icon = self.source_icon(&visible_title, image, 36.);
        let id = s.id.clone();
        let pkg = s.pkg.clone();
        let is_local = s.id == crate::local::ID;
        let lang_tag = if is_local {
            "LOCAL".to_string()
        } else if s.lang.is_empty() {
            String::new()
        } else {
            s.lang.to_uppercase()
        };
        let rating_tag = match self.store.read(cx).prefs().effective_source_rating(&id) {
            crate::store::SourceRating::Normal => "",
            crate::store::SourceRating::Mixed => "MIXED",
            crate::store::SourceRating::Nsfw => "18+",
        };
        let touch = crate::density().is_touch();
        let pin_btn_h = if touch { 40. } else { 30. };

        let mut row = div()
            .id(SharedString::from(format!("source-row-{}", s.id)))
            .w_full()
            .px(u(14.))
            .py(u(10.))
            .rounded(u(12.))
            .border_1()
            .border_color(rgb(crate::theme().outline_variant))
            .bg(rgb(crate::theme().surface_container))
            .flex()
            .items_center()
            .gap(u(12.))
            .cursor_pointer()
            .hover(|st| {
                st.bg(rgb(crate::theme().surface_container_high))
                    .border_color(rgb(crate::theme().outline))
            })
            .on_click(cx.listener({
                let id = id.clone();
                move |_, _, _, cx| {
                    cx.emit(OpenSource {
                        id: id.clone(),
                        latest: false,
                    })
                }
            }))
            .child(icon)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(u(8.))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(visible_title),
                    )
                    .when(!lang_tag.is_empty(), |d| {
                        d.child(
                            div()
                                .flex_none()
                                .px(u(6.))
                                .py(u(1.))
                                .rounded(u(4.))
                                .border_1()
                                .border_color(rgb(crate::theme().outline))
                                .font_family(crate::fonts::mono())
                                .text_size(u(10.5))
                                .text_color(rgb(crate::theme().on_surface_variant))
                                .child(lang_tag),
                        )
                    })
                    .when(!rating_tag.is_empty(), |d| {
                        d.child(
                            div()
                                .flex_none()
                                .px(u(6.))
                                .py(u(1.))
                                .rounded(u(4.))
                                .border_1()
                                .border_color(rgb(crate::theme().outline))
                                .font_family(crate::fonts::mono())
                                .text_size(u(10.5))
                                .text_color(rgb(crate::theme().primary_text))
                                .child(rating_tag),
                        )
                    }),
            );

        if can_reorder {
            let (grab, target, here, line, ids) = (
                id.clone(),
                id.clone(),
                id.clone(),
                group_ids.to_vec(),
                all_order.to_vec(),
            );
            let drag_label: SharedString = s.name.clone().into();
            row = row
                .on_drag(Dragged(grab, pinned), move |_, _, _, cx| {
                    cx.new(|_| Tip(drag_label.clone()))
                })
                .drag_over::<Dragged>(move |d, from, _, _| {
                    let at = |x: &str| line.iter().position(|i| i == x);
                    if from.0 == here || from.1 != pinned {
                        d
                    } else if at(&from.0) < at(&here) {
                        d.border_b_2().border_color(rgb(crate::theme().primary))
                    } else {
                        d.border_t_2().border_color(rgb(crate::theme().primary))
                    }
                })
                .on_drop(cx.listener(move |this, from: &Dragged, _, cx| {
                    if from.1 != pinned {
                        return;
                    }
                    let next = reorder_source(&ids, &from.0, &target);
                    this.store
                        .update(cx, |s, cx| s.edit_prefs(cx, |p| p.source_order = next));
                }));
        }

        let mut actions = div().flex_none().flex().items_center().gap(u(6.));
        if s.supports_latest {
            let id_latest = id.clone();
            actions = actions.child(
                small_button(
                    SharedString::from(format!("src-latest-{id}")),
                    "Latest",
                    false,
                )
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.emit(OpenSource {
                        id: id_latest.clone(),
                        latest: true,
                    });
                })),
            );
        }
        if can_reorder && (can_up || can_down) {
            if can_up {
                let (id_up, group, order) = (id.clone(), group_ids.to_vec(), all_order.to_vec());
                actions = actions.child(
                    small_button(SharedString::from(format!("src-up-{id}")), "↑", false).on_click(
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            let next = nudge_source(&order, &group, &id_up, -1);
                            this.store
                                .update(cx, |s, cx| s.edit_prefs(cx, |p| p.source_order = next));
                        }),
                    ),
                );
            }
            if can_down {
                let (id_down, group, order) = (id.clone(), group_ids.to_vec(), all_order.to_vec());
                actions = actions.child(
                    small_button(SharedString::from(format!("src-down-{id}")), "↓", false)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            let next = nudge_source(&order, &group, &id_down, 1);
                            this.store
                                .update(cx, |s, cx| s.edit_prefs(cx, |p| p.source_order = next));
                        })),
                );
            }
        }
        if !is_local {
            let pkg_pin = pkg.clone();
            let pin_tip = if pinned { "Unpin" } else { "Pin to top" };
            actions = actions.child(
                div()
                    .id(SharedString::from(format!("src-pin-{id}")))
                    .flex_none()
                    .size(u(pin_btn_h))
                    .rounded_full()
                    .border_1()
                    .border_color(rgb(if pinned {
                        crate::theme().primary
                    } else {
                        crate::theme().outline
                    }))
                    .when(pinned, |d| d.bg(rgb(crate::theme().secondary_container)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|st| st.bg(rgb(crate::theme().surface_container_highest)))
                    .tooltip(move |_, cx| cx.new(|_| Tip(pin_tip.into())).into())
                    .child(
                        gpui::svg()
                            .path("icons/pin.svg")
                            .size(u(15.))
                            .text_color(rgb(if pinned {
                                crate::theme().on_secondary_container
                            } else {
                                crate::theme().on_surface_variant
                            })),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.store
                            .update(cx, |s, cx| s.edit_prefs(cx, |p| p.toggle_pin(&pkg_pin)));
                    })),
            );
            let (pkg_set, id_set) = (pkg.clone(), id.clone());
            actions = actions.child(
                small_button(
                    SharedString::from(format!("src-settings-{id}")),
                    "Settings",
                    false,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.open_settings(&pkg_set, &id_set, cx);
                })),
            );
            let id_disable = id.clone();
            actions = actions.child(
                small_button(
                    SharedString::from(format!("src-disable-{id}")),
                    "Disable",
                    false,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.store.update(cx, |s, cx| {
                        s.edit_prefs(cx, |p| p.set_source_disabled(&id_disable, true))
                    });
                })),
            );
        }

        row.child(actions).into_any_element()
    }

    fn disabled_row(
        &mut self,
        s: &SourceInfo,
        icon_url: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let icon_dir = self.registry.read(cx).data_dir().to_path_buf();
        let image = self.icons.get(
            &self.cache,
            Some(Fetch::Icon(icon_dir)),
            icon_url,
            |this: &mut Sources| &mut this.icons,
            cx,
        );
        let icon = self.source_icon(&s.name, image, 32.);
        let (id, pkg) = (s.id.clone(), s.pkg.clone());
        let lang_tag = if s.lang.is_empty() {
            String::new()
        } else {
            s.lang.to_uppercase()
        };
        let rating_tag = match self.store.read(cx).prefs().effective_source_rating(&id) {
            crate::store::SourceRating::Normal => "",
            crate::store::SourceRating::Mixed => "MIXED",
            crate::store::SourceRating::Nsfw => "18+",
        };

        div()
            .id(SharedString::from(format!("source-disabled-{}", s.id)))
            .w_full()
            .px(u(14.))
            .py(u(9.))
            .rounded(u(12.))
            .border_1()
            .border_color(rgb(crate::theme().outline_variant))
            .bg(rgb(crate::theme().surface_container))
            .opacity(0.75)
            .flex()
            .items_center()
            .gap(u(12.))
            .child(icon)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(u(8.))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(s.name.clone()),
                    )
                    .when(!lang_tag.is_empty(), |d| {
                        d.child(
                            div()
                                .flex_none()
                                .px(u(6.))
                                .py(u(1.))
                                .rounded(u(4.))
                                .border_1()
                                .border_color(rgb(crate::theme().outline))
                                .font_family(crate::fonts::mono())
                                .text_size(u(10.5))
                                .text_color(rgb(crate::theme().on_surface_variant))
                                .child(lang_tag),
                        )
                    })
                    .when(!rating_tag.is_empty(), |d| {
                        d.child(
                            div()
                                .flex_none()
                                .px(u(6.))
                                .py(u(1.))
                                .rounded(u(4.))
                                .border_1()
                                .border_color(rgb(crate::theme().outline))
                                .font_family(crate::fonts::mono())
                                .text_size(u(10.5))
                                .text_color(rgb(crate::theme().primary_text))
                                .child(rating_tag),
                        )
                    }),
            )
            .child({
                let id_set = id.clone();
                small_button(
                    SharedString::from(format!("src-disabled-settings-{id}")),
                    "Settings",
                    false,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_settings(&pkg, &id_set, cx);
                }))
            })
            .child(
                small_button(
                    SharedString::from(format!("src-enable-{id}")),
                    "Enable",
                    true,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.store.update(cx, |s, cx| {
                        s.edit_prefs(cx, |p| p.set_source_disabled(&id, false))
                    });
                })),
            )
            .into_any_element()
    }
}

impl Render for Sources {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.search.read(cx).text.clone();
        let filtering = !query.trim().is_empty();

        let (all_browsable, disabled, pins, icon_map) = {
            let registry = self.registry.read(cx);
            let store = self.store.read(cx);
            let prefs = store.prefs();
            let browsable = registry.browsable(store);
            let mut disabled: Vec<SourceInfo> = registry
                .sources
                .iter()
                .filter(|s| {
                    prefs.disabled_sources.contains(&s.id) && !registry.untrusted.contains(&s.pkg)
                })
                .cloned()
                .collect();
            disabled.sort_by_cached_key(|s| s.name.to_lowercase());
            (
                browsable,
                disabled,
                prefs.pinned.clone(),
                icon_urls(registry),
            )
        };

        let all_order: Vec<String> = all_browsable.iter().map(|s| s.id.clone()).collect();
        let pinned: Vec<SourceInfo> = all_browsable
            .iter()
            .filter(|s| {
                s.id != crate::local::ID && pins.contains(&s.pkg) && matches_filter(s, &query)
            })
            .cloned()
            .collect();
        let regular: Vec<SourceInfo> = all_browsable
            .iter()
            .filter(|s| {
                (s.id == crate::local::ID || !pins.contains(&s.pkg)) && matches_filter(s, &query)
            })
            .cloned()
            .collect();
        let disabled_shown: Vec<SourceInfo> = disabled
            .iter()
            .filter(|s| matches_filter(s, &query))
            .cloned()
            .collect();

        let pinned_ids: Vec<String> = pinned.iter().map(|s| s.id.clone()).collect();
        let regular_reorder_ids: Vec<String> = regular
            .iter()
            .filter(|s| s.id != crate::local::ID)
            .map(|s| s.id.clone())
            .collect();

        let pinned_rows: Vec<AnyElement> = pinned
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let url = icon_map
                    .get(&s.pkg)
                    .filter(|u| !u.is_empty())
                    .map(String::as_str);
                let can_reorder = !filtering && pinned.len() > 1;
                self.enabled_row(
                    s,
                    url,
                    true,
                    can_reorder,
                    i > 0,
                    i + 1 < pinned.len(),
                    &pinned_ids,
                    &all_order,
                    cx,
                )
            })
            .collect();

        let regular_rows: Vec<AnyElement> = regular
            .iter()
            .map(|s| {
                let url = icon_map
                    .get(&s.pkg)
                    .filter(|u| !u.is_empty())
                    .map(String::as_str);
                let pos = regular_reorder_ids.iter().position(|id| id == &s.id);
                let is_local = s.id == crate::local::ID;
                let can_reorder = !filtering && !is_local && regular_reorder_ids.len() > 1;
                let can_up = pos.is_some_and(|p| p > 0);
                let can_down = pos.is_some_and(|p| p + 1 < regular_reorder_ids.len());
                self.enabled_row(
                    s,
                    url,
                    false,
                    can_reorder,
                    can_up,
                    can_down,
                    &regular_reorder_ids,
                    &all_order,
                    cx,
                )
            })
            .collect();

        let disabled_rows: Vec<AnyElement> = disabled_shown
            .iter()
            .map(|s| {
                let url = icon_map
                    .get(&s.pkg)
                    .filter(|u| !u.is_empty())
                    .map(String::as_str);
                self.disabled_row(s, url, cx)
            })
            .collect();

        let note = match disabled.len() {
            0 => format!("{} ACTIVE", all_browsable.len()),
            n => format!("{} ACTIVE · {n} DISABLED", all_browsable.len()),
        };

        let section_label = |text: &'static str| {
            div()
                .pb(u(8.))
                .text_size(u(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(crate::theme().on_surface_faint))
                .child(text)
        };

        let has_pinned = !pinned_rows.is_empty();
        let has_regular = !regular_rows.is_empty();

        let body = div()
            .id("sources-scroll")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .px(u(crate::page_pad()))
            .pb(u(32.))
            .flex()
            .flex_col()
            .gap(u(20.))
            .when(has_pinned, |d| {
                d.child(div().flex().flex_col().gap(u(8.)).child(section_label("PINNED")).children(pinned_rows))
            })
            .when(has_regular, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(u(8.))
                        .when(has_pinned, |d| d.child(section_label("SOURCES")))
                        .children(regular_rows),
                )
            })
            .when(!has_pinned && !has_regular, |d| {
                d.child(
                    div()
                        .p(u(32.))
                        .rounded(u(12.))
                        .border_1()
                        .border_color(rgb(crate::theme().outline_variant))
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap(u(12.))
                        .child(div().text_color(rgb(crate::theme().on_surface_variant)).child(if filtering {
                            "No matching sources."
                        } else {
                            "No sources enabled yet. Install an extension to start browsing."
                        }))
                        .when(!filtering, |d| {
                            d.child(small_button("src-empty-ext", "Open Extensions", true).on_click(cx.listener(|_, _, _, cx| cx.emit(OpenExtensions))))
                        }),
                )
            })
            .when(!disabled_rows.is_empty(), |d| {
                d.child(div().flex().flex_col().gap(u(8.)).child(section_label("DISABLED")).children(disabled_rows))
            });

        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .child(
                div()
                    .px(u(crate::page_pad()))
                    .pt(u(28.))
                    .pb(u(16.))
                    .flex()
                    .flex_wrap()
                    .items_end()
                    .gap_4()
                    .child(div().flex_1().min_w_0().child(heading("Sources", note)))
                    .child(div().w(u(240.)).max_w_full().child(self.search.clone()))
                    .child(
                        small_button("src-global-search", "Global search", false)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(OpenGlobalSearch))),
                    )
                    .child(
                        small_button("src-open-ext", "Extensions", false)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(OpenExtensions))),
                    ),
            )
            .child(div().relative().flex_1().min_h_0().child(body).child(
                crate::scrollbar::vertical(
                    "sources-sb",
                    crate::scrollbar::ScrollTarget::Handle(self.scroll.clone()),
                    gpui::px(0.),
                ),
            ))
            .children(self.settings.as_ref().map(|(v, _)| v.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::{display_name, matches_filter, nudge_source, reorder_source};
    use crate::registry::SourceInfo;

    fn src(id: &str, name: &str, lang: &str) -> SourceInfo {
        SourceInfo {
            id: id.into(),
            name: name.into(),
            lang: lang.into(),
            pkg: format!("pkg.{id}"),
            supports_latest: true,
            base_url: String::new(),
        }
    }

    #[test]
    fn filter_matches_name_or_lang_case_insensitively() {
        let dex = src("1", "MangaDex", "en");
        let comick = src("2", "Comick", "ja");
        assert!(matches_filter(&dex, ""));
        assert!(matches_filter(&dex, "  dex "));
        assert!(matches_filter(&comick, "JA"));
        assert!(!matches_filter(&dex, "weeb"));
    }

    #[test]
    fn display_name_omits_default_or_english_language() {
        assert_eq!(display_name(&src("1", "MangaDex", "en"), false), "MangaDex");
        assert_eq!(display_name(&src("2", "Comick", "all"), false), "Comick");
        assert_eq!(
            display_name(&src("3", "Rawkuma", "ja"), false),
            "Rawkuma · ja"
        );
    }

    #[test]
    fn komga_visible_name_respects_hide_toggle_and_custom_names() {
        use super::{is_komga_name, visible_name};

        assert!(is_komga_name("Komga"));
        assert!(is_komga_name("Komga (My Manga)"));
        assert!(!is_komga_name("Comick (Unoriginal)"));

        assert_eq!(visible_name("Komga (My Manga)", false), "Komga (My Manga)");
        assert_eq!(visible_name("Komga (My Manga)", true), "My Manga");
        assert_eq!(visible_name("Komga (Main (HD))", true), "Main (HD)");
        assert_eq!(visible_name("Komga (2)", true), "Komga (2)");
        assert_eq!(visible_name("Komga", true), "Komga");
        assert_eq!(visible_name("Komga (   )", true), "Komga (   )");
        assert_eq!(
            visible_name("Comick (Unoriginal)", true),
            "Comick (Unoriginal)"
        );
        assert_eq!(
            display_name(&src("k1", "Komga (Comics)", "all"), true),
            "Comics"
        );
        assert_eq!(
            display_name(&src("k2", "Komga (Comics)", "ja"), true),
            "Comics · ja"
        );
    }

    #[test]
    fn reorder_and_nudge_update_source_positions() {
        let order = vec![
            "local".into(),
            "p1".into(),
            "p2".into(),
            "s1".into(),
            "s2".into(),
        ];
        assert_eq!(
            reorder_source(&order, "p1", "p2"),
            vec!["local", "p2", "p1", "s1", "s2"]
        );

        let group = vec!["s1".into(), "s2".into()];
        assert_eq!(
            nudge_source(&order, &group, "s2", -1),
            vec!["local", "p1", "p2", "s2", "s1"]
        );
        // Out-of-bounds nudge inside group leaves order unchanged.
        assert_eq!(nudge_source(&order, &group, "s1", -1), order);
        assert_eq!(nudge_source(&order, &group, "s2", 1), order);
    }
}
