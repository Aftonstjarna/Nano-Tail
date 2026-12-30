//! The left rail: reading views, your sources, and the app's own pages. Collapses to short labels.

use crate::store::SyncStatus;
use crate::*;
use gpui::{Animation, AnimationExt, AnimationPhase, SpringAnimation, SpringConfig};

struct Tip(SharedString);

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

#[derive(Clone, Copy, Debug, PartialEq)]
struct SidebarMetrics {
    item_h: f32,
    search_h: f32,
    collapse_size: f32,
    footer_h: f32,
    footer_gap: f32,
    section_gap: f32,
    pad_x: f32,
    pad_top: f32,
    pad_bottom: f32,
    brand_narrow_gap: f32,
    label_pb: f32,
}

impl SidebarMetrics {
    #[cfg(test)]
    fn min_content_height(self, narrow: bool) -> f32 {
        let brand_h = if narrow {
            22. + self.brand_narrow_gap + self.collapse_size
        } else {
            self.collapse_size.max(24.)
        };
        let label_h = if narrow { 0. } else { 16. + self.label_pb };
        let reading_h = 5. * self.item_h + 4. * 2.;
        let system_h = 3. * self.item_h + 2. * 2.;
        let footer_h = 2. * self.footer_h + self.footer_gap;
        self.pad_top
            + self.pad_bottom
            + brand_h
            + self.search_h
            + label_h
            + reading_h
            + system_h
            + footer_h
            + 4. * self.section_gap
    }
}

fn sidebar_metrics(density: crate::store::Density, narrow: bool) -> SidebarMetrics {
    match density {
        crate::store::Density::Touch7 => SidebarMetrics {
            item_h: if narrow { 40. } else { 36. },
            search_h: 36.,
            collapse_size: 34.,
            footer_h: 34.,
            footer_gap: 6.,
            section_gap: 8.,
            pad_x: 10.,
            pad_top: 10.,
            pad_bottom: 10.,
            brand_narrow_gap: 6.,
            label_pb: 3.,
        },
        crate::store::Density::Touch => SidebarMetrics {
            item_h: 48.,
            search_h: 44.,
            collapse_size: 40.,
            footer_h: 38.,
            footer_gap: 8.,
            section_gap: 18.,
            pad_x: 12.,
            pad_top: 18.,
            pad_bottom: 14.,
            brand_narrow_gap: 10.,
            label_pb: 6.,
        },
        crate::store::Density::Classic => SidebarMetrics {
            item_h: 32.,
            search_h: 34.,
            collapse_size: 28.,
            footer_h: 32.,
            footer_gap: 8.,
            section_gap: 18.,
            pad_x: 12.,
            pad_top: 18.,
            pad_bottom: 14.,
            brand_narrow_gap: 10.,
            label_pb: 6.,
        },
    }
}

/// A row with a short label that stays when collapsed and a long one that hides.
fn item(
    id: impl Into<gpui::ElementId>,
    short: AnyElement,
    label: SharedString,
    on: bool,
    narrow: bool,
    item_h: f32,
    icons: bool,
) -> gpui::Stateful<gpui::Div> {
    let tip = label.clone();
    let touch = crate::density().is_touch();
    let rail = narrow && touch;
    div()
        .id(id)
        .flex_none()
        .h(u(item_h))
        .rounded(u(if rail { 12. } else { 7. }))
        .flex()
        .items_center()
        .cursor_pointer()
        .when(rail, |d| {
            d.flex_col()
                .justify_center()
                .gap(u(2.))
                .px(u(4.))
                .text_color(rgb(if on {
                    crate::theme().on_secondary_container
                } else {
                    crate::theme().body
                }))
                .when(on, |d| {
                    d.bg(rgb(crate::theme().secondary_container))
                        .font_weight(FontWeight::MEDIUM)
                })
        })
        .when(!rail, |d| {
            d.px(u(10.))
                .gap(u(if icons { 8. } else { 10. }))
                .when(narrow, |d| d.justify_center().px_0())
                .text_color(rgb(if on {
                    crate::theme().on_surface
                } else {
                    crate::theme().body
                }))
                .when(on, |d| {
                    d.bg(rgb(crate::theme().surface_container_high))
                        .font_weight(FontWeight::MEDIUM)
                })
        })
        .when(!on, |d| {
            d.hover(|s| s.bg(rgb(crate::theme().surface_container_highest)))
        })
        .child(short)
        .when(rail, |d| {
            d.child(
                div()
                    .w_full()
                    .text_center()
                    .text_size(u(11.))
                    .truncate()
                    .child(label.clone()),
            )
        })
        .when(!narrow, |d| {
            d.child(div().flex_1().min_w_0().truncate().child(label))
        })
        .when(narrow && !touch, |d| {
            d.tooltip(move |_, cx| cx.new(|_| Tip(tip.clone())).into())
        })
}

