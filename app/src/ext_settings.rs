//! An extension's own settings (content rating, image quality, mirrors...), drawn from what it declares.
//! Values live in the host under `source_<id>`, where Mihon keeps them too.

use crate::catalog::{chip, small_button};
use crate::extensions::site_of;
use crate::input::{InputEvent, TextInput};
use crate::registry::Registry;
use crate::store::{SourceRating, Store};
use crate::{Source, u};
use gpui::{
    AnyElement, App, AppContext, Context, Entity, EventEmitter, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, prelude::FluentBuilder, rgb,
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

pub struct Close;

pub(crate) fn source_picker_labels<'a>(
    items: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Vec<String> {
    let entries: Vec<(&str, &str)> = items.into_iter().collect();
    let distinct_langs = entries
        .iter()
        .map(|(_, lang)| *lang)
        .collect::<HashSet<_>>()
        .len();
    let distinct_names = entries
        .iter()
        .map(|(name, _)| *name)
        .collect::<HashSet<_>>()
        .len();
    entries
        .into_iter()
        .map(|(name, lang)| {
            if distinct_langs <= 1 {
                name.to_string()
            } else if distinct_names <= 1 {
                lang.to_string()
            } else {
                format!("{name} ({lang})")
            }
        })
        .collect()
}

pub struct ExtSettings {
    /// One per language or split source instance offered. Each keeps its own settings.
    sources: Vec<Source>,
    picked: usize,
    store: Entity<Store>,
    registry: Entity<Registry>,
    pkg: String,
    shown: Vec<String>,
    /// Off means picking a language uses only that one
    several: bool,
    prefs: Vec<Value>,
    status: SharedString,
    scroll: gpui::ScrollHandle,
    texts: HashMap<String, Entity<TextInput>>,
    /// The setting saved last, and whether it worked
    saved: Option<(String, bool)>,
    /// Whether anything was changed since it opened
    pub changed: bool,
    /// A line under the title
    pub note: SharedString,
    _subs: Vec<Subscription>,
}

impl EventEmitter<Close> for ExtSettings {}

impl ExtSettings {
    /// `site` keeps to one of its sites, `at` starts on a source
    pub fn open(
        registry: &Entity<Registry>,
        store: &Entity<Store>,
        pkg: &str,
        site: Option<&str>,
        at: Option<&str>,
        cx: &mut App,
    ) -> Option<Entity<Self>> {
        let r = registry.read(cx);
        let shown = r.enabled_languages(pkg, store.read(cx));
        let mut infos: Vec<_> = r
            .sources
            .iter()
            .filter(|s| s.pkg == pkg && site.is_none_or(|n| site_of(&s.name) == n))
            .cloned()
            .collect();
        infos.sort_by_key(|s| (!shown.contains(&s.lang), s.lang.clone(), s.name.clone()));
        let sources: Vec<_> = infos.iter().filter_map(|s| r.source(&s.id)).collect();
        if sources.is_empty() {
            return None;
        }
        let picked = sources
            .iter()
            .position(|s| Some(s.id.as_str()) == at)
            .unwrap_or(0);
        let offered: Vec<&str> = sources.iter().map(|s| s.lang.as_str()).collect();
        // One site's pick would hide the others
        let several = site.is_some() || shows_several(&offered, &shown);
        let (store, registry, pkg) = (store.clone(), registry.clone(), pkg.to_string());
        Some(cx.new(|cx| {
            let mut this = ExtSettings {
                scroll: gpui::ScrollHandle::new(),
                sources,
                picked,
                store,
                registry,
                pkg,
                shown,
                several,
                prefs: vec![],
                status: "Loading…".into(),
                texts: HashMap::new(),
                saved: None,
                changed: false,
                note: "".into(),
                _subs: vec![],
            };
            this.load(cx);
            this
        }))
    }

    fn source(&self) -> Source {
        self.sources[self.picked].clone()
    }

    fn show(&mut self, langs: Vec<String>, cx: &mut Context<Self>) {
        // Keep at least one language or the extension disappears from Browse.
        if !langs.is_empty() && langs != self.shown {
            self.shown = langs.clone();
            self.changed = true;
            let pkg = self.pkg.clone();
            self.store
                .update(cx, |s, cx| s.set_languages(&pkg, langs, cx));
        }
        cx.notify();
    }

    fn pick(&mut self, i: usize, cx: &mut Context<Self>) {
        if self.picked != i {
            self.picked = i;
            self.prefs.clear();
            self.status = "Loading…".into();
            self.load(cx);
        }
        if !self.several {
            self.show(vec![self.source().lang], cx);
        }
        cx.notify();
    }

    fn set_several(&mut self, on: bool, cx: &mut Context<Self>) {
        self.several = on;
        if !on {
            self.show(vec![self.source().lang], cx);
        }
        cx.notify();
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let source = self.source();
        cx.spawn(async move |this, cx| {
            let result = source.call(cx, "settings", json!({})).await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Value::Array(list)) => {
                        this.status = if list.is_empty() {
                            "This extension has no settings.".into()
                        } else {
                            "".into()
                        };
                        this.set_prefs(list, cx);
                    }
                    Ok(_) => this.status = "This extension has no settings.".into(),
                    Err(e) => this.status = e.into(),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Text fields keep what's typed between redraws, so they're made once per key and saved on Enter.
    fn set_prefs(&mut self, list: Vec<Value>, cx: &mut Context<Self>) {
        self.texts.clear();
        self._subs.clear();
        self.saved = None;
        for p in list.iter().filter(|p| p["type"] == "text") {
            let key = p["key"].as_str().unwrap_or_default().to_string();
            let value = p["value"].as_str().unwrap_or_default().to_string();
            let input = cx.new(|cx| {
                let mut i = TextInput::new("Press Enter to save", cx);
                i.text = value;
                i.icon = false;
                i
            });
            self._subs.push(cx.observe(&input, |_, _, cx| cx.notify()));
            let k = key.clone();
            self._subs.push(
                cx.subscribe(&input, move |this, input, _: &InputEvent, cx| {
                    let text = input.read(cx).text.clone();
                    this.set(&k, json!(text), cx);
                }),
            );
            self.texts.insert(key, input);
        }
        self.prefs = list;
    }

    /// Saves one value and updates it in place. Reloading right away can catch Kagane mid-refresh, and it drops values it can't see yet.
    fn set(&mut self, key: &str, value: Value, cx: &mut Context<Self>) {
        let source = self.source();
        let key = key.to_string();
        if let Some(p) = self.prefs.iter_mut().find(|p| p["key"] == key.as_str()) {
            p["value"] = value.clone();
        }
        self.saved = None;
        self.changed = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = source
                .call(cx, "setSetting", json!({ "key": key, "value": value }))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.source().id != source.id {
                    return; // switched language meanwhile
                }
                this.saved = Some((key, !matches!(result, Ok(Value::Bool(false)) | Err(_))));
                if let Ok(reply) = &result {
                    apply_enabled(&mut this.prefs, reply);
                }
                this.status = match result {
                    Ok(Value::Bool(false)) => "The extension didn't accept that value.".into(),
                    Ok(_) => "".into(),
                    Err(e) => e.into(),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn row(&self, i: usize, p: &Value, cx: &mut Context<Self>) -> AnyElement {
        let key = p["key"].as_str().unwrap_or_default().to_string();
        let title = p["title"].as_str().unwrap_or_default().to_string();
        let kind = p["type"].as_str().unwrap_or_default();
        let enabled = p["enabled"].as_bool().unwrap_or(true);
        let strings = |k: &str| {
            p[k].as_array()
                .map(|a| {
                    a.iter()
                        .map(|v| v.as_str().unwrap_or_default().to_string())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        };
        let mut summary = p["summary"].as_str().unwrap_or_default().to_string();
        if kind == "switch" {
            let alt = if p["value"].as_bool() == Some(true) {
                "summaryOn"
            } else {
                "summaryOff"
            };
            if let Some(s) = p[alt].as_str() {
                summary = s.to_string();
            }
        }
        // Android fills "%s" with the chosen entry's name.
        if kind == "list" {
            let (entries, values) = (strings("entries"), strings("values"));
            let chosen = values
                .iter()
                .position(|v| Some(v.as_str()) == p["value"].as_str())
                .and_then(|i| entries.get(i))
                .cloned()
                .unwrap_or_default();
            summary = summary.replace("%s", &chosen);
        }
        let control: AnyElement =
            match kind {
                "switch" => {
                    let on = p["value"].as_bool().unwrap_or(false);
                    let k = key.clone();
                    div()
                        .flex()
                        .gap(u(6.))
                        .child(small_button(("off", i), "Off", !on).on_click(cx.listener({
                            let k = k.clone();
                            move |this, _, _, cx| this.set(&k, json!(false), cx)
                        })))
                        .child(small_button(("on", i), "On", on).on_click(
                            cx.listener(move |this, _, _, cx| this.set(&k, json!(true), cx)),
                        ))
                        .into_any_element()
                }
                "list" | "multi" => {
                    let (entries, values) = (strings("entries"), strings("values"));
                    let chosen: Vec<String> = match &p["value"] {
                        Value::Array(a) => a
                            .iter()
                            .filter_map(|v| v.as_str().map(str::to_string))
                            .collect(),
                        v => v.as_str().map(|s| vec![s.to_string()]).unwrap_or_default(),
                    };
                    let multi = kind == "multi";
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(u(6.))
                        .children(entries.into_iter().zip(values).enumerate().map(
                            |(j, (name, value))| {
                                let on = chosen.contains(&value);
                                let (k, chosen) = (key.clone(), chosen.clone());
                                chip(SharedString::from(format!("opt-{i}-{j}")), name, on).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        if multi {
                                            let mut set = chosen.clone();
                                            if on {
                                                set.retain(|v| *v != value);
                                            } else {
                                                set.push(value.clone());
                                            }
                                            this.set(&k, json!(set), cx)
                                        } else if !on {
                                            this.set(&k, json!(value), cx)
                                        }
                                    }),
                                )
                            },
                        ))
                        .into_any_element()
                }
                "text" => match self.texts.get(&key) {
                    Some(input) => input.clone().into_any_element(),
                    None => div().into_any_element(),
                },
                _ => div().into_any_element(),
            };
        // The field's own hint is gone once it has text
        let note = self
            .texts
            .get(&key)
            .filter(|_| enabled && kind == "text")
            .and_then(|input| {
                let saved = self
                    .saved
                    .as_ref()
                    .filter(|(k, _)| *k == key)
                    .map(|(_, ok)| *ok);
                save_note(
                    &input.read(cx).text,
                    p["value"].as_str().unwrap_or_default(),
                    saved,
                )
            });
        let note = note.map(|text| {
            let color = if text == NOT_SAVED {
                crate::theme().warning
            } else {
                crate::theme().on_surface_variant
            };
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(u(5.))
                .text_size(u(12.))
                .text_color(rgb(color))
                .when(text == SAVED, |d| {
                    d.child(crate::check(12., crate::theme().primary_text))
                })
                .child(text)
        });
        div()
            .py(u(14.))
            .flex()
            .flex_col()
            .gap(u(8.))
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .when(!enabled, |d| d.opacity(0.5))
            .child(div().flex().items_center().gap_3().child(div().flex_1().min_w_0().font_weight(FontWeight::SEMIBOLD).child(title)).children(note))
            .when(!summary.is_empty(), |d| d.child(div().text_size(u(13.)).text_color(rgb(crate::theme().on_surface_variant)).child(summary)))
            .when_some(p["message"].as_str().filter(|_| kind == "text"), |d, m| d.child(div().text_size(u(12.)).text_color(rgb(crate::theme().on_surface_faint)).child(m.to_string())))
            .when(!enabled, |d| d.child(div().text_size(u(12.)).text_color(rgb(crate::theme().on_surface_faint)).child("Not available yet. Another option may need to be on first, or browse the source once so the extension can load it.")))
            .when(enabled, |d| d.child(control))
            .into_any_element()
    }
}

impl Render for ExtSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let prefs = self.prefs.clone();
        let rows: Vec<AnyElement> = prefs
            .iter()
            .enumerate()
            .map(|(i, p)| self.row(i, p, cx))
            .collect();
        let hide_komga = self.store.read(cx).prefs().hide_komga_source_name;
        let name = crate::sources::visible_name(&self.source().name, hide_komga).to_string();
        let multi_langs = self
            .sources
            .iter()
            .map(|s| s.lang.as_str())
            .collect::<HashSet<_>>()
            .len()
            > 1;
        let picker_labels = source_picker_labels(self.sources.iter().map(|s| {
            (
                crate::sources::visible_name(&s.name, hide_komga),
                s.lang.as_str(),
            )
        }));
        let is_komga = self
            .sources
            .iter()
            .any(|s| crate::sources::is_komga_name(&s.name));
        let languages = (self.sources.len() > 1).then(|| {
            div().flex().flex_wrap().gap(u(6.)).pb(u(8.)).children(
                picker_labels.into_iter().enumerate().map(|(i, label)| {
                    chip(
                        SharedString::from(format!("ext-lang-{i}")),
                        label,
                        i == self.picked,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.pick(i, cx)))
                }),
            )
        });
        let several = (self.sources.len() > 1).then(|| {
            let on = self.several;
            div()
                .flex()
                .items_center()
                .gap_3()
                .pb(u(8.))
                .child(
                    div()
                        .text_size(u(13.))
                        .text_color(rgb(crate::theme().on_surface_variant))
                        .child("Show several languages in Browse"),
                )
                .child(
                    chip("several-languages", if on { "on" } else { "off" }, on)
                        .on_click(cx.listener(move |this, _, _, cx| this.set_several(!on, cx))),
                )
        });
        let in_browse = (self.sources.len() > 1 && self.several && multi_langs).then(|| {
            let lang = self.source().lang;
            let on = self.shown.contains(&lang);
            div()
                .flex()
                .items_center()
                .gap_3()
                .pb(u(8.))
                .child(
                    div()
                        .text_size(u(13.))
                        .text_color(rgb(crate::theme().on_surface_variant))
                        .child(format!("Show {lang} in Browse")),
                )
                .child(
                    chip("in-browse", if on { "on" } else { "off" }, on).on_click(cx.listener(
                        move |this, _, _, cx| {
                            let mut langs = this.shown.clone();
                            if on {
                                langs.retain(|x| *x != lang);
                            } else {
                                langs.push(lang.clone());
                            }
                            this.show(langs, cx);
                        },
                    )),
                )
        });
        let bulk = multi_langs.then(|| {
            div()
                .flex()
                .flex_wrap()
                .gap(u(6.))
                .pb(u(8.))
                .child(
                    small_button("ext-enable-all", "Enable all", false).on_click(cx.listener(
                        |this, _, _, cx| {
                            let langs: Vec<String> =
                                this.sources.iter().map(|s| s.lang.clone()).collect();
                            this.shown = langs.clone();
                            let pkg = this.pkg.clone();
                            this.store
                                .update(cx, |s, cx| s.set_languages(&pkg, langs, cx));
                            cx.notify();
                        },
                    )),
                )
                .child(
                    small_button("ext-disable-all", "Disable all", false).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.shown.clear();
                            let pkg = this.pkg.clone();
                            this.store
                                .update(cx, |s, cx| s.set_languages(&pkg, vec![], cx));
                            cx.notify();
                        },
                    )),
                )
        });
        let cur_id = self.source().id;
        let (src_enabled, cur_rating, incognito) = {
            let p = self.store.read(cx).prefs();
            (
                !p.disabled_sources.contains(&cur_id),
                p.effective_source_rating(&cur_id),
                p.incognito_extensions.contains(&self.pkg),
            )
        };
        let rating_btn = |id: &'static str, label: &'static str, rating: SourceRating| {
            let sid = cur_id.clone();
            small_button(id, label, cur_rating == rating).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.store.update(cx, |s, cx| {
                        s.edit_prefs(cx, |p| p.set_source_rating(&sid, rating))
                    });
                    cx.notify();
                },
            ))
        };
        let content_rating = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .pb(u(8.))
            .child(
                div()
                    .text_size(u(13.))
                    .text_color(rgb(crate::theme().on_surface_variant))
                    .child("Content rating"),
            )
            .child(
                div()
                    .flex()
                    .gap(u(6.))
                    .child(rating_btn(
                        "ext-rate-normal",
                        "Normal",
                        SourceRating::Normal,
                    ))
                    .child(rating_btn("ext-rate-mixed", "Mixed", SourceRating::Mixed))
                    .child(rating_btn("ext-rate-nsfw", "18+", SourceRating::Nsfw)),
            );
        let hide_komga_row = is_komga.then(|| {
            let komga_btn = |id: &'static str, label: &'static str, value: bool| {
                small_button(id, label, hide_komga == value).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.store.update(cx, |s, cx| {
                            s.edit_prefs(cx, |p| p.hide_komga_source_name = value)
                        });
                        cx.notify();
                    },
                ))
            };
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .pb(u(8.))
                .child(
                    div()
                        .text_size(u(13.))
                        .text_color(rgb(crate::theme().on_surface_variant))
                        .child("Hide Komga prefix"),
                )
                .child(
                    div()
                        .flex()
                        .gap(u(6.))
                        .child(komga_btn("ext-komga-prefix-off", "Off", false))
                        .child(komga_btn("ext-komga-prefix-on", "On", true)),
                )
        });
        let key_fp = self.registry.read(cx).keys.get(&self.pkg).map(|k| {
            let start = &k[..k.len().min(8)];
            let end = &k[k.len().saturating_sub(8)..];
            format!("{start}…{end}")
        });
        let source_enabled =
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .pb(u(8.))
                .child(
                    div()
                        .text_size(u(13.))
                        .text_color(rgb(crate::theme().on_surface_variant))
                        .child("Enabled in Browse"),
                )
                .child(
                    div()
                        .flex()
                        .gap(u(6.))
                        .child(
                            small_button("ext-src-on", "On", src_enabled).on_click(cx.listener({
                                let cur_id = cur_id.clone();
                                move |this, _, _, cx| {
                                    this.store.update(cx, |s, cx| {
                                        s.edit_prefs(cx, |p| p.set_source_disabled(&cur_id, false))
                                    });
                                    cx.notify();
                                }
                            })),
                        )
                        .child(small_button("ext-src-off", "Off", !src_enabled).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.store.update(cx, |s, cx| {
                                    s.edit_prefs(cx, |p| p.set_source_disabled(&cur_id, true))
                                });
                                cx.notify();
                            }),
                        )),
                );
        let ext_controls = div()
            .flex()
            .flex_col()
            .gap(u(10.))
            .pb(u(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .text_size(u(13.))
                            .text_color(rgb(crate::theme().on_surface_variant))
                            .child("Incognito mode"),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(u(6.))
                            .child(small_button("ext-incog-off", "Off", !incognito).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    if incognito {
                                        let pkg = this.pkg.clone();
                                        this.store.update(cx, |s, cx| {
                                            s.edit_prefs(cx, |p| p.toggle_incognito_ext(&pkg))
                                        });
                                        cx.notify();
                                    }
                                }),
                            ))
                            .child(small_button("ext-incog-on", "On", incognito).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    if !incognito {
                                        let pkg = this.pkg.clone();
                                        this.store.update(cx, |s, cx| {
                                            s.edit_prefs(cx, |p| p.toggle_incognito_ext(&pkg))
                                        });
                                        cx.notify();
                                    }
                                }),
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(u(8.))
                    .child(
                        small_button("ext-clear-cookies", "Clear cookies", false)
                            .on_click(|_, _, cx| crate::webviews::clear_cookies(cx)),
                    )
                    .child(
                        small_button("ext-revoke-trust", "Revoke trust", false).on_click(
                            cx.listener(|this, _, _, cx| {
                                let pkg = this.pkg.clone();
                                this.store.update(cx, |s, cx| {
                                    s.edit_prefs(cx, |p| p.set_untrusted(&pkg, true))
                                });
                                this.registry.update(cx, |r, cx| r.revoke_trust(&pkg, cx));
                                cx.emit(Close);
                            }),
                        ),
                    )
                    .when_some(key_fp, |d, fp| {
                        d.child(
                            div()
                                .ml_auto()
                                .font_family(crate::fonts::mono())
                                .text_size(u(11.))
                                .text_color(rgb(crate::theme().on_surface_faint))
                                .child(fp),
                        )
                    }),
            );
        div()
            .id("ext-settings")
            .occlude()
            .absolute()
            .top_0()
            .right_0()
            .bottom_0()
            .w(u(460.))
            .bg(rgb(crate::theme().surface_container_high))
            .border_l_1()
            .border_color(rgb(crate::theme().outline))
            .flex()
            .flex_col()
            .child(
                div()
                    .px(u(24.))
                    .pt(u(24.))
                    .pb(u(12.))
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(u(17.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(crate::theme().on_surface))
                            .child(format!("{name} settings")),
                    )
                    .child(
                        small_button("ext-settings-close", "Close", false)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(Close))),
                    ),
            )
            .when(!self.note.is_empty(), |d| {
                d.child(
                    div()
                        .px(u(24.))
                        .pb(u(12.))
                        .text_size(u(13.))
                        .text_color(rgb(crate::theme().on_surface_variant))
                        .child(self.note.clone()),
                )
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("ext-settings-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .px(u(24.))
                            .pb(u(24.))
                            .children(languages)
                            .children(several)
                            .children(bulk)
                            .children(in_browse)
                            .child(source_enabled)
                            .child(content_rating)
                            .children(hide_komga_row)
                            .child(ext_controls)
                            .when(!self.status.is_empty(), |d| {
                                d.child(
                                    div()
                                        .py(u(10.))
                                        .text_size(u(13.))
                                        .text_color(rgb(crate::theme().primary_text))
                                        .child(self.status.clone()),
                                )
                            })
                            .children(rows),
                    )
                    .child(crate::scrollbar::vertical(
                        "ext-settings-sb",
                        crate::scrollbar::ScrollTarget::Handle(self.scroll.clone()),
                        gpui::px(0.),
                    )),
            )
    }
}

