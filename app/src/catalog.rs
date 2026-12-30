//! The Extensions screen: your repos, what's installed, then what the repos offer, filterable by name and language.

use crate::covers::{Covers, Fetch, grid};
use crate::extensions::{self, Ext};
use crate::heading;
use crate::images::ImageCache;
use crate::input::{InputEvent, TextInput};
use crate::registry::Registry;
use crate::segmented::Segmented;
use crate::store::Store;
use crate::u;
use gpui::{
    AnyElement, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    ListAlignment, ListState, ObjectFit, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, StyledImage, Subscription, Window, div, img, list,
    prelude::FluentBuilder, rgb,
};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

const CARD_MIN: f32 = 300.;

#[derive(Clone, Copy, PartialEq)]
enum Section {
    Installed,
    Available,
}

#[derive(Clone, Copy)]
enum Item {
    Label(Section),
    Installed(usize),
    Row(usize),
    Empty,
}

pub struct Catalog {
    registry: Entity<Registry>,
    store: Entity<Store>,
    cache: Entity<ImageCache>,
    search: Entity<TextInput>,
    search_query: String,
    repo_input: Entity<TextInput>,
    adding: bool,
    tabs: Segmented,
    repo_error: Option<String>,
    local: Vec<extensions::Local>,
    local_icon: Option<PathBuf>,
    icons: Covers,
    list: ListState,
    repos_scroll: gpui::ScrollHandle,
    local_scroll: gpui::ScrollHandle,
    /// The list caches row heights, so re-measure after a zoom change.
    zoom_seen: f32,
    items: Vec<Item>,
    installed: Vec<Ext>,
    available: Vec<Ext>,
    installed_open: bool,
    available_open: bool,
    cols: usize,
    card_w: f32,
    lang: Option<String>,
    /// An extension's settings drawer, while open.
    settings: Option<(Entity<crate::ext_settings::ExtSettings>, Subscription)>,
    data_gen: u64,
    index_key: Option<(usize, usize)>,
    index_len: usize,
    expanded: Vec<Ext>,
    known_pkgs: HashSet<String>,
    top_langs: Vec<String>,
    built_list: Option<(
        u64,
        String,
        Option<String>,
        crate::store::ContentFilter,
        bool,
    )>,
    moves: crate::sidebar::Reflow,
    _subs: Vec<Subscription>,
}