const MOVE: std::time::Duration = std::time::Duration::from_millis(320);

/// Remembers where rows sat last frame so a pin change can slide them from there
#[derive(Default)]
pub(crate) struct Reflow {
    pins: Option<Vec<String>>,
    at: std::collections::HashMap<String, f32>,
    from: std::collections::HashMap<String, f32>,
    changed: Vec<String>,
    moves: usize,
    since: Option<std::time::Instant>,
}

impl Reflow {
    pub(crate) fn step(&mut self, pins: &[String], rows: impl IntoIterator<Item = (String, f32)>) {
        let rows: std::collections::HashMap<String, f32> = rows.into_iter().collect();
        if let Some(old) = self.pins.as_ref().filter(|old| old.as_slice() != pins) {
            self.changed = old
                .iter()
                .filter(|p| !pins.contains(p))
                .chain(pins.iter().filter(|p| !old.contains(p)))
                .cloned()
                .collect();
            self.from = rows
                .iter()
                .filter_map(|(k, y)| Some((k.clone(), self.at.get(k)? - y)))
                .collect();
            self.moves += 1;
            self.since = Some(std::time::Instant::now());
        } else if self.since.is_some_and(|t| t.elapsed() > MOVE) {
            // A row drawn again later must not replay the slide
            self.from.clear();
        }
        self.pins = Some(pins.to_vec());
        self.at = rows;
    }

    /// The row that was just pinned or unpinned travels above the others on a solid background
    pub(crate) fn slide(&self, key: &str, pkg: &str, bg: u32, row: AnyElement) -> AnyElement {
        let dy = self.from.get(key).copied().unwrap_or(0.);
        // Ends a little early so the row is back in the list, and clipped by it, when the slide stops
        let lifted = dy != 0.
            && self.changed.iter().any(|p| p == pkg)
            && self
                .since
                .is_some_and(|t| t.elapsed() + std::time::Duration::from_millis(40) < MOVE);
        let moving = div()
            .flex_none()
            .relative()
            .rounded(u(7.))
            .when(lifted, |d| d.bg(rgb(bg)))
            .child(row)
            .with_animation(
                SharedString::from(format!("move-{key}-{}", self.moves)),
                Animation::new(MOVE).with_easing(gpui::ease_in_out),
                move |d, t| d.top(u(dy * (1. - t))),
            );
        if lifted {
            gpui::deferred(moving).with_priority(1).into_any_element()
        } else {
            moving.into_any_element()
        }
    }
}

fn ja(text: &'static str, icon: &'static str, on: bool, narrow: bool, icons: bool) -> AnyElement {
    let color = if on {
        crate::theme().on_surface
    } else if narrow {
        crate::theme().on_surface_variant
    } else {
        crate::theme().on_surface_faint
    };
    let slot = div()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .when(!narrow && !icons, |d| d.w(u(26.)));
    if icons {
        return slot
            .child(
                gpui::svg()
                    .path(icon)
                    .size(u(if narrow { 18. } else { 16. }))
                    .text_color(rgb(color)),
            )
            .into_any_element();
    }
    slot.font_family(CJK)
        .text_size(u(if narrow { 12. } else { 11. }))
        .text_color(rgb(color))
        .child(text)
        .into_any_element()
}