/// Counts only languages the extension still offers.
fn shows_several(offered: &[&str], shown: &[String]) -> bool {
    shown
        .iter()
        .filter(|l| offered.contains(&l.as_str()))
        .count()
        > 1
}

const SAVED: &str = "Saved";
const NOT_SAVED: &str = "Not saved";

/// What to say about a text field's value.
fn save_note(typed: &str, value: &str, saved: Option<bool>) -> Option<&'static str> {
    if typed != value {
        return Some("Press Enter to save");
    }
    saved.map(|ok| if ok { SAVED } else { NOT_SAVED })
}

/// A saved option can switch others on or off, so take their new state from the host's reply.
fn apply_enabled(prefs: &mut [Value], reply: &Value) {
    let Some(flags) = reply["enabled"].as_object() else {
        return;
    };
    for p in prefs {
        if let Some(on) = p["key"].as_str().and_then(|k| flags.get(k)) {
            p["enabled"] = on.clone();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{apply_enabled, save_note, shows_several, source_picker_labels};
    use serde_json::json;

    #[test]
    fn a_text_field_says_whether_it_saved() {
        assert_eq!(save_note("a", "a", None), None);
        assert_eq!(save_note("ab", "a", None), Some("Press Enter to save"));
        assert_eq!(save_note("ab", "ab", Some(true)), Some("Saved"));
        assert_eq!(save_note("ab", "ab", Some(false)), Some("Not saved"));
        // Editing again hides the last result
        assert_eq!(
            save_note("abc", "ab", Some(true)),
            Some("Press Enter to save")
        );
    }

    #[test]
    fn several_languages_count_only_when_still_offered() {
        let shown = ["en".to_string(), "ja".to_string()];
        assert!(shows_several(&["all", "en", "ja"], &shown));
        assert!(!shows_several(&["all", "en"], &shown));
        assert!(!shows_several(&["en", "en"], &shown[..1]));
    }

    #[test]
    fn a_saved_option_updates_the_enabled_state_of_the_others() {
        let mut prefs = vec![
            json!({ "key": "merge", "value": true, "enabled": true }),
            json!({ "key": "official", "enabled": false }),
        ];
        apply_enabled(
            &mut prefs,
            &json!({ "enabled": { "merge": true, "official": true } }),
        );
        assert_eq!(prefs[1]["enabled"], true);
        apply_enabled(&mut prefs, &json!(true));
        assert_eq!(prefs[1]["enabled"], true);
    }

    #[test]
    fn picker_labels_distinguish_split_instances_and_languages() {
        assert_eq!(
            source_picker_labels([("Komga", "all"), ("Komga (2)", "all"), ("Komga (3)", "all")]),
            vec!["Komga", "Komga (2)", "Komga (3)"]
        );
        assert_eq!(
            source_picker_labels([("MangaDex", "en"), ("MangaDex", "ja")]),
            vec!["en", "ja"]
        );
        assert_eq!(
            source_picker_labels([("Site A", "en"), ("Site B", "ja")]),
            vec!["Site A (en)", "Site B (ja)"]
        );
    }
}
