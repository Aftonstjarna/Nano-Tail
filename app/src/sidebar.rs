//! The left rail: reading views, your sources, and the app's own pages. Collapses to short labels.

use crate::store::SyncStatus;
use crate::*;
use gpui::{Animation, AnimationExt};

struct Tip(SharedString);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().px(u(8.)).py(u(4.)).rounded(u(6.)).bg(rgb(crate::theme().surface_container_high)).border_1().border_color(rgb(crate::theme().outline)).text_size(u(12.)).text_color(rgb(crate::theme().on_surface)).child(self.0.clone())
    }
}

/// A row with a short label that stays when collapsed and a long one that hides.
fn item(id: impl Into<gpui::ElementId>, short: AnyElement, label: SharedString, on: bool, narrow: bool) -> gpui::Stateful<gpui::Div> {
    let tip = label.clone();
    let touch = crate::density() == crate::store::Density::Touch;
    let rail = narrow && touch;
    div()
        .id(id)
        .flex_none()
        .h(u(crate::touch_target()))
        .rounded(u(if rail { 12. } else { 7. }))
        .flex()
        .items_center()
        .cursor_pointer()
        .when(rail, |d| {
            d.flex_col()
                .justify_center()
                .gap(u(2.))
                .px(u(4.))
                .text_color(rgb(if on { crate::theme().on_secondary_container } else { crate::theme().body }))
                .when(on, |d| d.bg(rgb(crate::theme().secondary_container)).font_weight(FontWeight::MEDIUM))
        })
        .when(!rail, |d| {
            d.px(u(10.))
                .gap(u(10.))
                .when(narrow, |d| d.justify_center().px_0())
                .text_color(rgb(if on { crate::theme().on_surface } else { crate::theme().body }))
                .when(on, |d| d.bg(rgb(crate::theme().surface_container_high)).font_weight(FontWeight::MEDIUM))
        })
        .when(!on, |d| d.hover(|s| s.bg(rgb(crate::theme().surface_container_highest))))
        .child(short)
        .when(rail, |d| {
            d.child(div().w_full().text_center().text_size(u(11.)).truncate().child(label.clone()))
        })
        .when(!narrow, |d| d.child(div().flex_1().min_w_0().truncate().child(label)))
        .when(narrow && !touch, |d| d.tooltip(move |_, cx| cx.new(|_| Tip(tip.clone())).into()))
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
            self.changed = old.iter().filter(|p| !pins.contains(p)).chain(pins.iter().filter(|p| !old.contains(p))).cloned().collect();
            self.from = rows.iter().filter_map(|(k, y)| Some((k.clone(), self.at.get(k)? - y))).collect();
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
        let lifted = dy != 0. && self.changed.iter().any(|p| p == pkg) && self.since.is_some_and(|t| t.elapsed() + std::time::Duration::from_millis(40) < MOVE);
        let moving = div()
            .flex_none()
            .relative()
            .rounded(u(7.))
            .when(lifted, |d| d.bg(rgb(bg)))
            .child(row)
            .with_animation(SharedString::from(format!("move-{key}-{}", self.moves)), Animation::new(MOVE).with_easing(gpui::ease_in_out), move |d, t| d.top(u(dy * (1. - t))));
        if lifted { gpui::deferred(moving).with_priority(1).into_any_element() } else { moving.into_any_element() }
    }
}

fn ja(text: &'static str, icon: &'static str, on: bool, narrow: bool, icons: bool) -> AnyElement {
    let color = if on { crate::theme().on_surface } else if narrow { crate::theme().on_surface_variant } else { crate::theme().on_surface_faint };
    let slot = div()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .when(!narrow, |d| d.w(u(26.)));
    if icons {
        return slot
            .child(gpui::svg().path(icon).size(u(if narrow { 18. } else { 16. })).text_color(rgb(color)))
            .into_any_element();
    }
    slot.font_family(CJK)
        .text_size(u(if narrow { 12. } else { 11. }))
        .text_color(rgb(color))
        .child(text)
        .into_any_element()
}

fn label(text: &'static str) -> impl IntoElement {
    div().flex_none().px(u(10.)).pb(u(6.)).text_size(u(12.)).font_weight(FontWeight::MEDIUM).text_color(rgb(crate::theme().on_surface_faint)).child(text)
}