/// Settles in about 0.7 seconds without a bounce
const TIP: SpringConfig = SpringConfig::new(144., 24., 1.);

/// How far down the hat sits and its tilt in degrees
fn hat(on: bool, t: f32) -> (f32, f32) {
    let stops: &[(f32, f32, f32)] = if on {
        // Lifts, dips too far, then rests on the glasses
        &[
            (0., -1., 0.),
            (0.79, -4., 7.),
            (0.98, 4., -11.),
            (1., 3., -8.),
        ]
    } else {
        &[(0., -1., 0.), (1., 3., -8.)]
    };
    let i = stops[1..stops.len() - 1]
        .iter()
        .take_while(|s| s.0 < t)
        .count();
    let (a, b) = (stops[i], stops[i + 1]);
    let k = (t - a.0) / (b.0 - a.0);
    (a.1 + (b.1 - a.1) * k, a.2 + (b.2 - a.2) * k)
}

/// The hat and glasses, drawn part way between off and on
pub(crate) fn spy(on: bool, t: f32, color: gpui::Rgba, size: f32) -> gpui::Div {
    let (drop, tilt) = hat(on, t);
    let layer = |path: &'static str| {
        gpui::svg()
            .path(path)
            .absolute()
            .top_0()
            .left_0()
            .size(u(size))
            .text_color(color)
    };
    let tip = gpui::Transformation::translate(gpui::point(px(0.), u(drop * size / 24.)))
        .with_rotation(gpui::radians(tilt.to_radians()));
    div()
        .relative()
        .flex_none()
        .size(u(size))
        .child(layer("icons/spy-hat.svg").with_transformation(tip))
        .child(layer("icons/spy-glasses.svg"))
        .child(layer("icons/spy-lenses.svg").opacity(((t - 0.9) * 10.).max(0.)))
}