impl Catalog {
    pub fn new(
        registry: Entity<Registry>,
        store: Entity<Store>,
        cache: Entity<ImageCache>,
        cx: &mut Context<Self>,
    ) -> Self {
        let repos = store.read(cx).enabled_repos();
        registry.update(cx, |r, cx| r.refresh_index(repos, cx));
        let search = cx.new(|cx| TextInput::new("Search extensions…", cx));
        let repo_input = cx.new(|cx| {
            let mut i = TextInput::new("Paste a repo address, like …/index.min.json", cx);
            i.icon = false;
            i
        });
        let subs = vec![
            cx.observe(&registry, |this, registry, cx| {
                for icon in registry.read(cx).icons.values() {
                    this.icons.forget(icon);
                }
                this.data_gen += 1;
                cx.notify();
            }),
            cx.observe(&store, |this, _, cx| {
                this.data_gen += 1;
                cx.notify();
            }),
            cx.subscribe(&search, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.observe(&search, |this, search, cx| {
                let q = search.read(cx).text.trim().to_lowercase();
                if q != this.search_query {
                    this.search_query = q;
                    cx.notify();
                }
            }),
            cx.subscribe(&repo_input, |this, _, _: &InputEvent, cx| this.add_repo(cx)),
        ];
        Catalog {
            registry,
            store,
            cache,
            search,
            search_query: String::new(),
            repo_input,
            adding: false,
            tabs: Segmented::new(&["Extensions", "Repos"], 0),
            repo_error: None,
            local: vec![],
            local_icon: None,
            icons: Covers::default(),
            zoom_seen: 0.,
            list: ListState::new(0, ListAlignment::Top, u(600.)),
            repos_scroll: gpui::ScrollHandle::new(),
            local_scroll: gpui::ScrollHandle::new(),
            items: vec![],
            installed: vec![],
            available: vec![],
            installed_open: true,
            available_open: true,
            cols: 1,
            card_w: CARD_MIN,
            lang: None,
            settings: None,
            data_gen: 0,
            index_key: None,
            index_len: 0,
            expanded: vec![],
            known_pkgs: HashSet::new(),
            top_langs: vec![],
            built_list: None,
            moves: Default::default(),
            _subs: subs,
        }
    }

    fn add_repo(&mut self, cx: &mut Context<Self>) {
        let input = self.repo_input.read(cx).text.trim().to_string();
        if input.is_empty() || self.adding {
            return;
        }
        self.adding = true;
        self.repo_error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { extensions::add_repo(&input) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.adding = false;
                match result {
                    Ok(repo) => {
                        this.store.update(cx, |s, cx| s.add_repo(repo, cx));
                        this.repo_input.update(cx, |i, cx| i.clear(cx));
                        this.refresh(cx);
                    }
                    Err(e) => this.repo_error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn pick_jar(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Choose".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Ok(tasks) = this.update(cx, |this, cx| {
                this.repo_error = None;
                let names = paths.iter().map(|p| {
                    p.file_name()
                        .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
                });
                let tasks = paths
                    .iter()
                    .map(|p| this.registry.update(cx, |r, cx| r.inspect(p.clone(), cx)));
                names.zip(tasks).collect::<Vec<_>>()
            }) else {
                return;
            };
            let (names, tasks): (Vec<_>, Vec<_>) = tasks.into_iter().unzip();
            let results = futures::future::join_all(tasks).await;
            let _ = this.update(cx, |this, cx| {
                let mut errors = vec![];
                let mut picked: Vec<extensions::Local> = vec![];
                for (name, result) in names.into_iter().zip(results) {
                    match result {
                        // The same package twice installs the later jar
                        Ok(local) => {
                            picked.retain(|l| l.pkg != local.pkg);
                            picked.push(local);
                        }
                        Err(e) => errors.push(format!("{name}: {e}")),
                    }
                }
                this.repo_error =
                    (!errors.is_empty()).then(|| format!("Couldn't read {}", errors.join(" · ")));
                if !picked.is_empty() {
                    this.local = picked;
                    this.local_icon = None;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn pick_icon(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose icon".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            if let Some(path) = paths.into_iter().next().filter(|p| p.is_file()) {
                let _ = this.update(cx, |this, cx| {
                    this.local_icon = Some(path);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn install_local(&mut self, cx: &mut Context<Self>) {
        let jars = std::mem::take(&mut self.local);
        let icon = self.local_icon.take();
        // One icon can't fit several extensions
        let icon = if jars.len() == 1 { icon } else { None };
        for local in jars {
            self.registry
                .update(cx, |r, cx| r.install_local(local, icon.clone(), cx));
        }
        cx.notify();
    }

    /// Asks before installing jars that didn't come from a repo, in the same drawer as an extension's settings.
    fn local_drawer(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.local.is_empty() {
            return None;
        }
        let one = self.local.len() == 1;
        let rows: Vec<AnyElement> = self
            .local
            .iter()
            .map(|l| {
                let mono = |t: String| {
                    div()
                        .font_family(crate::fonts::mono())
                        .text_size(u(12.))
                        .text_color(rgb(crate::theme().on_surface_faint))
                        .child(t)
                };
                div()
                    .py(u(14.))
                    .flex()
                    .gap_4()
                    .border_b_1()
                    .border_color(rgb(crate::theme().outline_variant))
                    .child(
                        div()
                            .size(u(44.))
                            .flex_none()
                            .rounded(u(11.))
                            .bg(rgb(crate::theme().background))
                            .flex()
                            .items_center()
                            .justify_center()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(crate::theme().on_surface_variant))
                            .child(
                                l.name
                                    .chars()
                                    .next()
                                    .unwrap_or('?')
                                    .to_uppercase()
                                    .to_string(),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(u(2.))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(l.name.clone()),
                            )
                            .child(mono(format!("{} · v{}", l.pkg, l.version)))
                            .child(mono("signed by".into()))
                            .child(mono(l.key[..32].to_string()))
                            .child(mono(l.key[32..].to_string())),
                    )
                    .into_any_element()
            })
            .collect();
        Some(
            div()
                .id("local-drawer")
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
                        .child(div().flex_1().min_w_0().truncate().text_size(u(17.)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(crate::theme().on_surface)).child(if one { "Install from file".to_string() } else { format!("Install {} extensions", self.local.len()) }))
                        .child(small_button("local-close", "Close", false).on_click(cx.listener(|this, _, _, cx| {
                            this.local.clear();
                            cx.notify();
                        }))),
                )
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .child(
                            div()
                                .id("local-scroll")
                                .size_full()
                                .overflow_y_scroll()
                                .track_scroll(&self.local_scroll)
                                .px(u(24.))
                                .pb(u(24.))
                                .children(rows)
                                .when(one, |d| {
                                    d.child(
                                        div()
                                            .py(u(14.))
                                            .flex()
                                            .items_center()
                                            .gap_3()
                                            .child(small_button("pick-icon", if self.local_icon.is_some() { "Change icon" } else { "Choose icon" }, false).on_click(cx.listener(|this, _, _, cx| this.pick_icon(cx))))
                                            .when_some(self.local_icon.as_ref(), |d, p| d.child(div().flex_1().min_w_0().truncate().text_size(u(12.)).text_color(rgb(crate::theme().on_surface_faint)).child(p.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned()))))
                                            .when_some(self.local_icon.as_ref(), |d, _| d.child(small_button("clear-icon", "Clear", false).on_click(cx.listener(|this, _, _, cx| { this.local_icon = None; cx.notify(); })))),
                                    )
                                }),
                        )
                        .child(crate::scrollbar::vertical(
                            "catalog-local-sb",
                            crate::scrollbar::ScrollTarget::Handle(self.local_scroll.clone()),
                            gpui::px(0.),
                        )),
                )
                .child(
                    div()
                        .px(u(24.))
                        .pb(u(24.))
                        .flex()
                        .flex_col()
                        .gap(u(12.))
                        .child(div().text_size(u(13.)).text_color(rgb(crate::theme().primary_text)).child(if one {
                            "This jar didn't come from a repo you added. Only install it if you built it or trust whoever did, since it runs with full access to your computer."
                        } else {
                            "These jars didn't come from a repo you added. Only install them if you built them or trust whoever did, since they run with full access to your computer."
                        }))
                        .child(
                            div()
                                .flex()
                                .gap_3()
                                .child(small_button("local-install", "Install at your own risk", true).on_click(cx.listener(|this, _, _, cx| this.install_local(cx))))
                                .child(small_button("local-cancel", "Cancel", false).on_click(cx.listener(|this, _, _, cx| {
                                    this.local.clear();
                                    cx.notify();
                                }))),
                        ),
                )
                .into_any_element(),
        )
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let repos = self.store.read(cx).enabled_repos();
        self.registry.update(cx, |r, cx| r.refresh_index(repos, cx));
    }

    fn repos(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let (repos, disabled_repos) = {
            let store = self.store.read(cx);
            (store.repos().to_vec(), store.prefs().disabled_repos.clone())
        };
        let errors = self.registry.read(cx).index_errors.clone();
        let rows = repos.into_iter().map(|repo| {
            let url = repo.url.clone();
            let toggle_url = repo.url.clone();
            let disabled = disabled_repos.contains(&url);
            let error = errors
                .iter()
                .find(|e| e.starts_with(&format!("{}: ", repo.name)))
                .cloned();
            div()
                .py(u(10.))
                .flex()
                .items_center()
                .gap_4()
                .border_b_1()
                .border_color(rgb(crate::theme().outline_variant))
                .when(disabled, |d| d.opacity(0.6))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(u(2.))
                        .child(
                            div()
                                .flex()
                                .items_baseline()
                                .gap_3()
                                .child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(repo.name.clone()),
                                )
                                .when(disabled, |d| {
                                    d.child(
                                        div()
                                            .px(u(6.))
                                            .py(u(1.))
                                            .rounded(u(4.))
                                            .border_1()
                                            .border_color(rgb(crate::theme().outline))
                                            .font_family(crate::fonts::mono())
                                            .text_size(u(10.5))
                                            .text_color(rgb(crate::theme().on_surface_variant))
                                            .child("Disabled"),
                                    )
                                })
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .font_family(crate::fonts::mono())
                                        .text_size(u(12.))
                                        .text_color(rgb(crate::theme().on_surface_faint))
                                        .child(
                                            repo.url.trim_end_matches("/index.json").to_string(),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .font_family(crate::fonts::mono())
                                .text_size(u(11.))
                                .text_color(rgb(crate::theme().on_surface_faint))
                                .child(format!("signed by {}…", &repo.key[..16])),
                        )
                        .children(error.map(|e| {
                            div()
                                .text_size(u(13.))
                                .text_color(rgb(crate::theme().primary_text))
                                .child(e)
                        })),
                )
                .child(
                    small_button(
                        SharedString::from(format!("toggle-repo-{url}")),
                        if disabled { "Enable" } else { "Disable" },
                        disabled,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let url = toggle_url.clone();
                        this.store.update(cx, |s, cx| {
                            s.edit_prefs(cx, |p| p.toggle_repo_disabled(&url))
                        });
                        this.refresh(cx);
                    })),
                )
                .child(
                    small_button(
                        SharedString::from(format!("rm-repo-{url}")),
                        "Remove",
                        false,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let url = url.clone();
                        this.store.update(cx, |s, cx| s.remove_repo(&url, cx));
                        this.refresh(cx);
                    })),
                )
        });
        div()
            .w_full()
            .px(u(crate::page_pad()))
            .pt(u(24.))
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(div().flex_1().max_w(u(560.)).child(self.repo_input.clone()))
                    .child(if self.adding {
                        small_button("add-repo", "Adding…", false).opacity(0.6)
                    } else {
                        small_button("add-repo", "Add repo", true).on_click(cx.listener(|this, _, _, cx| this.add_repo(cx)))
                    })
                    .child(small_button("pick-jar", "Install from file…", false).on_click(cx.listener(|this, _, _, cx| this.pick_jar(cx)))),
            )
            .child(div().pt(u(8.)).text_size(u(13.)).text_color(rgb(if self.repo_error.is_some() { crate::theme().primary_text } else { crate::theme().on_surface_faint })).child(
                self.repo_error.clone().unwrap_or_else(|| "The same repo addresses Mihon uses. Nano-Tail only installs extensions signed with the key a repo had when you added it.".into()),
            ))
            .child(div().mt(u(20.)).flex().flex_col().border_t_1().border_color(rgb(crate::theme().outline_variant)).children(rows))
            .into_any_element()
    }

    fn open_settings(&mut self, pkg: &str, site: Option<&str>, cx: &mut Context<Self>) {
        let Some(view) = crate::ext_settings::ExtSettings::open(
            &self.registry,
            &self.store,
            pkg,
            site,
            None,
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

    fn add(&mut self, e: &Ext, cx: &mut Context<Self>) {
        let installed = self.registry.read(cx).installed.contains(&e.pkg);
        if let Some(site) = &e.site {
            let mut on = if installed {
                self.store
                    .read(cx)
                    .sites(&e.pkg)
                    .cloned()
                    .unwrap_or_else(|| e.sites.clone())
            } else {
                vec![]
            };
            on.push(site.clone());
            self.store.update(cx, |s, cx| s.set_sites(&e.pkg, on, cx));
        }
        if !installed {
            let (lang, store) = (self.lang.clone(), self.store.clone());
            self.registry
                .update(cx, |r, cx| r.install_in(e.clone(), lang, store, cx));
        }
    }

    fn remove(&mut self, e: &Ext, cx: &mut Context<Self>) {
        if let Some(site) = &e.site {
            let mut on = self
                .store
                .read(cx)
                .sites(&e.pkg)
                .cloned()
                .unwrap_or_else(|| e.sites.clone());
            on.retain(|s| s != site);
            if !on.is_empty() {
                self.store.update(cx, |s, cx| s.set_sites(&e.pkg, on, cx));
                return;
            }
        }
        let pkg = e.pkg.clone();
        self.store.update(cx, |s, cx| {
            s.edit_prefs(cx, |p| {
                p.set_untrusted(&pkg, false);
                p.incognito_extensions.retain(|x| x != &pkg);
            })
        });
        self.registry.update(cx, |r, cx| r.uninstall(&e.pkg, cx));
    }

    /// Installed extensions whose repo lists a newer version, split into runnable and in-flight.
    fn update_candidates(&self, cx: &Context<Self>) -> (Vec<Ext>, usize) {
        let registry = self.registry.read(cx);
        let mut seen = std::collections::HashSet::new();
        let (mut todo, mut running) = (vec![], 0);
        for e in &self.installed {
            let have = registry
                .versions
                .get(&e.pkg)
                .map_or(e.version.as_str(), |v| v.as_str());
            if registry.untrusted.contains(&e.pkg)
                || !registry.same_key(e)
                || !e.is_update_over(have)
                || !seen.insert(e.pkg.as_str())
            {
                continue;
            }
            if registry.busy.contains(&e.pkg) {
                running += 1;
            } else {
                todo.push(e.clone());
            }
        }
        (todo, running)
    }

    fn updates(&self, cx: &Context<Self>) -> (Vec<Ext>, usize) {
        self.registry.read(cx).updates()
    }

    fn update_all_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (todo, running) = self.update_candidates(cx);
        if !todo.is_empty() {
            Some(
                small_button("update-all", format!("Update all ({})", todo.len()), true)
                    .on_click(cx.listener(|this, _, _, cx| {
                        let (todo, _) = this.update_candidates(cx);
                        this.registry.update(cx, |r, cx| {
                            for e in todo {
                                r.install(e, cx);
                            }
                        });
                    }))
                    .into_any_element(),
            )
        } else if running > 0 {
            Some(
                small_button("update-all", "Updating…", false)
                    .opacity(0.6)
                    .into_any_element(),
            )
        } else {
            None
        }
    }

    fn icon(&mut self, e: &Ext, size: f32, cx: &mut Context<Self>) -> AnyElement {
        let registry = self.registry.read(cx);
        let url = crate::extensions::displayed_icon(&registry.icons, &e.pkg, &e.icon_url);
        let url = Some(url.as_str()).filter(|u| !u.is_empty());
        let dir = registry.data_dir().to_path_buf();
        let image = self.icons.get(
            &self.cache,
            Some(Fetch::Icon(dir)),
            url,
            |c: &mut Catalog| &mut c.icons,
            cx,
        );
        div()
            .size(u(size))
            .flex_none()
            .rounded(u(size / 4.))
            .overflow_hidden()
            .bg(rgb(crate::theme().surface_container_high))
            .flex()
            .items_center()
            .justify_center()
            .font_weight(FontWeight::BOLD)
            .text_color(rgb(crate::theme().on_surface_variant))
            .map(|d| match image {
                Some(image) => d.child(img(image).size_full().object_fit(ObjectFit::Cover)),
                None => d.child(
                    e.name
                        .chars()
                        .next()
                        .unwrap_or('?')
                        .to_uppercase()
                        .to_string(),
                ),
            })
            .into_any_element()
    }

    fn installed_row(&mut self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let e = self.installed[i].clone();
        let icon = self.icon(&e, 44., cx);
        let registry = self.registry.read(cx);
        let langs = registry.languages(&e.pkg);
        let multi = langs.len() > 1;
        let untrusted = registry.untrusted.contains(&e.pkg);
        let (incognito_ext, all_disabled, matching_ids) = {
            let prefs = self.store.read(cx).prefs();
            let ids: Vec<String> = registry
                .sources
                .iter()
                .filter(|s| {
                    s.pkg == e.pkg
                        && e.site
                            .as_deref()
                            .is_none_or(|n| extensions::site_of(&s.name) == n)
                })
                .map(|s| s.id.clone())
                .collect();
            let all_off =
                !ids.is_empty() && ids.iter().all(|id| prefs.disabled_sources.contains(id));
            (prefs.incognito_extensions.contains(&e.pkg), all_off, ids)
        };
        // Drop the stack trace the host adds.
        let error = registry
            .update_errors
            .get(&e.pkg)
            .map(|err| ("Update failed", err))
            .or_else(|| {
                registry
                    .errors
                    .get(&e.pkg)
                    .map(|err| ("Couldn't load", err))
            })
            .map(|(what, err)| format!("{what}: {}", err.lines().next().unwrap_or(err)));
        let have = registry
            .versions
            .get(&e.pkg)
            .cloned()
            .unwrap_or_else(|| e.version.clone());
        let update = (!untrusted && registry.same_key(&e) && e.is_update_over(&have)).then(|| {
            let id = SharedString::from(format!("up-{}", row_key(&e)));
            if registry.busy.contains(&e.pkg) {
                small_button(id, "Updating…", false).opacity(0.6)
            } else {
                let ext = e.clone();
                small_button(id, "Update", true).on_click(cx.listener(move |this, _, _, cx| {
                    this.registry.update(cx, |r, cx| r.install(ext.clone(), cx))
                }))
            }
        });
        let pkg_trust = e.pkg.clone();
        let trust_btn = untrusted.then(|| {
            small_button(
                SharedString::from(format!("trust-{}", row_key(&e))),
                "Trust",
                true,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                let pkg = pkg_trust.clone();
                this.store.update(cx, |s, cx| {
                    s.edit_prefs(cx, |p| p.set_untrusted(&pkg, false))
                });
                this.registry.update(cx, |r, cx| r.trust(&pkg, cx));
            }))
        });
        let enable_btn = (!untrusted && all_disabled).then(|| {
            small_button(
                SharedString::from(format!("en-{}", row_key(&e))),
                "Enable",
                true,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                let ids = matching_ids.clone();
                this.store.update(cx, |s, cx| {
                    s.edit_prefs(cx, |p| {
                        for id in &ids {
                            p.set_source_disabled(id, false);
                        }
                    })
                });
            }))
        });
        let (pkg_settings, site_settings) = (e.pkg.clone(), e.site.clone());
        let settings =
            (!untrusted && !registry.sources.iter().all(|s| s.pkg != e.pkg)).then(|| {
                small_button(
                    SharedString::from(format!("set-{}", row_key(&e))),
                    "Settings",
                    false,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_settings(&pkg_settings, site_settings.as_deref(), cx)
                }))
            });
        let pinned = self.store.read(cx).prefs().pinned.contains(&e.pkg);
        let pkg_pin = e.pkg.clone();
        let pin = div()
            .id(SharedString::from(format!("pin-{}", row_key(&e))))
            .flex_none()
            .size(u(30.))
            .rounded(u(15.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|s| s.bg(rgb(crate::theme().surface_container_highest)))
            .child(
                gpui::svg()
                    .path("icons/pin.svg")
                    .size(u(16.))
                    .text_color(rgb(if pinned {
                        crate::theme().primary
                    } else {
                        crate::theme().on_surface_faint
                    })),
            )
            .tooltip(move |_, cx| {
                cx.new(|_| crate::Tip(if pinned { "Unpin" } else { "Pin to top" }.into()))
                    .into()
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.store
                    .update(cx, |s, cx| s.edit_prefs(cx, |p| p.toggle_pin(&pkg_pin)))
            }));
        let row = e.clone();
        let remove = small_button(
            SharedString::from(format!("rm-{}", row_key(&e))),
            "Remove",
            false,
        )
        .on_click(cx.listener(move |this, _, _, cx| this.remove(&row, cx)));
        let badge = |label: &'static str, warn: bool| {
            div()
                .px(u(6.))
                .py(u(1.))
                .rounded(u(4.))
                .border_1()
                .border_color(rgb(if warn {
                    crate::theme().primary
                } else {
                    crate::theme().outline
                }))
                .font_family(crate::fonts::mono())
                .text_size(u(10.5))
                .text_color(rgb(if warn {
                    crate::theme().primary_text
                } else {
                    crate::theme().on_surface_variant
                }))
                .child(label)
        };
        let body = div()
            .w_full()
            .px(u(crate::page_pad()))
            .child(
                div()
                    .w_full()
                    .py(u(14.))
                    .flex()
                    .gap_4()
                    .border_b_1()
                    .border_color(rgb(crate::theme().outline_variant))
                    .when(untrusted || all_disabled, |d| d.opacity(0.65))
                    .child(icon)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(u(8.))
                            .child(
                                div()
                                    .flex()
                                    .items_baseline()
                                    .gap_3()
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(e.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .font_family(crate::fonts::mono())
                                            .text_size(u(12.))
                                            .text_color(rgb(crate::theme().on_surface_faint))
                                            .child(if multi {
                                                format!("v{have}")
                                            } else {
                                                format!("{} · v{have}", e.langs.join(" "))
                                            }),
                                    )
                                    .when(untrusted, |d| d.child(badge("Untrusted", true)))
                                    .when(!untrusted && all_disabled, |d| {
                                        d.child(badge("Disabled", false))
                                    })
                                    .when(incognito_ext, |d| d.child(badge("Incognito", false))),
                            )
                            .children(error.map(|err| {
                                div()
                                    .text_size(u(13.))
                                    .text_color(rgb(crate::theme().primary_text))
                                    .child(err)
                            })),
                    )
                    .children(update)
                    .children(trust_btn)
                    .children(enable_btn)
                    .child(pin)
                    .children(settings)
                    .child(remove),
            )
            .into_any_element();
        self.moves
            .slide(&row_key(&e), &e.pkg, crate::theme().background, body)
    }

    fn card(&mut self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let e = self.available[i].clone();
        let icon = self.icon(&e, 40., cx);
        let busy = self.registry.read(cx).busy.contains(&e.pkg);
        let id = SharedString::from(format!("add-{}", row_key(&e)));
        let button = if busy {
            small_button(id, "Installing…", false).opacity(0.6)
        } else {
            let ext = e.clone();
            small_button(id, "Install", true)
                .on_click(cx.listener(move |this, _, _, cx| this.add(&ext, cx)))
        };
        div()
            .w(u(self.card_w))
            .p(u(12.))
            .flex()
            .items_center()
            .gap_3()
            .rounded(u(10.))
            .border_1()
            .border_color(rgb(crate::theme().outline_variant))
            .child(icon)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(u(2.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(e.name.clone()),
                            )
                            .when(e.nsfw, |d| {
                                d.child(
                                    div()
                                        .flex_none()
                                        .px(u(5.))
                                        .rounded(u(4.))
                                        .border_1()
                                        .border_color(rgb(crate::theme().outline))
                                        .font_family(crate::fonts::mono())
                                        .text_size(u(10.))
                                        .text_color(rgb(crate::theme().on_surface_variant))
                                        .child("18+"),
                                )
                            }),
                    )
                    .child(
                        div()
                            .truncate()
                            .font_family(crate::fonts::mono())
                            .text_size(u(12.))
                            .text_color(rgb(crate::theme().on_surface_faint))
                            .child(format!("{} · v{}", e.langs.join(" "), e.version)),
                    ),
            )
            .child(button)
            .into_any_element()
    }

    fn item(&mut self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        match self.items.get(ix).copied() {
            Some(Item::Label(section)) => {
                let (name, count, open) = match section {
                    Section::Installed => ("INSTALLED", self.installed.len(), self.installed_open),
                    Section::Available => ("AVAILABLE", self.available.len(), self.available_open),
                };
                let button = matches!(section, Section::Installed)
                    .then(|| self.update_all_button(cx))
                    .flatten();
                div()
                    .w_full()
                    .px(u(crate::page_pad()))
                    .pt(u(24.))
                    .pb(u(10.))
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .id(name)
                            .h(u(crate::chip_height()))
                            .flex()
                            .items_center()
                            .gap(u(6.))
                            .cursor_pointer()
                            .child(
                                gpui::svg()
                                    .path("icons/chevron.svg")
                                    .flex_none()
                                    .size(u(14.))
                                    .text_color(rgb(crate::theme().on_surface_faint))
                                    .when(!open, |d| {
                                        d.with_transformation(gpui::Transformation::rotate(
                                            gpui::radians(-std::f32::consts::FRAC_PI_2),
                                        ))
                                    }),
                            )
                            .child(
                                div()
                                    .font_family(crate::fonts::mono())
                                    .text_size(u(11.))
                                    .text_color(rgb(crate::theme().on_surface_faint))
                                    .child(format!("{name} · {count}")),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                match section {
                                    Section::Installed => {
                                        this.installed_open = !this.installed_open
                                    }
                                    Section::Available => {
                                        this.available_open = !this.available_open
                                    }
                                }
                                cx.notify();
                            })),
                    )
                    .child(div().flex_1())
                    .children(button)
                    .into_any_element()
            }
            Some(Item::Installed(i)) => self.installed_row(i, cx),
            Some(Item::Row(r)) => {
                let cards: Vec<AnyElement> = (r * self.cols
                    ..((r + 1) * self.cols).min(self.available.len()))
                    .map(|i| self.card(i, cx))
                    .collect();
                div()
                    .flex()
                    .gap(u(crate::catalog_gap()))
                    .px(u(crate::page_pad()))
                    .pb(u(crate::catalog_gap()))
                    .children(cards)
                    .into_any_element()
            }
            Some(Item::Empty) => {
                let text = if self.store.read(cx).repos().is_empty() {
                    "Add a repo in the Repos tab to see its extensions. Nano-Tail doesn't come with one."
                } else {
                    "No extensions match."
                };
                div()
                    .px(u(crate::page_pad()))
                    .py_4()
                    .text_color(rgb(crate::theme().on_surface_variant))
                    .child(text)
                    .into_any_element()
            }
            None => div().into_any_element(),
        }
    }
}