impl Root {
    pub(crate) fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        let on = !self.store.read(cx).prefs().sidebar_collapsed;
        self.store.update(cx, |s, cx| s.edit_prefs(cx, |p| p.sidebar_collapsed = on));
        self.sidebar_moves += 1;
        cx.notify();
    }

    pub(crate) fn sidebar(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let narrow = self.store.read(cx).prefs().sidebar_collapsed;
        let tab_icons = self.store.read(cx).prefs().sidebar_icons;
        let in_screen = self.migrate.is_none();
        let updates_badge = if self.store.read(cx).prefs().hide_updates_badge { 0 } else { self.updates_count };
        let nav = |tab: Tab, jp: &'static str, icon: &'static str, en: &'static str, badge: usize, cx: &mut Context<Self>| {
            let on = in_screen && (self.tab == tab || (tab == Tab::Sources && self.tab == Tab::Browse));
            let mut row = item(en, ja(jp, icon, on, narrow, tab_icons), en.into(), on, narrow);
            if badge > 0 {
                let text = if badge > 99 { "99+".to_string() } else { badge.to_string() };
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
                    row = row.relative().child(div().absolute().top(u(3.)).right(u(3.)).child(pill));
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
                    icon_color: if narrow { crate::theme().on_surface_variant } else { crate::theme().on_surface_faint },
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

        let touch = crate::density() == crate::store::Density::Touch;
        let search = div()
            .id("side-search")
            .flex_none()
            .h(u(if touch { 44. } else { 34. }))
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
                    div().font_family(crate::fonts::mono()).text_size(u(11.)).text_color(rgb(crate::theme().on_surface_faint)).px(u(5.)).border_1().border_color(rgb(crate::theme().outline)).rounded(u(4.)).child(if cfg!(target_os = "macos") { "⌘K" } else { "Ctrl K" }),
                )
            })
            .on_click(cx.listener(|this, _, window, cx| this.open_palette(window, cx)));

        let brand = div()
            .flex()
            .items_center()
            .justify_between()
            .when(narrow, |d| d.flex_col().gap(u(10.)))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap_2()
                    .when(!narrow, |d| d.px(u(8.)))
                    .child(div().font_family(CJK).font_weight(FontWeight::BLACK).text_size(u(22.)).text_color(rgb(crate::theme().primary)).child("読"))
                    .when(!narrow, |d| d.child(div().font_family(crate::fonts::display()).font_weight(FontWeight::BLACK).text_size(u(24.)).child("NANO"))),
            )
            .child(
                div()
                    .id("collapse")
                    .size(u(if touch { 40. } else { 28. }))
                    .rounded(u(7.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(crate::theme().surface_container_highest)))
                    .child(gpui::svg().path("icons/sidebar.svg").size(u(16.)).text_color(rgb(crate::theme().on_surface_faint)))
                    .tooltip(move |_, cx| {
                        let key = if cfg!(target_os = "macos") { "⌘\\" } else { "Ctrl \\" };
                        cx.new(|_| Tip(format!("{} sidebar ({key})", if narrow { "Expand" } else { "Collapse" }).into())).into()
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_sidebar(cx))),
            );

        let (from, to) = if narrow { (crate::sidebar_wide(), crate::sidebar_narrow()) } else { (crate::sidebar_narrow(), crate::sidebar_wide()) };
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
            .gap(u(18.))
            .px(u(12.))
            .pt(u(18.))
            .pb(u(14.))
            .child(brand)
            .child(search)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(u(2.))
                    .when(!narrow, |d| d.child(label("Reading")))
                    .child(nav(Tab::Library, "書庫", "icons/nav-library.svg", "Library", 0, cx))
                    .child(nav(Tab::Updates, "新着", "icons/nav-updates.svg", "Updates", updates_badge, cx))
                    .child(nav(Tab::History, "履歴", "icons/nav-history.svg", "History", 0, cx))
                    .child(nav(Tab::Saved, "取得", "icons/nav-downloaded.svg", "Downloaded", 0, cx))
                    .child(nav(Tab::Sources, "出典", "icons/nav-sources.svg", "Sources", 0, cx)),
            )
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(u(2.))
                    .child(nav(Tab::Downloads, "保存", "icons/nav-downloads.svg", "Downloads", 0, cx))
                    .child(nav(Tab::Extensions, "拡張", "icons/nav-extensions.svg", "Extensions", 0, cx))
                    .child(nav(Tab::Settings, "設定", "icons/nav-settings.svg", "Settings", 0, cx)),
            )
            .child({
                let incognito = self.store.read(cx).prefs().incognito;
                let incognito_btn = div()
                    .id("side-incognito")
                    .flex_none()
                    .h(u(if touch { 38. } else { 32. }))
                    .px(u(10.))
                    .when(narrow, |d| d.justify_center().px_0())
                    .rounded(u(8.))
                    .border_1()
                    .border_color(rgb(if incognito { crate::theme().primary } else { crate::theme().outline_variant }))
                    .when(incognito, |d| d.bg(rgb(crate::theme().secondary_container)))
                    .flex()
                    .items_center()
                    .gap(u(8.))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(crate::theme().surface_container_highest)))
                    .child(
                        gpui::svg()
                            .path("icons/nav-incognito.svg")
                            .size(u(if narrow { 18. } else { 16. }))
                            .flex_none()
                            .text_color(rgb(if incognito {
                                crate::theme().on_secondary_container
                            } else if narrow {
                                crate::theme().on_surface_variant
                            } else {
                                crate::theme().on_surface_faint
                            })),
                    )
                    .when(!narrow, |d| {
                        d.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(u(13.))
                                .font_weight(if incognito { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                                .text_color(rgb(if incognito { crate::theme().on_secondary_container } else { crate::theme().body }))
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
                            cx.new(|_| Tip(if incognito { "Incognito: ON" } else { "Incognito: OFF" }.into())).into()
                        })
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.store.update(cx, |s, cx| s.edit_prefs(cx, |p| p.incognito = !p.incognito));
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
                            |svg, t| svg.with_transformation(gpui::Transformation::rotate(gpui::radians(-std::f32::consts::TAU * t))),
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
                        .h(u(if touch { 38. } else { 32. }))
                        .px(u(10.))
                        .when(narrow, |d| d.justify_center().px_0())
                        .rounded(u(8.))
                        .border_1()
                        .border_color(rgb(s.border_color))
                        .when(s.syncing, |d| d.bg(rgb(crate::theme().surface_container_high)))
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
                                    .font_weight(if s.syncing || s.failed { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                                    .text_color(rgb(if s.syncing || s.failed { crate::theme().on_surface } else { crate::theme().body }))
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
                    .gap(u(8.))
                    .child(incognito_btn)
                    .children(sync_btn)
            })
            .with_animation(("sidebar", self.sidebar_moves), Animation::new(SLIDE).with_easing(gpui::ease_out_quint()), move |d, t| {
                let w = from + (to - from) * t;
                set_sidebar_width(w);
                d.w(u(w))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::Reflow;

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
}