fn label(text: &'static str, pb: f32) -> impl IntoElement {
    div()
        .flex_none()
        .px(u(10.))
        .pb(u(pb))
        .text_size(u(12.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(crate::theme().on_surface_faint))
        .child(text)
}

impl Root {
    pub(crate) fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        let on = !self.store.read(cx).prefs().sidebar_collapsed;
        self.store
            .update(cx, |s, cx| s.edit_prefs(cx, |p| p.sidebar_collapsed = on));
        self.sidebar_moves += 1;
        cx.notify();
    }

    pub(crate) fn sidebar(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let narrow = self.store.read(cx).prefs().sidebar_collapsed;
        let tab_icons = self.store.read(cx).prefs().sidebar_icons;
        let in_screen = self.migrate.is_none();
        let updates_badge = if self.store.read(cx).prefs().hide_updates_badge {
            0
        } else {
            self.updates_count
        };
        let metrics = sidebar_metrics(crate::density(), narrow);
        let nav = |tab: Tab,
                   jp: &'static str,
                   icon: &'static str,
                   en: &'static str,
                   badge: usize,
                   cx: &mut Context<Self>| {
            let on =
                in_screen && (self.tab == tab || (tab == Tab::Sources && self.tab == Tab::Browse));
            let mut row = item(
                en,
                ja(jp, icon, on, narrow, tab_icons),
                en.into(),
                on,
                narrow,
                metrics.item_h,
                tab_icons,
            );
            if badge > 0 {
                let text = if badge > 99 {
                    "99+".to_string()
                } else {
                    badge.to_string()
                };
                let pill = div()
                    .flex_none()
                    .h(u(if narrow { 16. } else { 18. }))
                    .min_w(u(if narrow { 16. } else { 18. }))
                    .px(u(if narrow { 4. } else { 6. }))
                    .rounded_full()
                    .bg(rgb(crate::theme().primary))
                    .flex()
                    .items_center()
                    .justify_center()
                    .font_family(crate::fonts::mono())
                    .text_size(u(if narrow { 9.5 } else { 10.5 }))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(crate::theme().background))
                    .child(text);
                if narrow {
                    row = row
                        .relative()
                        .child(div().absolute().top(u(3.)).right(u(3.)).child(pill));
                } else {
                    row = row.child(pill);
                }
            }
            row.on_click(cx.listener(move |this, _, window, cx| this.show(tab, window, cx)))
        };

        struct SyncButton {
            icon: &'static str,
            icon_color: u32,
            border_color: u32,
            text: String,
            tip: String,
            syncing: bool,
            run: u64,
            failed: bool,
            hover_sync: bool,
        }
        let sync = {
            let store = self.store.read(cx);
            let cfg = store.sync_config();
            let configured = !cfg.host.is_empty() && !cfg.key.is_empty() && cfg.options.can_sync();
            let sync_run = store.sync_run;
            match &store.sync_status {
                SyncStatus::Idle if configured => Some(SyncButton {
                    icon: "icons/sync.svg",
                    icon_color: if narrow {
                        crate::theme().on_surface_variant
                    } else {
                        crate::theme().on_surface_faint
                    },
                    border_color: crate::theme().outline_variant,
                    text: "Sync now".to_string(),
                    tip: "Click to sync now".to_string(),
                    syncing: false,
                    run: sync_run,
                    failed: false,
                    hover_sync: false,
                }),
                SyncStatus::Idle => None,
                SyncStatus::Syncing(stage) => Some(SyncButton {
                    icon: "icons/sync.svg",
                    icon_color: crate::theme().warning,
                    border_color: crate::theme().warning,
                    text: (*stage).to_string(),
                    tip: (*stage).to_string(),
                    syncing: true,
                    run: sync_run,
                    failed: false,
                    hover_sync: false,
                }),
                SyncStatus::Done(ms) => {
                    let text = format!("Synced {}", store::ago(*ms, store::now_ms()));
                    let tip = format!("{text} · Click to sync now");
                    Some(SyncButton {
                        icon: "icons/sync-done.svg",
                        icon_color: crate::theme().success,
                        border_color: crate::theme().outline_variant,
                        text,
                        tip,
                        syncing: false,
                        run: sync_run,
                        failed: false,
                        hover_sync: true,
                    })
                }
                SyncStatus::Failed(err) => {
                    let tip = if err.trim().is_empty() {
                        "Sync failed · Click to retry".to_string()
                    } else {
                        format!("Sync failed: {err} · Click to retry")
                    };
                    Some(SyncButton {
                        icon: "icons/sync-error.svg",
                        icon_color: crate::theme().primary,
                        border_color: crate::theme().primary,
                        text: "Sync failed".to_string(),
                        tip,
                        syncing: false,
                        run: sync_run,
                        failed: true,
                        hover_sync: true,
                    })
                }
            }
        };

        let search = div()
            .id("side-search")
            .flex_none()
            .h(u(metrics.search_h))
            .px(u(10.))
            .rounded(u(8.))
            .border_1()
            .border_color(rgb(crate::theme().outline))
            .bg(rgb(crate::theme().surface_container_high))
            .flex()
            .items_center()
            .gap(u(8.))
            .when(narrow, |d| d.justify_center().px_0())
            .text_color(rgb(crate::theme().on_surface_variant))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(crate::theme().surface_container_highest)))
            .child(search_icon())
            .when(!narrow, |d| {
                d.child(div().flex_1().child("Search")).child(
                    div()
                        .font_family(crate::fonts::mono())
                        .text_size(u(11.))
                        .text_color(rgb(crate::theme().on_surface_faint))
                        .px(u(5.))
                        .border_1()
                        .border_color(rgb(crate::theme().outline))
                        .rounded(u(4.))
                        .child(if cfg!(target_os = "macos") {
                            "⌘K"
                        } else {
                            "Ctrl K"
                        }),
                )
            })
            .on_click(cx.listener(|this, _, window, cx| this.open_palette(window, cx)));

        let brand = div()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .when(narrow, |d| d.flex_col().gap(u(metrics.brand_narrow_gap)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(u(8.))
                    .when(!narrow, |d| d.pl(u(8.)).pr(u(4.)).min_w_0())
                    .child(gpui::img("icons/logo.png").size(u(22.)).flex_none())
                    .when(!narrow, |d| {
                        d.child(
                            div()
                                .font_family(crate::fonts::display())
                                .font_weight(FontWeight::BLACK)
                                .text_size(u(24.))
                                .whitespace_nowrap()
                                .child("NANO-TAIL"),
                        )
                    }),
            )
            .child(
                div()
                    .id("collapse")
                    .size(u(metrics.collapse_size))
                    .rounded(u(7.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(crate::theme().surface_container_highest)))
                    .child(
                        gpui::svg()
                            .path("icons/sidebar.svg")
                            .size(u(16.))
                            .text_color(rgb(crate::theme().on_surface_faint)),
                    )
                    .tooltip(move |_, cx| {
                        let key = if cfg!(target_os = "macos") {
                            "⌘\\"
                        } else {
                            "Ctrl \\"
                        };
                        cx.new(|_| {
                            Tip(format!(
                                "{} sidebar ({key})",
                                if narrow { "Expand" } else { "Collapse" }
                            )
                            .into())
                        })
                        .into()
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_sidebar(cx))),
            );

        let (from, to) = if narrow {
            (crate::sidebar_wide(), crate::sidebar_narrow())
        } else {
            (crate::sidebar_narrow(), crate::sidebar_wide())
        };
        // The first frame starts settled, so launching doesn't play the slide.
        let from = if self.sidebar_moves == 0 { to } else { from };
        div()
            .flex_none()
            .overflow_hidden()
            .h_full()
            .bg(rgb(crate::theme().surface_container))
            .border_r_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .flex_col()
            .gap(u(metrics.section_gap))
            .px(u(metrics.pad_x))
            .pt(u(metrics.pad_top))
            .pb(u(metrics.pad_bottom))
            .child(brand)
            .child(search)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(
                        div()
                            .id("sidebar-nav")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.side_scroll)
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .flex_none()
                                    .flex()
                                    .flex_col()
                                    .gap(u(2.))
                                    .when(!narrow, |d| d.child(label("Reading", metrics.label_pb)))
                                    .child(nav(
                                        Tab::Library,
                                        "書庫",
                                        "icons/nav-library.svg",
                                        "Library",
                                        0,
                                        cx,
                                    ))
                                    .child(nav(
                                        Tab::Updates,
                                        "新着",
                                        "icons/nav-updates.svg",
                                        "Updates",
                                        updates_badge,
                                        cx,
                                    ))
                                    .child(nav(
                                        Tab::History,
                                        "履歴",
                                        "icons/nav-history.svg",
                                        "History",
                                        0,
                                        cx,
                                    ))
                                    .child(nav(
                                        Tab::Bookmarks,
                                        "栞",
                                        "icons/bookmark.svg",
                                        "Bookmarks",
                                        0,
                                        cx,
                                    ))
                                    .child(nav(
                                        Tab::Saved,
                                        "取得",
                                        "icons/nav-downloaded.svg",
                                        "Downloaded",
                                        0,
                                        cx,
                                    ))
                                    .child(nav(
                                        Tab::Downloads,
                                        "保存",
                                        "icons/nav-downloads.svg",
                                        "Downloads",
                                        0,
                                        cx,
                                    )),
                            )
                            .child(div().flex_1().min_h(u(metrics.section_gap)))
                            .child(
                                div()
                                    .flex_none()
                                    .flex()
                                    .flex_col()
                                    .gap(u(2.))
                                    .child(nav(
                                        Tab::Sources,
                                        "出典",
                                        "icons/nav-sources.svg",
                                        "Sources",
                                        0,
                                        cx,
                                    ))
                                    .child(nav(
                                        Tab::Extensions,
                                        "拡張",
                                        "icons/nav-extensions.svg",
                                        "Extensions",
                                        0,
                                        cx,
                                    ))
                                    .child(nav(
                                        Tab::Settings,
                                        "設定",
                                        "icons/nav-settings.svg",
                                        "Settings",
                                        0,
                                        cx,
                                    )),
                            ),
                    )
                    .child(crate::scrollbar::vertical(
                        "sidebar-nav",
                        crate::scrollbar::ScrollTarget::Handle(self.side_scroll.clone()),
                        gpui::px(0.),
                    )),
            )
            .child({
                let incognito = self.store.read(cx).prefs().incognito;
                let incognito_btn = div()
                    .id("side-incognito")
                    .flex_none()
                    .h(u(metrics.footer_h))
                    .px(u(10.))
                    .when(narrow, |d| d.justify_center().px_0())
                    .rounded(u(8.))
                    .border_1()
                    .border_color(rgb(if incognito {
                        crate::theme().primary
                    } else {
                        crate::theme().outline_variant
                    }))
                    .when(incognito, |d| d.bg(rgb(crate::theme().secondary_container)))
                    .flex()
                    .items_center()
                    .gap(u(8.))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(crate::theme().surface_container_highest)))
                    .child({
                        let icon_size = if narrow { 20. } else { 18. };
                        let off_color = if narrow {
                            crate::theme().on_surface_variant
                        } else {
                            crate::theme().on_surface_faint
                        };
                        let on_color = crate::theme().on_secondary_container;
                        div().flex_none().with_spring(
                            "incognito-tip",
                            SpringAnimation::new(TIP).to(AnimationPhase::from(incognito)),
                            move |d, phase| {
                                let t = phase.interpolate_clamped(0., 1.);
                                let color =
                                    phase.interpolate_clamped(rgb(off_color), rgb(on_color));
                                d.child(spy(incognito, t, color, icon_size))
                            },
                        )
                    })
                    .when(!narrow, |d| {
                        d.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(u(13.))
                                .font_weight(if incognito {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(rgb(if incognito {
                                    crate::theme().on_secondary_container
                                } else {
                                    crate::theme().body
                                }))
                                .child("Incognito"),
                        )
                        .when(incognito, |d| {
                            d.child(
                                div()
                                    .font_family(crate::fonts::mono())
                                    .text_size(u(10.5))
                                    .text_color(rgb(crate::theme().primary_text))
                                    .child("ON"),
                            )
                        })
                    })
                    .when(narrow, |d| {
                        d.tooltip(move |_, cx| {
                            cx.new(|_| {
                                Tip(if incognito {
                                    "Incognito: ON"
                                } else {
                                    "Incognito: OFF"
                                }
                                .into())
                            })
                            .into()
                        })
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.store
                            .update(cx, |s, cx| s.edit_prefs(cx, |p| p.incognito = !p.incognito));
                        cx.notify();
                    }));

                let sync_btn = sync.map(|s| {
                    let icon = gpui::svg()
                        .path(s.icon)
                        .size(u(if narrow { 18. } else { 16. }))
                        .flex_none()
                        .text_color(rgb(s.icon_color));
                    let icon = if s.syncing {
                        icon.with_animation(
                            ("side-sync-spin", s.run),
                            Animation::new(std::time::Duration::from_millis(900)).repeat(),
                            |svg, t| {
                                svg.with_transformation(gpui::Transformation::rotate(
                                    gpui::radians(-std::f32::consts::TAU * t),
                                ))
                            },
                        )
                        .into_any_element()
                    } else {
                        icon.into_any_element()
                    };
                    let tip = s.tip;
                    div()
                        .id("side-sync")
                        .group("side-sync")
                        .flex_none()
                        .h(u(metrics.footer_h))
                        .px(u(10.))
                        .when(narrow, |d| d.justify_center().px_0())
                        .rounded(u(8.))
                        .border_1()
                        .border_color(rgb(s.border_color))
                        .when(s.syncing, |d| {
                            d.bg(rgb(crate::theme().surface_container_high))
                        })
                        .flex()
                        .items_center()
                        .gap(u(8.))
                        .when(!s.syncing, |d| {
                            d.cursor_pointer()
                                .hover(|st| st.bg(rgb(crate::theme().surface_container_highest)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    crate::sync::run_manual(this.store.clone(), cx);
                                    cx.notify();
                                }))
                        })
                        .tooltip(move |_, cx| cx.new(|_| Tip(tip.clone().into())).into())
                        .child(icon)
                        .when(!narrow, |d| {
                            d.child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(u(12.5))
                                    .font_weight(if s.syncing || s.failed {
                                        FontWeight::MEDIUM
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(rgb(if s.syncing || s.failed {
                                        crate::theme().on_surface
                                    } else {
                                        crate::theme().body
                                    }))
                                    .child(s.text),
                            )
                            .when(s.hover_sync, |d| {
                                d.child(
                                    gpui::svg()
                                        .path("icons/sync.svg")
                                        .size(u(13.))
                                        .flex_none()
                                        .text_color(rgb(crate::theme().on_surface_variant))
                                        .opacity(0.)
                                        .group_hover("side-sync", |st| st.opacity(0.85)),
                                )
                            })
                        })
                });

                div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(u(metrics.footer_gap))
                    .child(incognito_btn)
                    .children(sync_btn)
            })
            .with_animation(
                ("sidebar", self.sidebar_moves),
                Animation::new(SLIDE).with_easing(gpui::ease_out_quint()),
                move |d, t| {
                    let w = from + (to - from) * t;
                    set_sidebar_width(w);
                    d.w(u(w))
                },
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Reflow, hat, sidebar_metrics};
    use crate::store::Density;

    #[test]
    fn rows_slide_from_where_they_were_only_on_a_pin_change() {
        let rows = |a: &str, b: &str| [(a.to_string(), 0.), (b.to_string(), 34.)];
        let mut r = Reflow::default();
        r.step(&[], rows("one", "two"));
        r.step(&[], rows("two", "one"));
        assert!(r.from.is_empty(), "dragging a row doesn't slide");
        r.step(&["one".into()], rows("one", "two"));
        assert_eq!((r.from["one"], r.from["two"]), (34., -34.));
        assert_eq!(r.changed, ["one"]);
    }

    #[test]
    fn touch7_sidebar_fits_720p_height_in_both_modes() {
        let scale = crate::density_scale_for(Density::Touch7);
        for narrow in [false, true] {
            let m = sidebar_metrics(Density::Touch7, narrow);
            let physical_h = m.min_content_height(narrow) * scale;
            assert!(
                physical_h <= 700.,
                "Touch7 sidebar (narrow={narrow}) exceeds 720p budget: {physical_h}px"
            );
            assert!(
                m.item_h * scale >= 40.,
                "nav row too small for touch: {}",
                m.item_h * scale
            );
            assert!(
                m.footer_h * scale >= 40.,
                "footer button too small for touch: {}",
                m.footer_h * scale
            );
            assert!(
                m.search_h * scale >= 40.,
                "search button too small for touch: {}",
                m.search_h * scale
            );
        }

        let touch_m = sidebar_metrics(Density::Touch, false);
        assert_eq!(touch_m.item_h, 48.);
        assert_eq!(touch_m.footer_h, 38.);

        let classic_m = sidebar_metrics(Density::Classic, false);
        assert_eq!(classic_m.item_h, 32.);
        assert_eq!(classic_m.footer_h, 32.);
    }

    #[test]
    fn the_hat_rests_in_the_same_place_either_way() {
        for on in [true, false] {
            assert_eq!(hat(on, 0.), (-1., 0.));
            assert_eq!(hat(on, 1.), (3., -8.));
        }
        assert!(hat(true, 0.79).1 > 6.9, "it lifts before it dips");
    }
}