pub fn chip(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    on: bool,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_none()
        .h(u(26.))
        .px(u(10.))
        .rounded(u(13.))
        .flex()
        .items_center()
        .border_1()
        .font_family(crate::fonts::mono())
        .text_size(u(12.))
        .cursor_pointer()
        .when(on, |d| {
            d.bg(rgb(crate::theme().on_surface))
                .border_color(rgb(crate::theme().on_surface))
                .text_color(rgb(crate::theme().background))
        })
        .when(!on, |d| {
            d.border_color(rgb(crate::theme().outline))
                .text_color(rgb(crate::theme().on_surface_variant))
                .hover(|s| s.bg(rgb(crate::theme().surface_container_highest)))
        })
        .child(label.into())
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct SmallButtonMetrics {
    height: f32,
    fixed_width: Option<f32>,
    min_width: Option<f32>,
    pad_x: f32,
    font_size: f32,
    circular_radius: bool,
}

fn small_button_metrics(label: &str, density: crate::store::Density) -> SmallButtonMetrics {
    if !density.is_touch() {
        return SmallButtonMetrics {
            height: 30.,
            fixed_width: None,
            min_width: None,
            pad_x: 14.,
            font_size: 13.,
            circular_radius: false,
        };
    }
    let h = crate::chip_height_for(density);
    let chars = label.chars().count();
    match chars {
        1 => SmallButtonMetrics {
            height: h,
            fixed_width: Some(h),
            min_width: None,
            pad_x: 0.,
            font_size: 15.,
            circular_radius: true,
        },
        2..=3 => SmallButtonMetrics {
            height: h,
            fixed_width: None,
            min_width: Some(h),
            pad_x: 8.,
            font_size: 13.,
            circular_radius: true,
        },
        _ => SmallButtonMetrics {
            height: h,
            fixed_width: None,
            min_width: Some(h),
            pad_x: if density == crate::store::Density::Touch7 {
                12.
            } else {
                16.
            },
            font_size: 13.,
            circular_radius: true,
        },
    }
}

pub fn small_button(
    id: impl Into<gpui::ElementId>,
    label: impl Into<gpui::SharedString>,
    primary: bool,
) -> gpui::Stateful<gpui::Div> {
    let label: SharedString = label.into();
    let m = small_button_metrics(label.as_ref(), crate::density());
    div()
        .id(id)
        .flex_none()
        .h(u(m.height))
        .when_some(m.fixed_width, |d, w| d.w(u(w)))
        .when_some(m.min_width, |d, w| d.min_w(u(w)))
        .when(m.pad_x > 0., |d| d.px(u(m.pad_x)))
        .when(m.circular_radius, |d| d.rounded_full())
        .when(!m.circular_radius, |d| d.rounded(u(m.height * 0.5)))
        .flex()
        .items_center()
        .justify_center()
        .text_size(u(m.font_size))
        .cursor_pointer()
        .border_1()
        .border_color(rgb(crate::theme().outline))
        .text_color(rgb(if primary {
            crate::theme().primary_text
        } else {
            crate::theme().on_surface_variant
        }))
        .font_weight(if primary {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::NORMAL
        })
        .hover(|s| s.bg(rgb(crate::theme().surface_container_highest)))
        .child(label)
}

fn row_key(e: &Ext) -> String {
    format!("{}-{}", e.pkg, e.site.as_deref().unwrap_or(""))
}

impl Render for Catalog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.zoom_seen != crate::zoom() {
            self.zoom_seen = crate::zoom();
            self.list.remeasure();
        }
        let query = self.search.read(cx).text.trim().to_lowercase();
        let index_opt = self.registry.read(cx).index.clone();
        let next_key = index_opt
            .as_ref()
            .map(|idx| (Arc::as_ptr(idx) as usize, idx.len()));
        if self.index_key != next_key {
            self.index_key = next_key;
            self.data_gen += 1;
            if let Some(index) = index_opt.as_deref() {
                self.index_len = index.len();
                self.expanded = index.iter().flat_map(Ext::rows).collect();
                self.known_pkgs = index.iter().map(|e| e.pkg.clone()).collect();
                let mut counts: HashMap<&str, usize> = HashMap::new();
                for l in index
                    .iter()
                    .flat_map(|e| e.langs.iter())
                    .filter(|l| *l != "all")
                {
                    *counts.entry(l.as_str()).or_default() += 1;
                }
                let mut top: Vec<(&str, usize)> = counts.into_iter().collect();
                top.sort_by_key(|(l, n)| (std::cmp::Reverse(*n), *l));
                self.top_langs = top
                    .into_iter()
                    .take(12)
                    .map(|(l, _)| l.to_string())
                    .collect();
            } else {
                self.index_len = 0;
                self.expanded.clear();
                self.known_pkgs.clear();
                self.top_langs.clear();
            }
        }
        let (content_filter, content_filter_installed) = {
            let p = self.store.read(cx).prefs();
            (p.content_filter, p.content_filter_installed)
        };
        let list_key = (
            self.data_gen,
            query,
            self.lang.clone(),
            content_filter,
            content_filter_installed,
        );
        if self.built_list.as_ref() != Some(&list_key) {
            let query = &list_key.1;
            let registry = self.registry.read(cx);
            let store = self.store.read(cx);
            let flags = store.prefs().nsfw;
            let (hide, mixed) = (flags.get(crate::store::Area::Extensions), flags.mixed);
            let flagged = |e: &Ext| hide && (e.nsfw || (mixed && e.mixed));
            let is_on = |r: &Ext| {
                registry.installed.contains(&r.pkg)
                    && r.site
                        .as_ref()
                        .is_none_or(|s| store.sites(&r.pkg).is_none_or(|on| on.contains(s)))
            };
            let matches = |e: &Ext| {
                (query.is_empty() || e.name.to_lowercase().contains(query))
                    && list_key
                        .2
                        .as_ref()
                        .is_none_or(|l| e.langs.iter().any(|x| x == l || x == "all"))
                    && content_filter.allows(e.nsfw, e.mixed)
                    && !flagged(e)
            };
            self.installed.clear();
            self.available.clear();
            for r in &self.expanded {
                if is_on(r) {
                    if !flagged(r)
                        && (!content_filter_installed || content_filter.allows(r.nsfw, r.mixed))
                    {
                        self.installed.push(r.clone());
                    }
                } else if matches(r) {
                    self.available.push(r.clone());
                }
            }
            let mut orphans: Vec<&String> = registry
                .installed
                .iter()
                .filter(|p| !self.known_pkgs.contains(*p))
                .collect();
            orphans.sort();
            for pkg in orphans {
                let name = registry.sources.iter().find(|s| &s.pkg == pkg).map_or_else(
                    || pkg.rsplit('.').next().unwrap_or(pkg).to_string(),
                    |s| s.name.clone(),
                );
                let langs = registry.languages(pkg);
                let icon_url = registry.icons.get(pkg).cloned().unwrap_or_default();
                self.installed.push(Ext::orphan(
                    pkg,
                    &name,
                    registry.versions.get(pkg).map_or("", |v| v.as_str()),
                    langs,
                    icon_url,
                ));
            }
            // Same order as the sidebar, and extensions it doesn't list go last
            let pins = &store.prefs().pinned;
            let order: Vec<String> = registry
                .browsable(store)
                .into_iter()
                .map(|s| s.pkg)
                .collect();
            self.installed.sort_by_key(|e| {
                (
                    !pins.contains(&e.pkg),
                    order.iter().position(|p| *p == e.pkg).unwrap_or(usize::MAX),
                )
            });
            self.built_list = Some(list_key);
        }
        // An installed row is 73 tall
        let at: Vec<(String, f32)> = self
            .installed
            .iter()
            .enumerate()
            .map(|(i, e)| (row_key(e), i as f32 * 73.))
            .collect();
        self.moves.step(&self.store.read(cx).prefs().pinned, at);
        (self.cols, self.card_w) = grid(
            crate::content_width(window),
            crate::page_pad(),
            crate::catalog_gap(),
            CARD_MIN,
        );
        let lang = self.lang.clone();
        let top = &self.top_langs;

        let repos = self.store.read(cx).repos().len();
        let note = match repos {
            0 => format!("{} installed · no repos yet", self.installed.len()),
            1 => format!(
                "{} installed · {} in 1 repo",
                self.installed.len(),
                self.index_len
            ),
            n => format!(
                "{} installed · {} in {n} repos",
                self.installed.len(),
                self.index_len
            ),
        };

        let mut items = vec![];
        if !self.installed.is_empty() {
            items.push(Item::Label(Section::Installed));
            if self.installed_open {
                items.extend((0..self.installed.len()).map(Item::Installed));
            }
        }
        items.push(Item::Label(Section::Available));
        if self.available_open {
            if self.available.is_empty() {
                items.push(Item::Empty);
            }
            items.extend((0..self.available.len().div_ceil(self.cols)).map(Item::Row));
        }
        if items.len() != self.list.item_count() {
            self.list.reset_with_uniform_height(items.len(), u(82.));
        }
        self.items = items;
        let this = cx.entity();
        let on_repos = self.tabs.selected == 1;

        let body = if on_repos {
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .id("repos-scroll")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.repos_scroll)
                        .child(self.repos(cx)),
                )
                .child(crate::scrollbar::vertical(
                    "catalog-repos-sb",
                    crate::scrollbar::ScrollTarget::Handle(self.repos_scroll.clone()),
                    gpui::px(0.),
                ))
                .into_any_element()
        } else {
            let content_chip =
                |id: &'static str, label: &'static str, mode: crate::store::ContentFilter| {
                    chip(id, label, content_filter == mode).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.store
                                .update(cx, |s, cx| s.edit_prefs(cx, |p| p.content_filter = mode));
                            cx.notify();
                        },
                    ))
                };
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .px(u(crate::page_pad()))
                        .pt(u(16.))
                        .flex()
                        .flex_wrap()
                        .gap(u(6.))
                        .child(chip("lang-any", "all languages", lang.is_none()).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.lang = None;
                                cx.notify();
                            }),
                        ))
                        .children(top.iter().map(|l| {
                            let on = lang.as_deref() == Some(l.as_str());
                            let l_click = l.clone();
                            chip(SharedString::from(format!("filter-{l}")), l.clone(), on).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.lang = if on { None } else { Some(l_click.clone()) };
                                    cx.notify();
                                }),
                            )
                        }))
                        .child(div().w(u(12.)))
                        .child(content_chip(
                            "content-safe",
                            "Safe",
                            crate::store::ContentFilter::Safe,
                        ))
                        .child(content_chip(
                            "content-mixed",
                            "Mixed",
                            crate::store::ContentFilter::Mixed,
                        ))
                        .child(content_chip(
                            "content-all",
                            "18+",
                            crate::store::ContentFilter::All,
                        )),
                )
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .child(
                            list(self.list.clone(), move |ix, _, cx| {
                                this.update(cx, |this, cx| this.item(ix, cx))
                            })
                            .size_full(),
                        )
                        .child(crate::scrollbar::vertical(
                            "catalog-sb",
                            crate::scrollbar::ScrollTarget::List(self.list.clone()),
                            gpui::px(0.),
                        )),
                )
                .into_any_element()
        };

        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .child(
                div()
                    .px(u(crate::page_pad()))
                    .pt(u(28.))
                    .flex()
                    .items_end()
                    .gap_4()
                    .child(div().flex_1().child(heading("Extensions", note)))
                    .when(!on_repos, |d| {
                        d.child(div().w(u(320.)).child(self.search.clone()))
                    })
                    .child(self.tabs.render(
                        "catalog-tabs",
                        cx.listener(|this, i: &usize, _, cx| {
                            this.tabs.pick(*i);
                            cx.notify();
                        }),
                    )),
            )
            .child(body)
            .children(self.settings.as_ref().map(|(v, _)| v.clone()))
            .children(self.local_drawer(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::small_button_metrics;
    use crate::store::Density;

    #[test]
    fn small_button_metrics_uses_circles_in_touch_mode() {
        let classic = small_button_metrics("↑", Density::Classic);
        assert_eq!(classic.height, 30.);
        assert_eq!(classic.fixed_width, None);
        assert_eq!(classic.pad_x, 14.);
        assert!(!classic.circular_radius);

        let touch_glyph = small_button_metrics("↑", Density::Touch);
        assert_eq!(touch_glyph.height, 40.);
        assert_eq!(touch_glyph.fixed_width, Some(40.));
        assert_eq!(touch_glyph.pad_x, 0.);
        assert!(touch_glyph.circular_radius);

        for short in ["On", "Off"] {
            let m = small_button_metrics(short, Density::Touch);
            assert_eq!(m.height, 40.);
            assert_eq!(m.min_width, Some(40.));
            assert_eq!(m.pad_x, 8.);
            assert!(m.circular_radius);
        }

        for wide in ["", "Delete"] {
            let m = small_button_metrics(wide, Density::Touch);
            assert_eq!(m.height, 40.);
            assert_eq!(m.min_width, Some(40.));
            assert_eq!(m.pad_x, 16.);
            assert!(m.circular_radius);
        }

        let touch7_glyph = small_button_metrics("↑", Density::Touch7);
        assert_eq!(touch7_glyph.height, 38.);
        assert_eq!(touch7_glyph.fixed_width, Some(38.));
        assert_eq!(touch7_glyph.pad_x, 0.);
        assert!(touch7_glyph.circular_radius);

        let touch7_wide = small_button_metrics("Delete", Density::Touch7);
        assert_eq!(touch7_wide.height, 38.);
        assert_eq!(touch7_wide.min_width, Some(38.));
        assert_eq!(touch7_wide.pad_x, 12.);
        assert!(touch7_wide.circular_radius);
    }
}
